use craft_geom::{BezPath, FillRule, PathData, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

use super::*;
use crate::solids::testing::faces_of;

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
    crate::revolve_art_drawn_in(None, n).or_else(|| super::super::solid_art_drawn_in(None, n)).unwrap_or_else(|| panic!("no art for {n:?}"))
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

const MEDIUM: RenderSettings =
    RenderSettings { quality: 1, resolution: None, white: false, color_model: vectorcraft_doc::RasterColorModel::Document };

const FOUR: [&str; 4] = [super::super::EXTRUDE, crate::REVOLVE, super::super::INFLATE, super::super::ROTATE];

#[test]
fn rendered_eligibility_ignores_fills_below_the_top_fill() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, super::super::INFLATE] {
        let mut n = solid_square(id, Color::BLACK, json!({"render": {"mode": "rendered", "quality": "low"}}));
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let lower = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(
            Gradient::new(GradientKind::Linear, stops),
        )))));
        n.appearance.items.insert(0, lower);
        assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}");
        assert_eq!(images(&drawn(&n)).len(), 1, "{id}");
        n.appearance.items.swap(0, 1);
        assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(OPAQUE_ONLY), "{id}");
        assert!(images(&drawn(&n)).is_empty(), "{id}");
    }
}

/// Rotate draws a plane for every fill and stroke, so a gradient fill below the top fill keeps it
/// from rendering, as a gradient top fill does.
#[test]
fn rotate_rendered_eligibility_checks_every_fill() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let n = solid_square(super::super::ROTATE, Color::BLACK, json!({"render": {"mode": "rendered", "quality": "low"}}));
    assert_eq!(crate::rendered_warning(&doc, &n), None);
    assert_eq!(images(&drawn(&n)).len(), 1);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let lower = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        stops,
    ))))));
    for at in [0, 1] {
        let mut n = n.clone();
        n.appearance.items.insert(at, lower.clone());
        assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(OPAQUE_ONLY), "gradient fill at {at}");
        assert!(images(&drawn(&n)).is_empty(), "gradient fill at {at}");
    }
}

/// A 3D effect of an object is drawn in place of one of its fill. When only the one of the fill is in rendered mode, an
/// offset of a group around the object gives no warning.
#[test]
fn a_rendered_effect_of_a_fill_that_is_not_drawn_gives_no_warning_in_a_group() {
    for (shaded, want) in [(true, vec![]), (false, vec![PATHS_ONLY.to_owned()])] {
        let mut doc = vectorcraft_doc::Document::new(400.0, 400.0);
        let mut n = solid_square(super::super::EXTRUDE, Color::BLACK, json!({}));
        n.id = doc.alloc_id();
        n.appearance.effects[0].visible = shaded;
        let rendered = crate::new_effect(super::super::EXTRUDE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap();
        n.appearance.fill_mut().unwrap().effects.push(rendered);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(n.clone())]);
        group.appearance.effects.push(crate::new_effect("path.offsetPath", &json!({})).unwrap());
        doc.insert(doc.default_layer(), 0, group).unwrap();
        assert_eq!(rendered_warnings(&doc, &n), want, "a shaded effect of the object: {shaded}");
    }
}

/// A fill without a paint draws no 3D effect. When only its effect is in rendered mode, an offset of a group around the
/// object gives no warning, whether the warning is for the object or for the members of the group.
#[test]
fn a_rendered_effect_of_a_fill_without_a_paint_gives_no_warning_in_a_group() {
    for (paint, want) in [(Paint::None, None), (Paint::solid(Color::WHITE), Some(PATHS_ONLY))] {
        let mut doc = vectorcraft_doc::Document::new(400.0, 400.0);
        let mut n = solid_square(super::super::EXTRUDE, Color::BLACK, json!({}));
        n.id = doc.alloc_id();
        let shaded = n.appearance.effects.remove(0);
        n.appearance.fill_mut().unwrap().effects.push(shaded);
        let mut second = vectorcraft_doc::FillLayer::new(paint.clone());
        second.effects.push(crate::new_effect(super::super::EXTRUDE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
        n.appearance.items.insert(0, vectorcraft_doc::AppearanceItem::Fill(second));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(n.clone())]);
        group.appearance.effects.push(crate::new_effect("path.offsetPath", &json!({})).unwrap());
        doc.insert(doc.default_layer(), 0, group.clone()).unwrap();
        assert_eq!(rendered_warnings(&doc, &n), want.map(str::to_owned).into_iter().collect::<Vec<_>>(), "{paint:?}");
        assert_eq!(members_rendered_warning(&doc, &group).as_deref(), want, "{paint:?}");
    }
}

#[test]
fn later_pathfinder_uses_shaded_faces_and_reports_the_fallback() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        let mut n = solid_square(id, Color::BLACK, json!({"render": {"mode": "rendered", "quality": "low"}}));
        n.appearance.effects.push(crate::new_effect("pathfinder.add", &json!({})).unwrap());
        assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(PATHS_ONLY), "{id}");
        assert!(images(&drawn(&n)).is_empty(), "{id}");
        assert!(faces_bounds(&drawn(&n)).is_some(), "{id}");
        n.appearance.effects[1].visible = false;
        assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}");
        assert_eq!(images(&drawn(&n)).len(), 1, "{id}");
    }
}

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

/// Later path deformations keep shaded faces for drawing and bounds and report the fallback.
/// Hidden deformations, Gaussian Blur, Transform and Warp keep the rendered image.
#[test]
fn later_geometry_keeps_shaded_faces_only_when_images_cannot_take_it() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        let mut n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "quality": "low"}}));
        n.appearance.effects.push(crate::new_effect("distort.puckerBloat", &json!({"amount": 20.0})).unwrap());
        let art = drawn(&n);
        assert!(images(&art).is_empty(), "{id}");
        assert!(faces_bounds(&art).is_some(), "{id}");
        assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(PATHS_ONLY), "{id}");
        let measured = crate::three_d_bounds_art_in(Some(&doc), &n).unwrap();
        assert!(images(&measured).is_empty(), "{id}: bounds use shaded faces");
        assert!(faces_bounds(&measured).is_some(), "{id}");

        n.appearance.effects[1].visible = false;
        assert_eq!(images(&drawn(&n)).len(), 1, "{id}: hidden deformation");
        assert!(crate::rendered_warning(&doc, &n).is_none(), "{id}");
        for (later, params) in
            [("blur.gaussian", json!({"radius": 5.0})), ("distort.transform", json!({"moveH": 10.0})), ("warp.arc", json!({"bend": 20.0}))]
        {
            n.appearance.effects[1] = crate::new_effect(later, &params).unwrap();
            assert_eq!(images(&drawn(&n)).len(), 1, "{id}: {later}");
            assert!(crate::rendered_warning(&doc, &n).is_none(), "{id}: {later}");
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
    let art = super::super::solid_art_drawn_in(Some(&doc), &n).unwrap();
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

/// Art without a painted fill or stroke has no faces to show in place of an image, so a 3D effect on it, or on a group
/// around it, gives no reason for them. On painted art the same effects give one.
#[test]
fn a_3d_effect_on_art_without_paint_gives_no_warning() {
    let mut doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mark = Node::path(NodeId(0), square(0.0, 0.0, 10.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    for id in [super::super::EXTRUDE, super::super::INFLATE, super::super::ROTATE] {
        for (graphics, later, reason) in [(json!([]), "path.offsetPath", PATHS_ONLY), (json!([{"symbol": "Mark"}]), "blur.gaussian", OPAQUE_ONLY)] {
            let params = json!({"graphics": graphics, "render": {"mode": "rendered", "quality": "low"}});
            let effects = vec![crate::new_effect(id, &params).unwrap(), crate::new_effect(later, &json!({})).unwrap()];
            for (paint, want) in [(Paint::solid(Color::BLACK), Some(reason)), (Paint::None, None)] {
                let mut member = Node::path(NodeId(1), square(100.0, 100.0, 100.0), Appearance::basic(paint, Paint::None, 0.0));
                let mut group = Node::group(NodeId(2), vec![Arc::new(member.clone())]);
                member.appearance.effects = effects.clone();
                group.appearance.effects = effects.clone();
                assert_eq!(own_rendered_warning(&doc, &member).as_deref(), want, "{id}, {later}: an object");
                assert_eq!(own_rendered_warning(&doc, &group).as_deref(), want, "{id}, {later}: a group");
            }
        }
    }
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

/// An extruded U under a light from the right, with Shadows `shadow`.
fn concave_u(shadow: bool) -> Node {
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
                "lightRotation": 0, "lightHeight": 25, "lightIntensity": 100, "ambient": 10, "shadow": shadow
            }),
        )
        .unwrap(),
    );
    n
}

/// The most the solids' own shadows darken a pixel's linear red in the image of `n`, against the
/// same scene with no material casting shadows.
fn self_shadow_darkening(n: &Node) -> f32 {
    let (meshes, lighting) = scene_of(n);
    assert_eq!(meshes.len(), 1, "the caster and receiver belong to the same solid");
    let projection = meshes[0].projection.unwrap();
    let (rect, z) = extent(&meshes, &[], projection).unwrap();
    let measured = Measured { projection, rect, z, clip: clip(projection, rect, z).unwrap(), cols: 160, rows: 160, samples: 1, low: false };
    let mut shadowed = scene(&meshes, &lighting, Layer::All, &measured, &Textures::default()).unwrap();
    let mut unshadowed = shadowed.clone();
    for material in &mut unshadowed.materials {
        material.casts_shadows = false;
    }
    let limits = Limits::default();
    let draw = |scene: &mut Scene| {
        if scene.lights.iter().any(|l| l.shadow >= 0) {
            try_shadow_maps(scene, false, &limits).unwrap();
        }
        try_render_cpu(scene, &limits).unwrap().0
    };
    let (shadowed, unshadowed) = (draw(&mut shadowed), draw(&mut unshadowed));
    shadowed.data.iter().zip(&unshadowed.data).filter(|(a, b)| a[3] == 1.0 && b[3] == 1.0).map(|(a, b)| b[0] - a[0]).fold(0.0, f32::max)
}

/// With Shadows on, the arms of an extruded U cast shadows across its recess under a light from
/// the right; with Shadows off the solid casts none on itself.
#[test]
fn a_concave_solid_casts_a_shadow_on_itself() {
    let on = self_shadow_darkening(&concave_u(true));
    assert!(on > 0.05, "Shadows on: the solid's own shadow darkens linear red by {on}");
    let off = self_shadow_darkening(&concave_u(false));
    assert_eq!(off, 0.0, "Shadows off: the solid shadows itself by {off}");
}

/// Shading off, the surface shows its paint unlit, as the shaded faces do.
#[test]
fn unshaded_surfaces_show_their_paint() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({"shade": false}));
    let (meshes, lighting) = scene_of(&n);
    assert!(!lighting.shade);
    let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let center = pixel(&image, image.cols / 2, image.rows / 2);
    let worst = center[..3].iter().zip([51u8, 128, 204]).map(|(a, b)| a.abs_diff(b)).max();
    assert!(matches!(worst, Some(0..=1)), "{center:?}");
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

#[test]
fn color_model_maps_straight_color_before_rounding_coverage() {
    let dark = 127.0 / 255.0;
    let edge = [dark * 0.25, dark * 0.25, dark * 0.25, 0.25];
    assert_eq!(color_model_pixel(edge, RasterColorModel::Grayscale, false), [127, 127, 127, 64]);
    // Over white, every pixel is opaque, so Bitmap needs no rounding of the coverage.
    for (model, white) in [(RasterColorModel::Grayscale, false), (RasterColorModel::Grayscale, true), (RasterColorModel::Bitmap, true)] {
        assert_eq!(color_model_pixel([0.0; 4], model, white), [0; 4]);
        for rgb in [[127, 127, 127], [128, 128, 128], [255, 0, 0], [0, 255, 0], [0, 0, 255]] {
            let mut expected = [rgb[0], rgb[1], rgb[2], 255];
            model.convert_pixels(&mut expected, white);
            let p = [f32::from(rgb[0]) / 255.0, f32::from(rgb[1]) / 255.0, f32::from(rgb[2]) / 255.0, 1.0];
            assert_eq!(color_model_pixel(p, model, white), expected, "{model:?}, white {white}: {rgb:?}");
        }
    }
}

/// Bitmap on a transparent background turns a dark pixel with at least 50% alpha opaque black
/// and clears every other pixel.
#[test]
fn bitmap_on_a_transparent_background_is_black_and_transparent() {
    let bitmap = |p| color_model_pixel(p, RasterColorModel::Bitmap, false);
    assert_eq!(bitmap([1.0, 1.0, 1.0, 1.0]), [0; 4], "white is transparent");
    assert_eq!(bitmap([0.0, 0.0, 0.0, 1.0]), [0, 0, 0, 255]);
    assert_eq!(bitmap([1.0, 0.0, 0.0, 1.0]), [0, 0, 0, 255], "red is dark");
    assert_eq!(bitmap([0.0, 1.0, 0.0, 1.0]), [0; 4], "green is light");
    assert_eq!(bitmap([0.0, 0.0, 0.0, 0.5]), [0, 0, 0, 255], "black at 50% alpha is opaque black");
    let dark = 127.0 / 255.0;
    assert_eq!(bitmap([dark * 0.25, dark * 0.25, dark * 0.25, 0.25]), [0; 4], "a dark pixel at 25% alpha is transparent");
    assert_eq!(bitmap([0.5, 0.5, 0.5, 0.5]), [0; 4], "white at 50% alpha is transparent");
    assert_eq!(bitmap([0.0; 4]), [0; 4]);
    // A pale solid's light pixels are transparent and its dark ones black.
    let pale = solid_square(super::super::EXTRUDE, Color::rgb(0.9, 0.9, 0.7), json!({}));
    let (meshes, lighting) = scene_of(&pale);
    let at = |color_model| render(&meshes, &lighting, RenderSettings { color_model, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap().pixels;
    let (color, bitmap) = (at(RasterColorModel::Document), at(RasterColorModel::Bitmap));
    let mut clear = 0;
    for (c, b) in color.chunks(4).zip(bitmap.chunks(4)) {
        assert!(b == [0, 0, 0, 255] || b == [0; 4], "bitmap pixel {b:?} is black or transparent");
        let luma = 0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]) + 0.0722 * f64::from(c[2]);
        if c[3] == 255 && luma > 130.0 {
            assert_eq!(b, [0; 4], "a light pixel {c:?} is transparent");
            clear += 1;
        } else if c[3] == 255 && luma < 125.0 {
            assert_eq!(b, [0, 0, 0, 255], "a dark pixel {c:?} is black");
        }
    }
    assert!(clear > 0, "the pale solid has light pixels");
}

/// Grayscale gives each pixel the Rec. 709 luma of the pixel the document's color mode gives, and
/// Bitmap makes each pixel black or white over a white background and black or transparent on a
/// transparent one. The effect's `colorModel` sets the model, and a new model makes a new image.
#[test]
fn the_color_model_makes_gray_or_black_and_white_pixels() {
    use vectorcraft_doc::RasterColorModel;
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (meshes, lighting) = scene_of(&n);
    let at = |color_model, white| {
        render(&meshes, &lighting, RenderSettings { color_model, white, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap().pixels
    };
    for white in [false, true] {
        let (color, gray, bitmap) =
            (at(RasterColorModel::Document, white), at(RasterColorModel::Grayscale, white), at(RasterColorModel::Bitmap, white));
        assert_eq!((color.len(), gray.len(), bitmap.len()), (color.len(), color.len(), color.len()));
        let (mut colored, mut blacks, mut whites) = (0, 0, 0);
        for ((c, g), b) in color.chunks(4).zip(gray.chunks(4)).zip(bitmap.chunks(4)) {
            assert_eq!(g[3], c[3], "white {white}: grayscale keeps each pixel's coverage");
            assert!(g[0] == g[1] && g[1] == g[2], "white {white}: grayscale pixel {g:?}");
            if white {
                assert_eq!(b[3], c[3], "white {white}: bitmap keeps each pixel's coverage");
            } else {
                assert!(b == [0, 0, 0, 255] || b == [0; 4], "on a transparent background bitmap pixel {b:?} is black or transparent");
            }
            if c[3] == 255 {
                let luma = 0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]) + 0.0722 * f64::from(c[2]);
                assert!((f64::from(g[0]) - luma).abs() <= 1.0, "white {white}: gray {g:?} for {c:?}, luma {luma}");
                assert!(b[..3] == [0; 3] || b[..3] == [255; 3], "white {white}: bitmap pixel {b:?}");
                blacks += usize::from(b == [0, 0, 0, 255]);
                whites += usize::from(b == [255; 4]);
            }
            colored += usize::from(c[0] != c[1] || c[1] != c[2]);
        }
        assert!(colored > 0, "white {white}: the document's color mode keeps the paint's color");
        // Over white, the background is white and the blue solid has dark pixels. On a transparent
        // background nothing is white.
        assert!(blacks > 0 && (whites > 0) == white, "white {white}: bitmap gives {blacks} black and {whites} white pixels");
    }
    // Grayscale and Bitmap images are stored as gray PNGs, and the document's color mode as RGBA.
    for (color_model, kinds) in [
        (RasterColorModel::Document, [image::ColorType::Rgba8, image::ColorType::Rgba8]),
        (RasterColorModel::Grayscale, [image::ColorType::La8, image::ColorType::L8]),
        (RasterColorModel::Bitmap, [image::ColorType::La8, image::ColorType::L8]),
    ] {
        for (white, kind) in [false, true].into_iter().zip(kinds) {
            let image = render(&meshes, &lighting, RenderSettings { color_model, white, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap();
            let object = image_object(&image).unwrap();
            let blob = object.pixels.unwrap();
            let decoded = image::load_from_memory(&blob.bytes).unwrap();
            assert_eq!(decoded.color(), kind, "{color_model:?}, white {white}");
            assert_eq!(decoded.to_rgba8().into_raw(), image.pixels, "{color_model:?}, white {white}: the PNG holds the pixels");
        }
    }
    let settings = |model: &str| crate::render_settings(super::super::EXTRUDE, &json!({"render": {"mode": "rendered", "colorModel": model}}));
    assert_eq!(settings("bitmap").map(|s| s.color_model), Some(RasterColorModel::Bitmap));
    assert_eq!(settings("grayscale").map(|s| s.color_model), Some(RasterColorModel::Grayscale));
    assert_eq!(settings("document").map(|s| s.color_model), Some(RasterColorModel::Document));
    let default = crate::render_settings(super::super::EXTRUDE, &json!({"render": {"mode": "rendered"}}));
    assert_eq!(default.map(|s| s.color_model), Some(RasterColorModel::Document), "the document's color mode is the default");
    assert_eq!(settings("rgb"), None, "a model outside the three draws shaded");
    let count = || RASTERIZATIONS.with(|count| count.get());
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mut lit = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "quality": "low"}}));
    let draw = |n: &Node| images(&super::super::solid_art_drawn_in(Some(&doc), n).unwrap()).len();
    assert_eq!(draw(&lit), 1);
    let start = count();
    lit.appearance.effects[0].params["render"]["colorModel"] = json!("grayscale");
    assert_eq!(draw(&lit), 1);
    assert_eq!(count(), start + 1, "a new color model makes a new image");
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

/// Depths reaching close to a near eye still map in order: with the eye at 100 and depths 0 to 99.5
/// the farthest point lands at the depth margin and the nearest at one minus it.
#[test]
fn depths_close_to_a_near_eye_keep_a_clip_matrix() {
    let projection = MeshProjection { origin: Point::new(50.0, 50.0), eye: Some(100.0) };
    let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let Some(m) = clip(projection, rect, [0.0, 99.5]) else { panic!("a perspective range in front of the eye maps") };
    let ndc = |z: f64| {
        let row = |r: [f32; 4]| f64::from(r[2]) * z + f64::from(r[3]);
        row(m[2]) / row(m[3])
    };
    assert!((ndc(0.0) - DEPTH_MARGIN).abs() < 1e-3, "{}", ndc(0.0));
    assert!((ndc(99.5) - (1.0 - DEPTH_MARGIN)).abs() < 1e-3, "{}", ndc(99.5));
    assert!(ndc(50.0) > ndc(0.0) && ndc(99.5) > ndc(50.0));
    assert!(clip(projection, rect, [0.0, 100.0]).is_none());
}

/// A solid painted with a gradient draws its shaded faces, which keep that paint: the image shows
/// solid colors only.
#[test]
fn gradients_draw_the_shaded_faces() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    for id in FOUR {
        let mut n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered"}}));
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        n.appearance.items[0] = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(
            GradientPaint::new(Gradient::new(GradientKind::Linear, stops)),
        ))));
        let art = drawn(&n);
        assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "{id}: gradient");
    }
}

/// `n` with its fill at `opacity` in blending mode `blend`.
fn inked(mut n: Node, opacity: f32, blend: vectorcraft_doc::color::BlendMode) -> Node {
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
        f.opacity = opacity;
        f.blend = blend;
    }
    n
}

/// The image nodes in `art`, in drawing order, with their opacity and blending mode.
fn image_nodes(art: &Node) -> Vec<(vectorcraft_doc::ImageObject, f32, vectorcraft_doc::color::BlendMode)> {
    let mut out = vec![];
    art.walk(&mut |c| {
        if let NodeKind::Image(i) = &c.kind {
            out.push(((**i).clone(), c.opacity, c.blend));
        }
    });
    out
}

/// The straight-alpha RGBA8 pixels of image object `i`.
fn decoded(i: &vectorcraft_doc::ImageObject) -> Vec<u8> {
    let bytes = &i.pixels.as_ref().expect("the image holds its pixels").bytes;
    image::load_from_memory(bytes).expect("a PNG").to_rgba8().into_raw()
}

/// A solid painted below 100% opacity or in a blending mode other than Normal draws its rendered
/// image in that opacity and blending mode, as the shaded faces draw the solid's surface, with the
/// pixels the opaque solid's image has; nothing reports a fallback.
#[test]
fn see_through_and_blended_solids_draw_their_image_in_that_ink() {
    use vectorcraft_doc::color::BlendMode;
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in FOUR {
        let opaque = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "quality": "low"}}));
        let plain = image_nodes(&drawn(&opaque));
        assert_eq!(plain.len(), 1, "{id}: opaque");
        for (opacity, blend) in [(0.5, BlendMode::Normal), (1.0, BlendMode::Multiply), (0.25, BlendMode::Screen)] {
            let n = inked(opaque.clone(), opacity, blend);
            assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}: {opacity} {blend:?}");
            let art = drawn(&n);
            assert!(faces_bounds(&art).is_none(), "{id}: {opacity} {blend:?} draws no shaded faces");
            let drawn = image_nodes(&art);
            assert_eq!(drawn.len(), 1, "{id}: {opacity} {blend:?}");
            assert_eq!((drawn[0].1, drawn[0].2), (opacity, blend), "{id}: the image takes the fill's ink");
            assert_eq!(image_rect(&drawn[0].0), image_rect(&plain[0].0), "{id}: {opacity} {blend:?}");
            assert_eq!(decoded(&drawn[0].0), decoded(&plain[0].0), "{id}: {opacity} {blend:?} keeps the opaque solid's pixels");
        }
    }
}

/// With Shadows on, an opaque Normal object shares one image with its shadow plane. A see-through
/// solid draws a separate plane image behind its own, both in its ink. Their pixels match the
/// combined opaque image where each shows. At one sample a pixel the solid's image is opaque or
/// clear, and the plane's image holds only black.
#[test]
fn a_see_through_solid_draws_its_shadow_plane_behind_it() {
    use vectorcraft_doc::color::BlendMode;
    let opaque = two_lights(100.0, 0.0, true);
    let plain = image_nodes(&drawn(&opaque));
    assert_eq!(plain.len(), 1, "the opaque solid and plane share one image");
    assert!(plain.iter().all(|(_, o, b)| *o == 1.0 && *b == BlendMode::Normal));
    let layered = image_nodes(&drawn(&inked(opaque.clone(), 0.5, BlendMode::Normal)));
    assert_eq!(layered.len(), 2, "the plane, then the solid");
    assert!(layered.iter().all(|(_, o, b)| *o == 0.5 && *b == BlendMode::Normal));
    assert!(layered.iter().chain(&plain).all(|(i, ..)| image_rect(i) == image_rect(&plain[0].0)), "every image covers the same rectangle");
    let (plane, solid) = (decoded(&layered[0].0), decoded(&layered[1].0));
    let whole = decoded(&plain[0].0);
    let alpha = |p: &[u8], i: usize| p[4 * i + 3];
    let (mut shadow, mut covered) = (0, 0);
    for i in 0..solid.len() / 4 {
        match alpha(&solid, i) {
            255 => {
                assert_eq!(solid[4 * i..4 * i + 4], whole[4 * i..4 * i + 4], "pixel {i}: the solid covers the plane");
                covered += 1;
            }
            0 => {
                assert_eq!(plane[4 * i..4 * i + 4], whole[4 * i..4 * i + 4], "pixel {i}: the plane shows outside the solid");
                shadow += usize::from(alpha(&plane, i) > 0);
            }
            a => panic!("pixel {i}: alpha {a} at one sample a pixel"),
        }
        assert!(alpha(&plane, i) == 0 || plane[4 * i..4 * i + 3] == [0, 0, 0], "pixel {i}: the plane's image holds only black");
    }
    assert!(shadow > 0 && covered > 0, "{shadow} shadow pixels, {covered} solid pixels");
}

/// With Shadows on, solids in the same opacity and blending mode share one shadow plane image, and
/// solids in different ones each get their own, all before the solids' own images.
#[test]
fn solids_in_one_ink_share_a_shadow_plane_image() {
    use vectorcraft_doc::color::BlendMode;
    let mut n = Node::path(
        NodeId(1),
        square(100.0, 100.0, 100.0),
        Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::rgb(0.8, 0.2, 0.2)), 8.0),
    );
    n.appearance
        .effects
        .push(crate::new_effect(super::super::EXTRUDE, &json!({"shadow": true, "render": {"mode": "rendered", "quality": "low"}})).unwrap());
    let inked = |fill: (f32, BlendMode), stroke: (f32, BlendMode)| {
        let mut n = n.clone();
        // Appearance::basic holds the fill, then the stroke.
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
            (f.opacity, f.blend) = fill;
        }
        if let vectorcraft_doc::AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
            (s.opacity, s.blend) = stroke;
        }
        let (images, alpha) = image_nodes(&drawn(&n))
            .into_iter()
            .map(|(i, o, b)| {
                let pixels = decoded(&i);
                let pixels = pixels.as_chunks::<4>().0;
                let plane = pixels.iter().any(|p| p[3] > 0) && pixels.iter().all(|p| p[3] == 0 || p[..3] == [0, 0, 0]);
                (((o, b), plane), pixels.iter().map(|p| p[3]).collect::<Vec<_>>())
            })
            .unzip::<_, _, Vec<_>, Vec<_>>();
        (n, images, alpha)
    };
    let core = |alpha: &[u8]| {
        let full = *alpha.iter().max().unwrap();
        alpha.iter().enumerate().filter_map(|(i, &a)| (a == full).then_some(i)).collect::<std::collections::BTreeSet<_>>()
    };
    let half = (0.5, BlendMode::Normal);
    let (shared_node, shared, shared_alpha) = inked(half, half);
    assert_eq!(shared, [(half, true), (half, false), (half, false)], "one plane image for both solids, then each solid");
    // `scene_of` leaves out the shadow plane the drawn art places; a plane under the square stands in for it.
    let plane = Some([[100.0, 100.0, 0.0], [200.0, 100.0, 0.0], [200.0, 200.0, 0.0], [100.0, 200.0, 0.0]]);
    let (meshes, mut lighting) = scene_of(&shared_node);
    lighting.receiver = plane;
    assert_eq!(layers(&meshes, &lighting, false), [(Layer::Plane(0, 2), half), (Layer::Solid(0), half), (Layer::Solid(1), half)]);
    let quarter = (0.25, BlendMode::Normal);
    let (split_node, split, split_alpha) = inked(half, quarter);
    assert_eq!(split, [(half, true), (quarter, true), (half, false), (quarter, false)], "one plane image for each ink, then each solid");
    let (meshes, mut lighting) = scene_of(&split_node);
    lighting.receiver = plane;
    assert_eq!(
        layers(&meshes, &lighting, false),
        [(Layer::Plane(0, 1), half), (Layer::Plane(1, 2), quarter), (Layer::Solid(0), half), (Layer::Solid(1), quarter)]
    );
    let measured = measure(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    for (layer, casts) in [(Layer::Plane(0, 1), [true, false]), (Layer::Plane(1, 2), [false, true])] {
        let plane = scene(&meshes, &lighting, layer, &measured, &Textures::default()).unwrap();
        assert_eq!(plane.materials[..meshes.len()].iter().map(|m| m.casts_shadows).collect::<Vec<_>>(), casts, "{layer:?}");
    }
    // The stroke reaches 4 pt past the fill, so its shadow covers pixels outside the fill's shadow.
    let (fill_core, stroke_core) = (core(&split_alpha[0]), core(&split_alpha[1]));
    assert!(stroke_core.iter().any(|&i| split_alpha[0][i] == 0), "the stroke's plane shows the stroke's shadow");
    assert!(fill_core.union(&stroke_core).all(|&i| shared_alpha[0][i] > 0), "the shared plane covers both solids' shadows");
    let multiply = (0.5, BlendMode::Multiply);
    assert_eq!(
        inked(half, multiply).1,
        [(half, true), (multiply, true), (half, false), (multiply, false)],
        "a blending mode splits the plane image too"
    );
}

/// With a fill and a stroke, each drawn on its own once either is see-through, in the order of the
/// appearance, each in its own ink; a fill at 0% opacity draws nothing and its stroke still draws.
#[test]
fn each_solid_draws_on_its_own_in_its_ink() {
    use vectorcraft_doc::color::BlendMode;
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, super::super::ROTATE] {
        let params = json!({"render": {"mode": "rendered", "quality": "low"}});
        let mut n = Node::path(
            NodeId(1),
            square(100.0, 100.0, 100.0),
            Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 8.0),
        );
        n.appearance.effects.push(crate::new_effect(id, &params).unwrap());
        assert_eq!(image_nodes(&drawn(&n)).len(), 1, "{id}: opaque fill and stroke share one image");
        // Appearance::basic holds the fill, then the stroke.
        let mut faint = n.clone();
        if let vectorcraft_doc::AppearanceItem::Stroke(s) = &mut faint.appearance.items[1] {
            s.opacity = 0.5;
        }
        assert_eq!(crate::rendered_warning(&doc, &faint), None, "{id}");
        let inks: Vec<(f32, BlendMode)> = image_nodes(&drawn(&faint)).into_iter().map(|(_, o, b)| (o, b)).collect();
        assert_eq!(inks, [(1.0, BlendMode::Normal), (0.5, BlendMode::Normal)], "{id}: one image for each solid, in the appearance's order");
        let mut gone = n.clone();
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut gone.appearance.items[0] {
            f.opacity = 0.0;
        }
        let inks: Vec<(f32, BlendMode)> = image_nodes(&drawn(&gone)).into_iter().map(|(_, o, b)| (o, b)).collect();
        assert_eq!(inks, [(1.0, BlendMode::Normal)], "{id}: a fill at 0% draws nothing");
    }
}

/// An overlapping fill at 0% opacity does not split or change the image of an opaque fill and stroke.
#[test]
fn a_zero_opacity_solid_does_not_split_opaque_solids() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mut n = Node::path(
        NodeId(1),
        square(100.0, 100.0, 100.0),
        Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 8.0),
    );
    n.appearance
        .effects
        .push(crate::new_effect(super::super::ROTATE, &json!({"shadow": true, "render": {"mode": "rendered", "quality": "low"}})).unwrap());
    let plain = images(&drawn(&n));
    assert_eq!(plain.len(), 1);
    let mut clear = n.appearance.items[0].clone();
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut clear {
        f.opacity = 0.0;
        f.paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    }
    n.appearance.items.push(clear);
    assert_eq!(crate::rendered_warning(&doc, &n), None);
    let with_clear = images(&drawn(&n));
    assert_eq!(with_clear.len(), 1, "the zero-opacity fill does not split the image");
    assert_eq!(image_rect(&with_clear[0]), image_rect(&plain[0]));
    assert_eq!(decoded(&with_clear[0]), decoded(&plain[0]), "the zero-opacity fill neither draws nor casts a shadow");
}

/// With `background: white`, a see-through object draws one white rectangle behind all its images,
/// which keep their background clear, so a later solid's image does not hide an earlier one.
#[test]
fn a_white_background_goes_once_behind_every_image() {
    let params = json!({"render": {"mode": "rendered", "quality": "low", "background": "white"}});
    let mut n = Node::path(
        NodeId(1),
        square(100.0, 100.0, 100.0),
        Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 8.0),
    );
    n.appearance.effects.push(crate::new_effect(super::super::EXTRUDE, &params).unwrap());
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
        f.opacity = 0.5;
    }
    let art = drawn(&n);
    let layers = image_nodes(&art);
    assert_eq!(layers.len(), 2, "the fill's image, then the stroke's");
    let mut paths = vec![];
    art.walk(&mut |c| {
        if let Some(b) = c.path_data().and_then(PathData::bounds) {
            paths.push((b, c.appearance.fill().map(|f| f.paint.clone())));
        }
    });
    assert_eq!(paths, [(image_rect(&layers[0].0), Some(Paint::solid(Color::WHITE)))], "one white rectangle under the images");
    for (i, (image, ..)) in layers.iter().enumerate() {
        assert!(decoded(image).chunks(4).any(|p| p[3] == 0), "image {i} keeps a clear background");
    }
}

/// A rendered 3D effect on a stroke with Shadows on draws its shadow plane behind the fill under it,
/// as the shaded faces draw that shadow behind every fill and stroke, whether the stroke is opaque
/// or see-through.
#[test]
fn a_rendered_effect_on_a_stroke_draws_its_shadow_plane_behind_the_fill() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [crate::REVOLVE, super::super::EXTRUDE] {
        for opacity in [1.0, 0.5] {
            let mut n = Node::path(
                NodeId(11),
                square(100.0, 100.0, 100.0),
                Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 4.0),
            );
            let fx = crate::new_effect(id, &json!({"shadow": true, "render": {"mode": "rendered", "quality": "low"}})).unwrap();
            if let vectorcraft_doc::AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
                s.opacity = opacity;
            }
            n.appearance.items[1].effects_mut().push(fx);
            assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}: {opacity}");
            let art = drawn(&n);
            let kinds: Vec<bool> = art.children().unwrap().iter().map(|c| matches!(c.kind, NodeKind::Image(_))).collect();
            assert_eq!(kinds, [true, false, true], "{id}: {opacity}: the plane's image, the fill, then the stroke's image");
        }
    }
}

/// The art for painted bounds has as many objects as the drawn art, in the same box, when the drawing
/// takes several images, so a limit on the objects gives both builds the same result.
#[test]
fn painted_bounds_count_the_objects_the_drawing_has() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [crate::REVOLVE, super::super::EXTRUDE] {
        for (on_stroke, background) in [(false, "transparent"), (false, "white"), (true, "transparent"), (true, "white")] {
            let what = format!("{id}, on the stroke: {on_stroke}, {background}");
            let mut n = Node::path(
                NodeId(11),
                square(100.0, 100.0, 100.0),
                Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 4.0),
            );
            for item in &mut n.appearance.items {
                match item {
                    vectorcraft_doc::AppearanceItem::Fill(f) => f.opacity = 0.5,
                    vectorcraft_doc::AppearanceItem::Stroke(s) => s.opacity = 0.5,
                }
            }
            let render = json!({"mode": "rendered", "quality": "low", "background": background});
            let fx = crate::new_effect(id, &json!({"shadow": true, "render": render})).unwrap();
            if on_stroke {
                n.appearance.items[1].effects_mut().push(fx);
            } else {
                n.appearance.effects.push(fx);
            }
            let art = three_d_art(Some(&doc), &n, super::super::Build::Draw).unwrap();
            assert!(images(&art).len() > 1, "{what}: the shadow plane and the solid draw an image each");
            let measured = crate::three_d_bounds_art_in(Some(&doc), &n).unwrap();
            assert_eq!(images(&measured).len(), images(&art).len(), "{what}");
            assert_eq!(measured.count_with_masks(), art.count_with_masks(), "{what}");
            assert_eq!(measured.visual_bounds(), art.visual_bounds(), "{what}");
            assert!(images(&measured).iter().all(|i| i.pixels.is_none()), "{what}: no pixels for measurement");
        }
    }
}

/// A member at 0% opacity, which draws nothing, does not widen the image of the members that draw.
#[test]
fn a_solid_at_zero_opacity_does_not_widen_the_image() {
    let member = |id: u64, x: f64, opacity: f32| {
        let mut m = Node::path(NodeId(id), square(x, 100.0, 100.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut m.appearance.items[0] {
            f.opacity = opacity;
        }
        Arc::new(m)
    };
    let params = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "render": {"mode": "rendered", "quality": "low"}});
    let width = |far: f32| {
        let mut g = Node::group(NodeId(10), vec![member(1, 100.0, 1.0), member(2, 1000.0, far)]);
        g.appearance.effects.push(crate::new_effect(super::super::ROTATE, &params).unwrap());
        let found = images(&drawn(&g));
        assert!(!found.is_empty(), "{far}");
        image_rect(&found[0]).width()
    };
    assert!(width(1.0) > 900.0, "both members draw: {}", width(1.0));
    assert!(width(0.0) < 200.0, "the member at 0% is left out: {}", width(0.0));
}

/// With `background: white`, a see-through solid past the pixel limit reports it and draws the
/// shaded faces instead of its images.
#[test]
fn a_large_see_through_solid_on_white_draws_the_shaded_faces() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let params = json!({"render": {"mode": "rendered", "quality": "low", "background": "white", "resolution": 2400}});
    let mut n = inked(solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), params), 0.5, Default::default());
    n.kind = Node::path(NodeId(1), square(0.0, 0.0, 2000.0), Appearance::default()).kind;
    assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(TOO_LARGE));
    let art = drawn(&n);
    assert!(images(&art).is_empty());
    let mut shaded = n.clone();
    shaded.appearance.effects[0].params["render"]["mode"] = json!("shaded");
    assert_eq!(art, drawn(&shaded), "the shaded faces draw");
}

/// Solids that all draw nothing measure nothing: painted bounds take no image rectangle.
#[test]
fn solids_at_zero_opacity_measure_nothing() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        for background in ["transparent", "white"] {
            let n = inked(
                solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "background": background}})),
                0.0,
                Default::default(),
            );
            assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}: {background}");
            let measured = crate::three_d_bounds_art_in(Some(&doc), &n).unwrap();
            assert!(images(&measured).is_empty() && faces_bounds(&measured).is_none(), "{id}: {background}: {measured:?}");
            let art = drawn(&n);
            assert!(image_nodes(&art).is_empty() && faces_bounds(&art).is_none(), "{id}: {background}: {art:?}");
        }
    }
}

/// The images of a see-through object share the pixel limit: a quality that fits one image takes
/// fewer samples once the solid and its shadow plane each draw one, and past the limit at one sample
/// a pixel the shaded faces are drawn.
#[test]
fn layered_images_share_the_pixel_limit() {
    let lighting = Lighting {
        lights: vec![],
        diffusion: vec![],
        ambient: 1.0,
        environment: vectorcraft_three_d::Environment::DEFAULT,
        shade: true,
        shadows: false,
        receiver: None,
    };
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (meshes, _) = scene_of(&n);
    let m = measure(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let pixels = u64::from(m.cols * m.rows);
    let mut limits = Limits::default();
    limits.max_pixels = pixels * 4;
    assert_eq!(measure(&meshes, &lighting, MEDIUM, 72.0, false, &limits).unwrap().samples, 2);
    assert_eq!(measure(&meshes, &lighting, MEDIUM, 72.0, false, &shared_limits(&limits, 2)).unwrap().samples, 1);
    assert!(measure(&meshes, &lighting, MEDIUM, 72.0, false, &shared_limits(&limits, 5)).is_err());
}

/// A Rotate square with one fill, rendered at Low quality at `resolution` ppi.
fn rotated_square(size: f64, resolution: f64) -> Node {
    let mut n = Node::path(NodeId(1), square(100.0, 100.0, size), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
    let params = json!({"render": {"mode": "rendered", "quality": "low", "resolution": resolution}});
    n.appearance.effects.push(crate::new_effect(super::super::ROTATE, &params).unwrap());
    n
}

/// Drawing shares the pixel limit among the images: an object whose one image fits the limit draws
/// the shaded faces once a second, see-through fill makes it two images of the same size.
#[test]
fn drawn_images_share_the_pixel_limit() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let pixels = |resolution: f64| {
        let (meshes, lighting) = scene_of(&rotated_square(200.0, resolution));
        let settings = RenderSettings { quality: 0, resolution: Some(resolution), ..MEDIUM };
        let m = measure(&meshes, &lighting, settings, 72.0, false, &Limits::default()).unwrap();
        u64::from(m.cols) * u64::from(m.rows)
    };
    let max = Limits::default().max_pixels;
    let resolution = (72.0 * (0.75 * max as f64 / pixels(72.0) as f64).sqrt()).round();
    let size = pixels(resolution);
    assert!(size > max / 2 && size <= max, "{size} pixels at {resolution} ppi");
    let one = rotated_square(200.0, resolution);
    assert_eq!(crate::rendered_warning(&doc, &one), None, "one image of {size} pixels fits");
    let mut two = one.clone();
    let mut faint = two.appearance.items[0].clone();
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut faint {
        f.opacity = 0.5;
    }
    two.appearance.items.push(faint);
    assert_eq!(crate::rendered_warning(&doc, &two).as_deref(), Some(TOO_LARGE), "two images of {size} pixels");
    let art = drawn(&two);
    assert!(images(&art).is_empty(), "two images of {size} pixels draw the shaded faces");
    assert!(faces_bounds(&art).is_some());
}

/// An object draws at most 16 images: 16 see-through fills draw 16, and a 17th draws the shaded
/// faces instead.
#[test]
fn more_than_sixteen_images_draw_the_shaded_faces() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let fills = |count: usize| {
        let mut n = rotated_square(20.0, 72.0);
        let mut faint = n.appearance.items[0].clone();
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut faint {
            f.opacity = 0.5;
        }
        n.appearance.items = vec![faint; count];
        n
    };
    let sixteen = fills(16);
    assert_eq!(crate::rendered_warning(&doc, &sixteen), None);
    assert_eq!(image_nodes(&drawn(&sixteen)).len(), 16);
    let seventeen = fills(17);
    assert_eq!(crate::rendered_warning(&doc, &seventeen).as_deref(), Some(TOO_LARGE));
    let art = drawn(&seventeen);
    assert!(images(&art).is_empty(), "17 images draw the shaded faces");
    assert!(faces_bounds(&art).is_some());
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
    let measured = measure(&meshes, &lighting, settings, 72.0, false, &Limits::default()).unwrap();
    let triangles = meshes.iter().map(|m| m.mesh.triangles.len() as u64).sum::<u64>();
    let vertices = meshes.iter().map(|m| m.mesh.positions.len() as u64).sum::<u64>();
    for limit in ["triangles", "vertices", "work"] {
        let mut limits = Limits::default();
        match limit {
            "triangles" => limits.max_triangles = triangles - 1,
            "vertices" => limits.max_vertices = vertices - 1,
            _ => limits.max_work = u64::from(measured.cols) * u64::from(measured.rows),
        }
        assert!(measure(&meshes, &lighting, settings, 72.0, false, &limits).is_ok(), "{limit}: image fits");
        let before = RASTERIZATIONS.with(|count| count.get());
        let checked = check(&meshes, &lighting, Layer::All, settings, 72.0, &limits, &Textures::default());
        assert_eq!(checked.as_ref().map_err(String::as_str), Err(TOO_LARGE), "{limit}");
        assert_eq!(RASTERIZATIONS.with(|count| count.get()), before, "{limit}: check rasterizes");
        assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &limits).map(|_| ()), checked, "{limit}");
    }
}

#[test]
fn check_only_counts_shadow_work_and_lights() {
    let n =
        solid_square(super::super::ROTATE, Color::BLACK, json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightHeight": 90, "shadow": true}));
    let (meshes, lighting) = scene_of(&n);
    assert!(!lighting.lights.is_empty());
    assert!(lighting.shadows);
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
            assert!(check(&meshes, &unlit, Layer::All, settings, 72.0, &limits, &Textures::default()).is_ok());
            assert!(render(&meshes, &unlit, settings, 72.0, false, &limits).is_ok());
            // With Shadows off, no shadow map is made, so the same limit fits.
            let mut unshadowed = lighting.clone();
            unshadowed.shadows = false;
            assert!(check(&meshes, &unshadowed, Layer::All, settings, 72.0, &limits, &Textures::default()).is_ok());
            assert!(render(&meshes, &unshadowed, settings, 72.0, false, &limits).is_ok());
        }
        assert!(measure(&meshes, &lighting, settings, 72.0, false, &limits).is_ok());
        assert_eq!(check(&meshes, &lighting, Layer::All, settings, 72.0, &limits, &Textures::default()), Err(TOO_LARGE.into()), "{limit}");
        assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &limits), Err(TOO_LARGE.into()), "{limit}");
    }
}

/// In a solid's own image the other solids stay in the scene unseen. Check counts no raster work
/// for their triangles, as drawing the image counts none, so a limit the solid's own image fits
/// is a limit it draws within.
#[test]
fn check_counts_raster_work_only_for_drawn_triangles() {
    let n = solid_square(super::super::EXTRUDE, Color::BLACK, json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "shadow": true}));
    let (meshes, lighting) = scene_of(&n);
    assert!(lighting.lights.iter().any(|l| lighting.casts(l)));
    let two = vec![meshes[0].clone(), meshes[0].clone()];
    // At 600 ppi the image's raster work outweighs the draft shadow maps' work.
    let settings = RenderSettings { quality: 0, resolution: Some(600.0), ..MEDIUM };
    let limits = |max_work| {
        let mut limits = Limits::default();
        limits.max_work = max_work;
        limits
    };
    let fits = |max_work| check(&meshes[..1], &lighting, Layer::Solid(0), settings, 72.0, &limits(max_work), &Textures::default()).is_ok();
    let (mut lo, mut hi) = (0, Limits::default().max_work);
    assert!(fits(hi));
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let one = hi;
    assert!(
        check(&two, &lighting, Layer::Solid(0), settings, 72.0, &limits(one), &Textures::default()).is_ok(),
        "the unseen duplicate adds no raster work"
    );
    assert!(
        check(&two, &lighting, Layer::All, settings, 72.0, &limits(one), &Textures::default()).is_err(),
        "drawing both solids takes more raster work than the solid's own image"
    );
    assert!(
        measure(&two, &lighting, settings, 72.0, false, &limits(one))
            .and_then(|measured| render_layer(&two, &lighting, Layer::Solid(0), settings, measured, &limits(one), &Textures::default()))
            .is_ok(),
        "the image draws within the limit check accepts"
    );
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
    assert!(measure(&meshes, &lighting, settings, 72.0, false, &Limits::default()).is_ok());
    let before = RASTERIZATIONS.with(|count| count.get());
    assert_eq!(art(None, NodeId(1), &lighting, &meshes, settings, false, true).map(|_| ()), Err(TOO_LARGE.into()));
    assert_eq!(RASTERIZATIONS.with(|count| count.get()), before);
    assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &Limits::default()), Err(TOO_LARGE.into()));
}

/// The page cells (1 pt squares, by their top-left corner) where the rendered image of `n` shows
/// a shadow: covered past alpha 16 outside the bounds of `n`'s shaded faces without a shadow.
/// The opaque object keeps its solid and shadows in one image.
fn shadow_cells(n: &Node) -> Vec<(i64, i64)> {
    let mut bare = n.clone();
    bare.appearance.effects[0].params["shadow"] = json!(false);
    bare.appearance.effects[0].params["render"] = json!({"mode": "shaded"});
    let solid = faces_bounds(&drawn(&bare)).unwrap();
    let list = images(&drawn(n));
    assert_eq!(list.len(), 1, "the opaque solid and its shadows share one image");
    let i = &list[0];
    let decoded = image::load_from_memory(&i.pixels.as_ref().unwrap().bytes).unwrap().to_rgba8();
    let [sx, _, _, sy, x0, y0] = i.xf.as_coeffs();
    let mut out = vec![];
    for (x, y, p) in decoded.enumerate_pixels() {
        let (px, py) = (x0 + (f64::from(x) + 0.5) * sx, y0 + (f64::from(y) + 0.5) * sy);
        if p[3] > 16 && !solid.inflate(1.0, 1.0).contains(Point::new(px, py)) {
            out.push((px.floor() as i64, py.floor() as i64));
        }
    }
    out
}

/// A 100 pt square extruded face-on under two low lights, from the right and from the left, at
/// Intensity `right` and `left` (percent), with Shadows `shadow`, rendered.
fn two_lights(right: f64, left: f64, shadow: bool) -> Node {
    solid_square(
        super::super::EXTRUDE,
        Color::rgb(0.7, 0.7, 0.7),
        json!({
            "depth": 40, "rotationX": 0, "rotationY": 0, "rotationZ": 0, "shadow": shadow,
            "lights": [{"rotation": 0, "height": 30, "intensity": right}, {"rotation": 180, "height": 30, "intensity": left}],
            "render": {"mode": "rendered", "quality": "low"}
        }),
    )
}

/// Rendered with Shadows on, each light casts its own shadow on the shadow plane: two lights from
/// opposite sides darken one region on each side of the solid. With Shadows off neither appears,
/// and a light at Intensity 0 casts none.
#[test]
fn every_light_casts_a_shadow_on_the_plane() {
    let center = 150.0;
    let sides = |cells: &[(i64, i64)]| {
        let left = cells.iter().filter(|c| (c.0 as f64) < center).count();
        (left, cells.len() - left)
    };
    let (left, right) = sides(&shadow_cells(&two_lights(100.0, 100.0, true)));
    assert!(left > 50 && right > 50, "two lights: {left} shadow cells on the left, {right} on the right");
    let (left, right) = sides(&shadow_cells(&two_lights(100.0, 0.0, true)));
    assert!(left > 50, "the light from the right casts {left} cells to the left");
    assert_eq!(right, 0, "the light at Intensity 0 casts {right} cells to the right");
    let (left, right) = sides(&shadow_cells(&two_lights(0.0, 100.0, true)));
    assert!(right > 50 && left == 0, "the light from the left alone: {left} left, {right} right");
    assert_eq!(shadow_cells(&two_lights(100.0, 100.0, false)), vec![], "Shadows off");
}

/// Full Softness widens the shadow's transition on the plane by several image pixels at both
/// resolutions in the opaque object's combined image, including with multiple samples per pixel.
#[test]
fn softness_widens_the_shadow_edge_on_the_plane() {
    for (resolution, quality) in [(72.0, "low"), (144.0, "medium")] {
        let transition = |softness| {
            let n = solid_square(
                super::super::EXTRUDE,
                Color::rgb(0.7, 0.7, 0.7),
                json!({
                    "depth": 40, "rotationX": 0, "rotationY": 0, "rotationZ": 0,
                    "shadow": true, "shadowDistance": 50, "lightHeight": 45, "lightRotation": 0,
                    "lightIntensity": 100, "lightSoftness": softness,
                    "render": {"mode": "rendered", "quality": quality, "resolution": resolution}
                }),
            );
            let list = images(&drawn(&n));
            assert_eq!(list.len(), 1, "the opaque solid and its shadows share one image");
            let image = &list[0];
            let decoded = image::load_from_memory(&image.pixels.as_ref().unwrap().bytes).unwrap().to_rgba8();
            let [sx, _, _, sy, x0, y0] = image.xf.as_coeffs();
            let y = ((150.0 - y0) / sy).floor() as u32;
            assert!(y < decoded.height());
            let alpha: Vec<u8> =
                (0..decoded.width()).filter(|x| x0 + (f64::from(*x) + 0.5) * sx < 99.0).map(|x| decoded.get_pixel(x, y)[3]).collect();
            assert!(alpha.contains(&0), "the plane includes an unshadowed region");
            assert!(alpha.iter().any(|a| *a >= 120), "the plane includes a fully shadowed region");
            alpha.iter().filter(|a| **a > 8 && **a < 120).count()
        };
        let (hard, soft) = (transition(0), transition(100));
        assert!(soft > hard + (8.0 * resolution / 72.0) as usize, "{resolution} ppi, {quality}: {hard} hard transition pixels, {soft} soft");
    }
}

/// Measuring the selection with Use Preview Bounds builds the vector art of a rendered 3D object
/// and makes no image; drawing it makes one.
#[test]
fn preview_bounds_do_not_rasterize() {
    let mut doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let layer = doc.layers[0].id;
    for (k, id) in FOUR.into_iter().enumerate() {
        let mut n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "quality": "low"}}));
        n.id = NodeId(100 + k as u64);
        doc.insert(Some(layer), k, n).unwrap();
    }
    let ids: Vec<NodeId> = (0..4).map(|k| NodeId(100 + k)).collect();
    let before = RASTERIZATIONS.with(|count| count.get());
    assert!(crate::preview::bounds_of(&doc, &ids, true).is_some());
    assert_eq!(RASTERIZATIONS.with(|count| count.get()), before, "measuring rasterizes");
    for id in &ids {
        assert_eq!(images(&drawn(doc.node(*id).unwrap())).len(), 1, "{id:?}");
    }
    assert_eq!(RASTERIZATIONS.with(|count| count.get()), before + 4, "drawing rasterizes once for each object");
}

/// Painted measurements include the image rectangle under opposite lights without rasterizing,
/// while drawing uses one image for the opaque Normal object and preview measurements keep the vector art.
#[test]
fn painted_bounds_include_every_lights_shadow_without_rasterizing() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        let mut n = two_lights(100.0, 100.0, true);
        n.appearance.effects[0].id = id.into();
        let before = RASTERIZATIONS.with(|count| count.get());
        let measured = crate::three_d_bounds_art_in(Some(&doc), &n).unwrap();
        let bounds = measured.visual_bounds().unwrap();
        let measured_images = images(&measured);
        assert_eq!(measured_images.len(), 1, "{id}: measures the rendered image");
        assert!(measured_images[0].pixels.is_none(), "{id}: no pixels for measurement");
        assert_eq!(RASTERIZATIONS.with(|count| count.get()), before, "{id}: measuring rasterizes");
        let drawn_images = images(&drawn(&n));
        assert_eq!(drawn_images.len(), 1, "{id}: draws the solid and its shadows in one image");
        let image = Node::new(n.id, NodeKind::Image(Box::new(drawn_images[0].clone()))).visual_bounds().unwrap();
        assert!(bounds.x0 <= image.x0 && bounds.y0 <= image.y0 && bounds.x1 >= image.x1 && bounds.y1 >= image.y1, "{id}: {bounds:?} holds {image:?}");
        let mut bare = n.clone();
        bare.appearance.effects[0].params["shadow"] = json!(false);
        let bare = crate::three_d_bounds_art_in(Some(&doc), &bare).unwrap().visual_bounds().unwrap();
        assert!(bounds.x0 < bare.x0 && bounds.x1 > bare.x1, "{id}: shadows extend on both sides");
        assert!(images(&faces_of(&doc, &n)).is_empty(), "{id}: preview keeps vector art");
    }
}

/// Drawing the same object again reuses its image; changing its geometry, its material, the
/// resolution or the document's raster resolution makes a new one.
#[test]
fn rendered_images_are_reused_until_an_input_changes() {
    let count = || RASTERIZATIONS.with(|count| count.get());
    let base = json!({"render": {"mode": "rendered", "quality": "low"}});
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), base.clone());
    let doc = |ppi: f64| {
        let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
        d.raster_effects_ppi = ppi;
        d
    };
    let draw = |d: &vectorcraft_doc::Document, n: &Node| images(&super::super::solid_art_drawn_in(Some(d), n).unwrap()).len();
    let start = count();
    assert_eq!(draw(&doc(72.0), &n), 1);
    assert_eq!(count(), start + 1);
    assert_eq!(draw(&doc(72.0), &n), 1);
    assert_eq!(count(), start + 1, "a redraw rasterizes again");
    let mut moved = Node::path(NodeId(1), square(130.0, 100.0, 100.0), Appearance::default());
    moved.appearance = n.appearance.clone();
    assert_eq!(draw(&doc(72.0), &moved), 1);
    assert_eq!(count(), start + 2, "moving the object reuses the image");
    let mut rough = n.clone();
    rough.appearance.effects[0].params["material"] = json!({"roughness": 0.9});
    assert_eq!(draw(&doc(72.0), &rough), 1);
    assert_eq!(count(), start + 3, "a new roughness reuses the image");
    let mut fine = n.clone();
    fine.appearance.effects[0].params["render"] = json!({"mode": "rendered", "quality": "low", "resolution": 144});
    assert_eq!(draw(&doc(72.0), &fine), 1);
    assert_eq!(count(), start + 4, "a new resolution reuses the image");
    assert_eq!(draw(&doc(150.0), &n), 1);
    assert_eq!(count(), start + 5, "a new document resolution reuses the image");
}

/// The draft art, drawn while a 3D and Materials panel control is dragged, holds the image Low
/// quality draws at every quality, and reuses it; the drawn art keeps the effect's own quality.
#[test]
fn a_draft_draws_the_low_quality_image() {
    let pixels = |art: &Node| images(art).iter().map(|i| i.pixels.as_ref().map(|b| b.bytes.to_vec())).collect::<Vec<_>>();
    let draft = |n: &Node| {
        crate::revolve_art_draft_in(None, n).or_else(|| super::super::solid_art_draft_in(None, n)).unwrap_or_else(|| panic!("no draft art for {n:?}"))
    };
    for id in FOUR {
        let at = |quality: &str| solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "quality": quality}}));
        let (low, high) = (at("low"), at("high"));
        let low_image = pixels(&drawn(&low));
        assert_eq!(low_image.len(), 1, "{id}: Low draws one image");
        assert_ne!(pixels(&drawn(&high)), low_image, "{id}: High draws its own image");
        let before = RASTERIZATIONS.with(|count| count.get());
        assert_eq!(pixels(&draft(&high)), low_image, "{id}: a draft of High draws the Low image");
        assert_eq!(pixels(&draft(&low)), low_image, "{id}: a draft of Low draws the Low image");
        assert_eq!(RASTERIZATIONS.with(|count| count.get()), before, "{id}: a draft reuses the Low image");
        let group = |quality: &str| {
            let member =
                Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
            let mut g = Node::group(NodeId(10), vec![std::sync::Arc::new(member)]);
            g.appearance.effects.push(crate::new_effect(id, &json!({"render": {"mode": "rendered", "quality": quality}})).unwrap());
            g
        };
        let low_group = pixels(&drawn(&group("low")));
        assert_eq!(low_group.len(), 1, "{id}: a Low group draws one image");
        assert_eq!(pixels(&draft(&group("high"))), low_group, "{id}: a draft of a High group draws the Low image");
    }
}

/// Invert Colors on an object changes the colors its image is rendered from, in the drawn art and in the draft:
/// a blue square gets the image of a yellow one. The adjustment stays hidden in its place in the list.
#[test]
fn an_adjustment_of_the_object_recolors_what_its_image_is_rendered_from() {
    let pixels = |art: &Node| images(art).iter().map(|i| i.pixels.as_ref().map(|b| b.bytes.to_vec())).collect::<Vec<_>>();
    let draft =
        |n: &Node| crate::revolve_art_draft_in(None, n).or_else(|| super::super::solid_art_draft_in(None, n)).expect("the effect builds a draft");
    for id in FOUR {
        let params = json!({"render": {"mode": "rendered", "quality": "medium"}});
        let of = |r: f32, g: f32, b: f32| solid_square(id, Color::rgb(r, g, b), params.clone());
        let (yellow, blue) = (of(1.0, 1.0, 0.0), of(0.0, 0.0, 1.0));
        let mut inverted = blue.clone();
        inverted.appearance.effects.insert(0, crate::new_effect(crate::addons::color::INVERT, &json!({})).unwrap());
        assert_eq!(pixels(&drawn(&yellow)).len(), 1, "{id}: one image");
        assert_ne!(pixels(&drawn(&blue)), pixels(&drawn(&yellow)), "{id}: the colors show");
        assert_eq!(pixels(&drawn(&inverted)), pixels(&drawn(&yellow)), "{id}: drawn");
        assert_eq!(pixels(&draft(&inverted)), pixels(&draft(&yellow)), "{id}: draft");

        let source = recolored_source(None, &inverted, id == crate::REVOLVE).unwrap();
        let listed = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(listed(&source), listed(&inverted), "{id}: the effects keep their places");
        assert_eq!(source.appearance.effects.iter().map(|e| e.visible).collect::<Vec<_>>(), [false, true], "{id}");
    }
}

/// The colors of the filled paths in `art`, in drawing order.
fn fill_colors(art: &Node) -> Vec<String> {
    let mut out = vec![];
    art.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Path { .. }) {
            out.extend(c.appearance.fill_paint().color().map(|c| c.to_hex()));
        }
    });
    out
}

/// A shaded Revolve on the fill of a path draws in place of the Rendered Extrude & Bevel on the object, so
/// the object's adjustment waits for the shaded faces. On the fill of a group it draws nothing: the group
/// draws its own effect's image, rendered from the adjusted colors.
#[test]
fn an_adjustment_goes_with_the_3d_effect_that_is_drawn() {
    use vectorcraft_doc::color::{Gradient, GradientPaint};
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let params = json!({"render": {"mode": "rendered", "quality": "low"}});
    let revolve = || crate::new_effect(crate::REVOLVE, &json!({})).unwrap();
    let inverted = |n: &Node| {
        let mut n = n.clone();
        n.appearance.effects.push(crate::new_effect(crate::addons::color::INVERT, &json!({})).unwrap());
        n
    };
    let drawn_in = |n: &Node| three_d_art_drawn_in(Some(&doc), n, false).expect("the 3D effect draws");

    let mut path = solid_square(super::super::EXTRUDE, Color::rgb(0.0, 0.0, 1.0), params.clone());
    path.appearance.fill_mut().unwrap().effects.push(revolve());
    let shaded = fill_colors(&drawn_in(&path).0);
    assert!(!shaded.is_empty());
    let (art, recolored) = drawn_in(&inverted(&path));
    assert_eq!((fill_colors(&art), images(&art).len(), recolored), (shaded.clone(), 0, false));
    assert!(!makes_image(Some(&doc), &inverted(&path)));
    // Nor does a Rendered Revolve on a fill without paint make an image.
    let mut unpainted = vectorcraft_doc::FillLayer::new(Paint::None);
    unpainted.effects.push(crate::new_effect(crate::REVOLVE, &params).unwrap());
    path.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(unpainted));
    let (art, recolored) = drawn_in(&inverted(&path));
    assert_eq!((fill_colors(&art), images(&art).len(), recolored), (shaded, 0, false));
    assert!(!makes_image(Some(&doc), &inverted(&path)));

    let group = |paint: Paint| {
        let member = Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(paint, Paint::None, 0.0));
        let mut g = Node::group(NodeId(10), vec![Arc::new(member)]);
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
        fill.effects.push(revolve());
        g.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
        g.appearance.effects.push(crate::new_effect(super::super::EXTRUDE, &params).unwrap());
        g
    };
    let pixels = |art: &Node| images(art).iter().filter_map(|i| i.pixels.as_ref().map(|b| b.bytes.to_vec())).collect::<Vec<_>>();
    let (blue, yellow) = (group(Paint::solid(Color::rgb(0.0, 0.0, 1.0))), group(Paint::solid(Color::rgb(1.0, 1.0, 0.0))));
    let want = pixels(&drawn_in(&yellow).0);
    assert_eq!(want.len(), 1);
    let (art, recolored) = drawn_in(&inverted(&blue));
    assert_eq!((pixels(&art), recolored), (want, true));
    assert!(makes_image(Some(&doc), &inverted(&blue)));
    assert!(crate::exports_three_d(&blue));
    let gradient = group(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
    assert_eq!(own_rendered_warning(&doc, &gradient).as_deref(), Some(OPAQUE_ONLY));
}

/// The art made only for its image has no shaded faces when the image can't be made, as with a gradient fill.
#[test]
fn art_made_for_its_image_builds_no_faces_without_one() {
    use super::super::Build;
    use vectorcraft_doc::color::{Gradient, GradientPaint};
    for id in FOUR {
        let mut n = solid_square(id, Color::BLACK, json!({"render": {"mode": "rendered", "quality": "low"}}));
        n.appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let faces = |build: Build| three_d_art(None, &n, build).is_some_and(|art| faces_bounds(&art).is_some());
        assert_eq!([Build::Draw, Build::DrawImage, Build::Draft, Build::DraftImage].map(faces), [true, false, true, false], "{id}");
    }
}

/// A group whose 3D effect holds a member with a blending mode or an opacity mask draws the shaded
/// faces, which apply them; without either, the group draws the image.
#[test]
fn masked_or_blended_members_draw_the_shaded_faces() {
    for id in FOUR {
        let group = |member: Node| {
            let mut g = Node::group(NodeId(10), vec![std::sync::Arc::new(member)]);
            g.appearance.effects.push(crate::new_effect(id, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
            g
        };
        let member =
            || Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
        let art = drawn(&group(member()));
        assert_eq!(images(&art).len(), 1, "{id}: plain member");
        let mut blended = member();
        blended.blend = vectorcraft_doc::color::BlendMode::Multiply;
        let art = drawn(&group(blended));
        assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "{id}: blended member");
        let mut masked = member();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(member(), false)));
        let art = drawn(&group(masked));
        assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "{id}: masked member");
    }
}

/// The page rectangle image `i` covers.
fn image_rect(i: &vectorcraft_doc::ImageObject) -> Rect {
    let [a, _, _, d, e, f] = i.xf.as_coeffs();
    Rect::new(e, f, e + a * f64::from(i.width), f + d * f64::from(i.height))
}

/// Revolve on a group draws one image of every member's surface, over the area of the shaded faces
/// of all of them, and its painted bounds are that image's rectangle; nothing is reported.
#[test]
fn revolve_on_a_group_draws_one_image_of_every_member() {
    let doc = vectorcraft_doc::Document::new(600.0, 400.0);
    let member =
        |id: u64, x: f64, color: Color| Node::path(NodeId(id), square(x, 100.0, 100.0), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    let members =
        vec![std::sync::Arc::new(member(11, 100.0, Color::rgb(0.2, 0.5, 0.8))), std::sync::Arc::new(member(12, 300.0, Color::rgb(0.8, 0.3, 0.2)))];
    let mut group = Node::group(NodeId(10), members);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &group), None, "a group's rendered Revolve reports a fallback");
    let art = crate::revolve_art_drawn_in(Some(&doc), &group).unwrap();
    let found = images(&art);
    assert_eq!(found.len(), 1, "a group's Revolve draws one image of every member, not the shaded faces");
    assert!(faces_bounds(&art).is_none(), "a group's rendered Revolve draws no shaded faces");
    let shaded = faces_bounds(&crate::revolve_art_in(Some(&doc), &group).unwrap()).unwrap();
    let rect = image_rect(&found[0]);
    let grown = rect.inflate(1.0, 1.0);
    assert!(grown.contains(shaded.origin()) && grown.contains(Point::new(shaded.x1, shaded.y1)), "the image {rect:?} misses the faces {shaded:?}");
    let bounds = crate::three_d_bounds_art_in(Some(&doc), &group).unwrap();
    let measured = images(&bounds);
    assert_eq!(measured.len(), 1, "the painted bounds of a group's rendered Revolve are its image's rectangle");
    assert_eq!(image_rect(&measured[0]), rect);
}

/// A group's rendered Revolve draws the shaded faces, and reports why, when a member is not opaque.
#[test]
fn revolve_on_a_group_with_a_see_through_member_draws_the_shaded_faces() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mut member =
        Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
    member.opacity = 0.5;
    let mut group = Node::group(NodeId(10), vec![std::sync::Arc::new(member)]);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &group).as_deref(), Some(GROUP_OPAQUE_ONLY), "member at 50%");
    let art = drawn(&group);
    assert!(images(&art).is_empty() && faces_bounds(&art).is_some(), "member at 50%");
    let mut fill = Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut fill.appearance.items[0] {
        f.blend = vectorcraft_doc::color::BlendMode::Multiply;
    }
    let mut group = Node::group(NodeId(10), vec![std::sync::Arc::new(fill)]);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &group).as_deref(), Some(GROUP_OPAQUE_ONLY), "a member's fill in Multiply");
    assert!(images(&drawn(&group)).is_empty(), "a member's fill in Multiply");
}

/// A member with no surface paint does not prevent the group's Revolve from rendering.
#[test]
fn revolve_on_a_group_ignores_blending_on_an_unpainted_member() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let painted = Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
    let mut unpainted = Node::path(NodeId(12), square(250.0, 100.0, 100.0), Appearance::basic(Paint::None, Paint::None, 0.0));
    unpainted.blend = vectorcraft_doc::color::BlendMode::Multiply;
    let mut group = Node::group(NodeId(10), vec![std::sync::Arc::new(painted), std::sync::Arc::new(unpainted)]);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &group), None);
    assert_eq!(images(&drawn(&group)).len(), 1);
}

/// A group whose members can't be revolved reports why in rendered mode.
#[test]
fn revolve_on_a_group_that_cant_be_revolved_reports_why() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mut group = Node::group(NodeId(10), vec![]);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    let warning = crate::rendered_warning(&doc, &group);
    assert!(warning.as_deref().is_some_and(|w| w.starts_with("Revolve requires")), "an empty group's rendered Revolve reports {warning:?}");
    // An image with a fill of its own inside a clipping group is refused while the clipping group
    // is resolved, before the members are listed.
    let mut clip = Node::path(NodeId(21), square(100.0, 100.0, 100.0), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut image = Node::new(
        NodeId(22),
        NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: craft_geom::Affine::translate((150.0, 150.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    image.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let clipped = Node::new(NodeId(20), NodeKind::Group { children: vec![std::sync::Arc::new(clip), std::sync::Arc::new(image)], clip: true });
    let mut group = Node::group(NodeId(10), vec![std::sync::Arc::new(clipped.clone())]);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    let warning = crate::rendered_warning(&doc, &group);
    assert!(warning.as_deref().is_some_and(|w| w.contains("trace it first")), "a clipped image's rendered Revolve reports {warning:?}");
    // A clipping group draws no Revolve on its own fill, so that one reports nothing.
    let mut on_fill = clipped;
    on_fill.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    on_fill.appearance.items[0].effects_mut().push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &on_fill), None, "a clipping group's fill Revolve");
}

/// A group's rendered Revolve reports when no member has a fill or stroke.
#[test]
fn revolve_on_a_group_without_surface_paint_reports_why() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let member = Node::path(NodeId(11), square(100.0, 100.0, 100.0), Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut group = Node::group(NodeId(10), vec![std::sync::Arc::new(member)]);
    group.appearance.effects.push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &group).as_deref(), Some("Revolve requires a group holding a shape with a fill or stroke"));
}

/// Revolve on a fill, or on a stroke, draws an image of that paint's surface under the effects
/// after it, with nothing reported; with both, each draws its own image. A fill at 50% draws the
/// shaded faces and reports why.
#[test]
fn revolve_on_a_fill_or_a_stroke_draws_its_image() {
    use vectorcraft_doc::AppearanceItem;
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let rendered = || crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap();
    let painted = || {
        Node::path(
            NodeId(11),
            square(100.0, 100.0, 100.0),
            Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 4.0),
        )
    };
    let at = |n: &Node, stroke: bool| n.appearance.items.iter().position(|i| matches!(i, AppearanceItem::Stroke(_)) == stroke).unwrap();
    for stroke in [false, true] {
        let mut n = painted();
        let i = at(&n, stroke);
        n.appearance.items[i].effects_mut().push(rendered());
        n.appearance.items[i].effects_mut().push(crate::new_effect("stylize.dropShadow", &json!({})).unwrap());
        assert_eq!(crate::rendered_warning(&doc, &n), None, "stroke {stroke}: a paint's rendered Revolve reports a fallback");
        let art = crate::revolve_art_drawn_in(Some(&doc), &n).unwrap();
        let mut later = vec![];
        art.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Image(_)) {
                later.push(c.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>());
            }
        });
        assert_eq!(later, [["stylize.dropShadow"]], "stroke {stroke}: Revolve on one paint draws one image under the effects after it");
    }
    let mut both = painted();
    for item in &mut both.appearance.items {
        item.effects_mut().push(rendered());
    }
    assert_eq!(images(&crate::revolve_art_drawn_in(Some(&doc), &both).unwrap()).len(), 2, "each paint draws its own image");
    let mut faint = painted();
    let i = at(&faint, false);
    faint.appearance.items[i].effects_mut().push(rendered());
    if let AppearanceItem::Fill(f) = &mut faint.appearance.items[i] {
        f.opacity = 0.5;
    }
    assert_eq!(crate::rendered_warning(&doc, &faint), None, "fill at 50%");
    let faint_art = crate::revolve_art_drawn_in(Some(&doc), &faint).unwrap();
    let inks: Vec<f32> = image_nodes(&faint_art).into_iter().map(|(_, o, _)| o).collect();
    assert_eq!(inks, [0.5], "fill at 50% draws its image at 50%");
    assert_eq!(crate::rendered_warning(&doc, &solid_square(crate::REVOLVE, Color::BLACK, json!({"render": {"mode": "rendered"}}))), None);
}

/// A rendered Revolve on an empty fill profile reports why it cannot render.
#[test]
fn revolve_on_an_empty_fill_profile_reports_why() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mut n = Node::path(NodeId(1), PathData::new(vec![]), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.appearance.items[0].effects_mut().push(crate::new_effect(crate::REVOLVE, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some("Revolve requires a shape with at least two anchors"));
}

/// Baking a rendered object's appearance, as an envelope with Distort Appearance does, keeps its
/// image, for Revolve and the other 3D effects.
#[test]
fn baked_appearance_keeps_the_rendered_image() {
    for id in FOUR {
        let n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"render": {"mode": "rendered", "quality": "low"}}));
        let baked = crate::bake_appearance(None, &n).unwrap_or_else(|| panic!("{id}: nothing baked"));
        assert_eq!(images(&baked).len(), 1, "{id}: the baked appearance has no image");
    }
}

/// The page point the clip matrix `m` takes mesh point `p` to over image `rect`: the point goes
/// into the scene's frame (y down), through `m`, and from the image's normalized coordinates onto
/// the page.
fn clipped(m: [[f32; 4]; 4], rect: Rect, p: [f64; 3]) -> Point {
    let v = [p[0], -p[1], p[2], 1.0];
    let row = |r: usize| (0..4).map(|c| f64::from(m[r][c]) * v[c]).sum::<f64>();
    let w = row(3);
    let (x, y) = (row(0) / w, row(1) / w);
    Point::new(rect.x0 + (x + 1.0) / 2.0 * rect.width(), rect.y0 + (1.0 - y) / 2.0 * rect.height())
}

/// The scene's clip matrix places every mesh point where the effect's projection draws it, within
/// 1e-3 pt, for each of the four effects without perspective and at 60 and 160 degrees.
#[test]
fn the_clip_matrix_places_every_mesh_point_where_the_projection_does() {
    for id in FOUR {
        for perspective in [0.0, 60.0, 160.0] {
            let n = solid_square(id, Color::rgb(0.2, 0.5, 0.8), json!({"perspectiveAngle": perspective}));
            let (meshes, lighting) = scene_of(&n);
            let m = measure(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap_or_else(|e| panic!("{id} {perspective}: {e}"));
            let mut worst = 0.0f64;
            for p in meshes.iter().flat_map(|s| &s.mesh.positions) {
                worst = worst.max(clipped(m.clip, m.rect, *p).distance(m.projection.project(*p)));
            }
            assert!(worst < 1e-3, "{id} at {perspective} degrees: a mesh point lands {worst} pt from its projected point");
        }
    }
}

/// A square facing the viewer covers every pixel more than one pixel inside its outline and none
/// more than one pixel outside it.
#[test]
fn the_image_covers_the_area_the_faces_cover() {
    let n = solid_square(super::super::ROTATE, Color::rgb(0.2, 0.5, 0.8), json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0}));
    let (meshes, lighting) = scene_of(&n);
    let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let face = faces_bounds(&super::super::solid_art_in(None, &n).unwrap()).unwrap();
    let (mut inside, mut outside) = (0, 0);
    for y in 0..image.rows {
        for x in 0..image.cols {
            let center = Point::new(image.rect.x0 + f64::from(x) + 0.5, image.rect.y0 + f64::from(y) + 0.5);
            let a = pixel(&image, x, y)[3];
            if face.inset(-1.0).contains(center) {
                inside += 1;
                assert_eq!(a, 255, "pixel {x}, {y} inside the face");
            } else if !face.inset(1.0).contains(center) {
                outside += 1;
                assert_eq!(a, 0, "pixel {x}, {y} outside the face");
            }
        }
    }
    assert!(inside > 9000, "{inside} pixels inside");
    assert!(outside + inside > 0);
}

/// The depth buffer decides which surface shows: with the mesh's triangles in reverse order, every
/// pixel inside the turned solid shows the same surface.
#[test]
fn the_nearer_surface_shows_whatever_order_the_triangles_come_in() {
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({"rotationX": 40, "rotationY": 50, "rotationZ": 0, "shade": true}));
    let (meshes, lighting) = scene_of(&n);
    let mut reversed = meshes.clone();
    for m in &mut reversed {
        m.mesh.triangles.reverse();
    }
    let a = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let b = render(&reversed, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    assert_eq!((a.cols, a.rows), (b.cols, b.rows));
    let differ = a
        .pixels
        .chunks(4)
        .zip(b.pixels.chunks(4))
        .filter(|(p, q)| p[3] == 255 && q[3] == 255 && p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 2))
        .count();
    let covered = a.pixels.chunks(4).filter(|p| p[3] == 255).count();
    assert!(covered > 5000, "{covered}");
    assert!(differ * 100 <= covered, "{differ} of {covered} covered pixels change with the triangle order");
}

/// Cook-Torrance with GGX, Smith-Schlick `k = (r + 1)² / 8` and Schlick's Fresnel, times N·L, for
/// linear base color `base`, `metallic` and `rough` along unit normal `n`, view `v` and light `l`.
fn cook_torrance(base: f64, metallic: f64, rough: f64, n: [f64; 3], v: [f64; 3], l: [f64; 3]) -> f64 {
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let h = [v[0] + l[0], v[1] + l[1], v[2] + l[2]];
    let len = dot(h, h).sqrt();
    let h = h.map(|c| c / len);
    let (n_l, n_v, n_h, v_h) = (dot(n, l), dot(n, v), dot(n, h), dot(v, h));
    let a2 = (rough * rough).powi(2);
    let d = a2 / (std::f64::consts::PI * (n_h * n_h * (a2 - 1.0) + 1.0).powi(2));
    let k = (rough + 1.0).powi(2) / 8.0;
    let g = (n_v / (n_v * (1.0 - k) + k)) * (n_l / (n_l * (1.0 - k) + k));
    let f0 = 0.04 * (1.0 - metallic) + base * metallic;
    let f = f0 + (1.0 - f0) * (1.0 - v_h).powi(5);
    let spec = d * g / (4.0 * n_v * n_l);
    let kd = (1.0 - f) * (1.0 - metallic);
    (kd * base / std::f64::consts::PI + f * spec) * n_l * std::f64::consts::PI
}

/// A face toward the viewer under one light at 45 degrees, Ambient 0, Roughness 0.5, Metallic 0
/// and 1: its center equals the Cook-Torrance formula times the light's color, within 1e-3 linear.
#[test]
fn a_lit_face_matches_the_shading_formula() {
    for metallic in [0.0, 1.0] {
        let n = solid_square(
            super::super::ROTATE,
            Color::rgb(0.5, 0.5, 0.5),
            json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightHeight": 45, "lightIntensity": 100, "ambient": 0,
                "material": {"roughness": 0.5, "metallic": metallic}}),
        );
        let (meshes, lighting) = scene_of(&n);
        let settings = RenderSettings { quality: 0, ..MEDIUM };
        let m = measure(&meshes, &lighting, settings, 72.0, false, &Limits::default()).unwrap();
        let scene = scene(&meshes, &lighting, Layer::All, &m, &Textures::default()).unwrap();
        assert_eq!(scene.lights.len(), 1);
        let light = &scene.lights[0];
        let target = craft_raster3d::try_render(&scene, &Limits::default()).unwrap();
        let got = target.color[(m.rows / 2 * m.cols + m.cols / 2) as usize];
        let l = light.dir.map(|c| -f64::from(c));
        let base = f64::from(srgb_to_linear(0.5));
        let want = cook_torrance(base, metallic, 0.5, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], l) * f64::from(light.color[0]);
        assert!((f64::from(got[0]) - want).abs() < 1e-3, "metallic {metallic}: {} against {want}", got[0]);
        assert_eq!(got[3], 1.0);
    }
}

/// A polished white metal plane turned by `x` and `y` degrees about the page's axes, under Ambient
/// Light 100% alone, with the environment settings `environment`.
fn mirror(x: f64, y: f64, environment: &Value) -> Node {
    let mut params = json!({"rotationX": x, "rotationY": y, "rotationZ": 0, "lightIntensity": 0, "ambient": 100,
        "material": {"roughness": 0, "metallic": 1}});
    for (key, value) in environment.as_object().unwrap() {
        params[key] = value.clone();
    }
    solid_square(super::super::ROTATE, Color::WHITE, params)
}

/// The linear radiance of `environment` in direction `d` (x right, y down, z toward the viewer),
/// read from its smoothest level between the four texels nearest it.
fn radiance(environment: vectorcraft_three_d::Environment, d: [f64; 3]) -> f64 {
    let level = &environment.levels().unwrap()[0];
    let (w, h) = (f64::from(level.width), f64::from(level.height));
    let azimuth = d[0].atan2(d[2]).to_degrees() - environment.rotation();
    let x = (0.5 + azimuth / 360.0).rem_euclid(1.0) * w - 0.5;
    let y = (-d[1]).acos() / std::f64::consts::PI * h - 0.5;
    let texel = |x: f64, y: f64| {
        let at = y.clamp(0.0, h - 1.0) * w + x.rem_euclid(w);
        f64::from(level.radiance[at as usize][0])
    };
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let row = |y: f64| texel(x0, y) * (1.0 - tx) + texel(x0 + 1.0, y) * tx;
    (row(y0) * (1.0 - ty) + row(y0 + 1.0) * ty) * environment.intensity()
}

/// The rendered image reflects the chosen environment from the side the plane faces, turned and
/// scaled as set: of four planes turned to different sides, one mirrors Studio Contrast's key light
/// and one does not, and each has the environment's light in the direction it mirrors.
#[test]
fn a_mirror_plane_renders_the_environment_it_faces() {
    for (rotation, intensity) in [(0.0, 100.0), (-110.0, 50.0)] {
        let settings = json!({"environment": "studioContrast", "environmentRotation": rotation, "environmentIntensity": intensity});
        let mut mirrored = vec![];
        for (x, y) in [(17.6, 24.8), (17.6, -24.8), (-17.6, 24.8), (-17.6, -24.8)] {
            let (meshes, lighting) = scene_of(&mirror(x, y, &settings));
            let m = measure(&meshes, &lighting, RenderSettings { quality: 0, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap();
            let mut scene = scene(&meshes, &lighting, Layer::All, &m, &Textures::default()).unwrap();
            super::super::environment::reflect(&mut scene, lighting.environment).unwrap();
            assert_eq!(scene.materials[0].ambient_k, 0.0, "a metal takes no ambient light besides the reflections");
            // The plane's normal toward the viewer, and the direction it mirrors straight-on sight to.
            let n = scene.vertices[0].normal.map(f64::from);
            let n = if n[2] < 0.0 { n.map(|c| -c) } else { n };
            let d = [2.0 * n[2] * n[0], 2.0 * n[2] * n[1], 2.0 * n[2] * n[2] - 1.0];
            let target = craft_raster3d::try_render(&scene, &Limits::default()).unwrap();
            let got = f64::from(target.color[(m.rows / 2 * m.cols + m.cols / 2) as usize][0]);
            let want = radiance(lighting.environment, d);
            assert!((got - want).abs() <= 0.03 * want.max(0.1), "turned {rotation}, plane {x}, {y}: {got} against {want}");
            mirrored.push(got / (intensity / 100.0));
        }
        let (dim, bright) = mirrored.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!(bright > 5.0 && dim < 1.0, "turned {rotation}: {mirrored:?}");
    }
}

/// At Environment Intensity 0% the ambient light on the paint is the studio's, also on a plane seen
/// at a grazing angle, and Metallic takes its share away.
#[test]
fn the_ambient_light_on_the_paint_is_even_in_every_environment() {
    let center = |metallic: f64, environment: Value| {
        let mut n = mirror(0.0, 80.0, &environment);
        n.appearance.effects[0].params["material"] = json!({"roughness": 0.3, "metallic": metallic});
        let (meshes, lighting) = scene_of(&n);
        let m = measure(&meshes, &lighting, RenderSettings { quality: 0, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap();
        let mut scene = scene(&meshes, &lighting, Layer::All, &m, &Textures::default()).unwrap();
        super::super::environment::reflect(&mut scene, lighting.environment).unwrap();
        let target = craft_raster3d::try_render(&scene, &Limits::default()).unwrap();
        target.color[(m.rows / 2 * m.cols + m.cols / 2) as usize]
    };
    for source in ["studioSoft", "overcast", "night"] {
        let unlit = json!({"environment": source, "environmentIntensity": 0});
        assert_eq!(center(0.0, unlit.clone()), center(0.0, json!({})), "{source}");
        let half = center(0.5, unlit);
        assert!((half[0] - 0.5).abs() < 1e-6, "{source}, Metallic 0.5: {half:?}");
    }
}

/// With a metallic map, a point the map makes a dielectric keeps ambient light on its paint, and a
/// metal point takes none. A roughness map alone, whose texture has 1 for Metallic, and a white
/// metallic map rounded to just under 1 leave the ambient light as it is without a map.
#[test]
fn a_metallic_map_shares_out_the_ambient_light() {
    let (meshes, lighting) = scene_of(&mirror(0.0, 80.0, &json!({"environment": "overcast", "environmentIntensity": 0})));
    let m = measure(&meshes, &lighting, RenderSettings { quality: 0, ..MEDIUM }, 72.0, false, &Limits::default()).unwrap();
    // A solid of Metallic `metallic` with a map of one texel, which scales it by `map`.
    let center = |metallic: f32, map: f32| {
        let mut scene = scene(&meshes, &lighting, Layer::All, &m, &Textures::default()).unwrap();
        scene.textures.push(craft_raster3d::TexInfo { offset: 0, width: 1, height: 1, wrap_u: 0, wrap_v: 0 });
        scene.texels.push([1.0, 1.0, map, 1.0]);
        scene.materials[0].metallic = metallic;
        scene.materials[0].tex_mr = 0;
        super::super::environment::reflect(&mut scene, lighting.environment).unwrap();
        let target = craft_raster3d::try_render(&scene, &Limits::default()).unwrap();
        target.color[(m.rows / 2 * m.cols + m.cols / 2) as usize][0]
    };
    let dielectric = center(1.0, 0.0);
    assert!(dielectric > 0.1 && dielectric < 1.0, "a dielectric point: {dielectric}");
    assert_eq!(center(1.0, 1.0), 0.0, "a metal point");
    for white in [1.0, 1.0 - f32::EPSILON] {
        let half = center(0.5, white);
        assert!((half - 0.5).abs() < 1e-6, "a map of {white}: {half}");
    }
}

/// The studio, given or left out and however it is turned and scaled, draws the same image, and an
/// environment without Shading draws the studio's. Another environment, and a change of its intensity
/// or rotation, draws a new image.
#[test]
fn a_rendered_image_follows_the_environment() {
    let image = |environment: &Value| {
        let mut n = mirror(0.0, 0.0, environment);
        n.appearance.effects[0].params["render"] = json!({"mode": "rendered", "quality": "low"});
        let art = drawn(&n);
        assert_eq!(images(&art).len(), 1, "{environment}");
        art
    };
    let plain = image(&json!({}));
    for (rotation, intensity) in [(0, 100), (45, 100), (0, 150)] {
        let studio = json!({"environment": "studio", "environmentRotation": rotation, "environmentIntensity": intensity});
        assert_eq!(image(&studio), plain, "{studio}");
    }
    assert_eq!(image(&json!({"environment": "night", "shade": false})), image(&json!({"shade": false})), "without Shading");
    let night = image(&json!({"environment": "night"}));
    assert_ne!(night, plain, "the environment");
    assert_ne!(image(&json!({"environment": "night", "environmentIntensity": 200})), night, "the intensity");
    // The plane mirrors the light behind the viewer, where Warehouse has its bright window.
    let turned = image(&json!({"environment": "warehouse", "environmentRotation": 90}));
    assert_ne!(turned, image(&json!({"environment": "warehouse"})), "the rotation");
}

/// With the default light, Ambient 0, the default material and Softness 0, a face square to the
/// light has the color of the same shaded face within 3 levels.
#[test]
fn a_face_square_to_the_light_has_the_shaded_faces_color() {
    let n = solid_square(
        super::super::ROTATE,
        Color::rgb(0.2, 0.5, 0.8),
        json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "lightHeight": 90, "ambient": 0, "lightSoftness": 0}),
    );
    let mut face = None;
    super::super::solid_art_in(None, &n).unwrap().walk(&mut |c| {
        if c.path_data().is_some()
            && let Some(Paint::Solid { color, .. }) = c.appearance.items.iter().map(|i| i.paint()).find(|p| matches!(p, Paint::Solid { .. }))
        {
            face.get_or_insert(color.to_rgba8(1.0));
        }
    });
    let face = face.unwrap();
    let (meshes, lighting) = scene_of(&n);
    let image = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
    let center = pixel(&image, image.cols / 2, image.rows / 2);
    for c in 0..3 {
        assert!(center[c].abs_diff(face[c]) <= 3, "{center:?} against the shaded face's {face:?}");
    }
}

/// The specular term of the shaded faces (the separable Smith visibility of glTF 2.0) and of the
/// rendered image (Smith-Schlick with `k = (r + 1)² / 8`) differ by at most 0.002 of the light over
/// Roughness 0.05 to 1 and light angles of 0 to 80 degrees from the normal, at a view along it.
#[test]
fn the_two_specular_terms_differ_within_a_bound() {
    let mut worst = (0.0f64, 0.0, 0.0);
    for r in (1..=20).map(|i| f64::from(i) * 0.05) {
        for degrees in (0..=8).map(|i| f64::from(i) * 10.0) {
            let t = degrees.to_radians();
            let (n_l, n_v) = (t.cos(), 1.0);
            let h_len = (2.0 + 2.0 * n_l).sqrt();
            let n_h = (1.0 + n_l) / h_len;
            let a2 = (r * r).powi(2);
            let d = a2 / (std::f64::consts::PI * (n_h * n_h * (a2 - 1.0) + 1.0).powi(2));
            let k = (r + 1.0).powi(2) / 8.0;
            let schlick = (n_v / (n_v * (1.0 - k) + k)) * (n_l / (n_l * (1.0 - k) + k)) / (4.0 * n_v * n_l);
            let one = |x: f64| x + (a2 + (1.0 - a2) * x * x).sqrt();
            let separable = 1.0 / (one(n_l) * one(n_v));
            // F0 0.04, the dielectric default, at the half vector.
            let v_h = h_len / 2.0;
            let f = 0.04 + 0.96 * (1.0 - v_h).powi(5);
            let diff = (d * f * (schlick - separable) * n_l * std::f64::consts::PI).abs();
            if diff > worst.0 {
                worst = (diff, r, degrees);
            }
        }
    }
    println!("largest specular difference {:.4} at roughness {:.2}, {} degrees", worst.0, worst.1, worst.2);
    assert!(worst.0 <= 0.002, "{worst:?}");
}

/// An image past the pixel limit at one sample a pixel draws the shaded faces and reports why; the
/// largest mesh the effects make fits the rasterizer's triangle limit.
#[test]
fn an_image_past_the_limits_draws_the_shaded_faces() {
    assert!(super::super::MAX_MESH_TRIANGLES as u64 <= Limits::default().max_triangles);
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let mut n = Node::path(NodeId(1), square(0.0, 0.0, 3000.0), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
    n.appearance
        .effects
        .push(crate::new_effect(super::super::EXTRUDE, &json!({"render": {"mode": "rendered", "quality": "low", "resolution": 2400}})).unwrap());
    assert_eq!(crate::rendered_warning(&doc, &n).as_deref(), Some(TOO_LARGE));
    let art = drawn(&n);
    assert!(images(&art).is_empty() && faces_bounds(&art).is_some());
}

/// Rendering a 40 × 80 pt Extrude at 300 ppi, Medium (2 × 2 samples), fits a work limit of twice
/// the samples its triangles' bounding boxes cover plus one for each triangle, and a limit of half
/// those samples is refused.
#[test]
fn a_medium_render_stays_within_its_work_bound() {
    let mut b = BezPath::new();
    b.move_to((0.0, 0.0));
    b.line_to((40.0, 0.0));
    b.line_to((40.0, 80.0));
    b.line_to((0.0, 80.0));
    b.close_path();
    let mut n = Node::path(NodeId(1), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
    n.appearance.effects.push(crate::new_effect(super::super::EXTRUDE, &json!({"render": {"mode": "rendered", "resolution": 300}})).unwrap());
    let (meshes, lighting) = scene_of(&n);
    let settings = RenderSettings { quality: 1, resolution: Some(300.0), ..MEDIUM };
    let m = measure(&meshes, &lighting, settings, 72.0, false, &Limits::default()).unwrap();
    assert_eq!(m.samples, 2);
    let samples = u64::from(m.cols) * u64::from(m.rows) * 4;
    // Each triangle's bounding box in raster samples, clipped to the raster.
    let per_point = f64::from(m.cols * 2) / m.rect.width();
    let mut boxes = 0u64;
    let mut triangles = 0u64;
    for s in &meshes {
        for t in &s.mesh.triangles {
            let at: Vec<Point> = t.iter().map(|&i| m.projection.project(s.mesh.positions[i as usize])).collect();
            let span = |f: fn(&Point) -> f64, origin: f64, size: f64| {
                let lo = at.iter().map(f).fold(f64::INFINITY, f64::min);
                let hi = at.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
                (((hi - origin) * per_point).ceil().min(size) - ((lo - origin) * per_point).floor().max(0.0) + 1.0).max(0.0) as u64
            };
            boxes += span(|p| p.x, m.rect.x0, f64::from(m.cols * 2)) * span(|p| p.y, m.rect.y0, f64::from(m.rows * 2));
            triangles += 1;
        }
    }
    let mut limits = Limits::default();
    limits.max_work = 2 * boxes + triangles;
    assert!(render(&meshes, &lighting, settings, 72.0, false, &limits).is_ok(), "{samples} samples, {boxes} box samples, {triangles} triangles");
    limits.max_work = boxes / 2;
    assert_eq!(render(&meshes, &lighting, settings, 72.0, false, &limits), Err(TOO_LARGE.to_string()), "the work is counted");
    println!("work bound: {samples} image samples, {boxes} box samples, {triangles} triangles");
}

/// Edge values: art with no area makes no image, a mesh with zero-area triangles renders, lights
/// with values that are not numbers are refused, resolutions 1 and 2400 render, and a solid behind
/// the eye at Perspective 160 is refused.
#[test]
fn edge_values_render_or_are_refused() {
    let mut empty = Node::path(NodeId(1), PathData::from_bezpath(&BezPath::new()), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    empty.appearance.effects.push(crate::new_effect(super::super::EXTRUDE, &json!({"render": {"mode": "rendered"}})).unwrap());
    assert!(super::super::solid_art_drawn_in(None, &empty).is_none_or(|a| images(&a).is_empty()));
    let n = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({}));
    let (mut meshes, mut lighting) = scene_of(&n);
    let first = meshes[0].mesh.triangles[0];
    meshes[0].mesh.triangles.push([first[0], first[0], first[1]]);
    assert!(render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).is_ok(), "zero-area triangle");
    for resolution in [1.0, 2400.0] {
        let settings = RenderSettings { quality: 0, resolution: Some(resolution), ..MEDIUM };
        let image = render(&meshes, &lighting, settings, 72.0, false, &Limits::default()).unwrap();
        assert!(image.cols >= 1 && image.rows >= 1, "{resolution} ppi");
    }
    lighting.lights[0].intensity = f64::NAN;
    lighting.lights[0].rotation = f64::INFINITY;
    let bad = render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default());
    assert_eq!(bad, Err(TOO_LARGE.to_string()));
    let behind = solid_square(super::super::EXTRUDE, Color::rgb(0.2, 0.5, 0.8), json!({"perspectiveAngle": 160}));
    let (mut meshes, lighting) = scene_of(&behind);
    let eye = meshes[0].projection.and_then(|p| p.eye).unwrap();
    meshes[0].mesh.positions[0][2] = eye * 2.0;
    assert_eq!(render(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()), Err(TOO_LARGE.to_string()));
}

/// A rendered effect on a stroke with `background: white` keeps its white rectangle, and with
/// Shadows on its shadow plane, at the stroke's place above the fill, whether its image is one or
/// several.
#[test]
fn a_strokes_white_background_stays_above_the_fill() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    for id in [super::super::EXTRUDE, crate::REVOLVE] {
        for (opacity, shadow) in [(1.0, true), (0.5, false)] {
            let mut n = Node::path(
                NodeId(11),
                square(100.0, 100.0, 100.0),
                Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::solid(Color::BLACK), 4.0),
            );
            if let vectorcraft_doc::AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
                s.opacity = opacity;
            }
            let fx =
                crate::new_effect(id, &json!({"shadow": shadow, "render": {"mode": "rendered", "quality": "low", "background": "white"}})).unwrap();
            n.appearance.items[1].effects_mut().push(fx);
            assert_eq!(crate::rendered_warning(&doc, &n), None, "{id}: {opacity}");
            let art = drawn(&n);
            let children = art.children().unwrap();
            assert_eq!(children.len(), 2, "{id}: {opacity}: fill then stroke art");
            assert!(children[0].path_data().is_some());
            assert!(images(&children[0]).is_empty());
            assert!(children[0].appearance.items.iter().any(|i| i.paint().color() == Some(Color::rgb(0.2, 0.5, 0.8))));
            let stroke = children[1].children().unwrap();
            assert!(stroke[0].path_data().is_some());
            assert!(stroke[0].appearance.items.iter().any(|i| i.paint().color() == Some(Color::WHITE)));
            assert!(stroke[1..].iter().all(|c| matches!(c.kind, NodeKind::Image(_))));
            assert_eq!(stroke.len(), if shadow { 3 } else { 2 });
        }
    }
}

/// A solid's own image, and the shadow plane's, hold the other solids only while a light casts a
/// shadow: with Shadows off, Shading off or every light at Intensity 0 they add no vertices.
#[test]
fn invisible_meshes_need_a_casting_light() {
    let mut n = Node::path(NodeId(1), square(100.0, 100.0, 100.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0));
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
        f.opacity = 0.5;
    }
    n.appearance.effects.push(crate::new_effect(super::super::EXTRUDE, &json!({"shadow": true})).unwrap());
    let (meshes, lit) = scene_of(&n);
    assert_eq!(meshes.len(), 2);
    for mode in 0..4 {
        let mut lighting = lit.clone();
        match mode {
            0 => lighting.shadows = false,
            1 => lighting.shade = false,
            2 => lighting.lights.iter_mut().for_each(|l| l.intensity = 0.0),
            _ => {}
        }
        let measured = measure(&meshes, &lighting, MEDIUM, 72.0, false, &Limits::default()).unwrap();
        let solid = scene(&meshes, &lighting, Layer::Solid(0), &measured, &Textures::default()).unwrap();
        let plane = scene(&meshes, &lighting, Layer::Plane(0, meshes.len()), &measured, &Textures::default()).unwrap();
        let count = if mode == 3 { meshes.iter().map(|m| m.mesh.positions.len()).sum() } else { meshes[0].mesh.positions.len() };
        assert_eq!(solid.vertices.len(), count);
        if mode < 3 {
            assert!(plane.vertices.is_empty());
            assert!(plane.indices.is_empty());
        } else {
            assert!(lighting.lights.iter().any(|l| lighting.casts(l)));
            assert_eq!(plane.vertices.len(), count);
        }
    }
}

/// A 3D effect draws the base color of its library material in place of the paints that it takes: all those of the object
/// that has it, or that of the one fill that has it. The edges of wireframe mode keep the paints.
#[test]
fn a_base_color_is_drawn_in_place_of_the_paints_that_the_effect_takes() {
    let doc = vectorcraft_doc::Document::new(400.0, 400.0);
    let base = json!({"roughness": 0.6, "metallic": 0.2, "baseColor": [0.5, 0.2, 0.1, 1.0]});
    let plain = json!({"roughness": 0.6, "metallic": 0.2});
    for id in [crate::EXTRUDE, crate::REVOLVE] {
        for (mode, material, on_fill, want) in [
            ("rendered", &base, false, [true, true, true]),
            ("rendered", &base, true, [false, true, false]),
            ("rendered", &plain, false, [false; 3]),
            ("wireframe", &base, false, [false; 3]),
        ] {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
            let mut n = Node::path(NodeId(1), square(100.0, 100.0, 100.0), look);
            let fx = crate::new_effect(id, &json!({"render": {"mode": mode, "quality": "low"}, "material": material})).unwrap();
            let fill_at = n.appearance.items.iter().position(|item| matches!(item, AppearanceItem::Fill(_))).unwrap();
            if on_fill {
                n.appearance.items[fill_at].effects_mut().push(fx);
            } else {
                n.appearance.effects.push(fx);
            }
            let [fill, stroke] = [fill_at, 1 - fill_at].map(|at| n.appearance.items.get(at));
            let got = [None, fill, stroke].map(|item| draws_base_color(&doc, &n, item));
            assert_eq!(got, want, "{id}, {mode}, {material}, on the fill: {on_fill}: the object, its fill and its stroke");
        }
    }
}

/// A member at 0% opacity counts against the mesh budget of a 3D export but not of the rendered
/// image, which keeps the drawn member's projection.
#[test]
fn zero_opacity_solids_do_not_spend_the_rendered_mesh_budget() {
    use super::super::{Profile, members, meshes_for};
    for id in [super::super::EXTRUDE, super::super::INFLATE, super::super::ROTATE] {
        let member = |key, x, opacity| {
            let mut n = Node::path(NodeId(key), square(x, 100.0, 30.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.opacity = opacity;
            Arc::new(n)
        };
        let mut group = Node::group(NodeId(10), vec![member(1, 100.0, 1.0), member(2, 160.0, 0.0)]);
        let fx = crate::new_effect(id, &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap();
        let shapes: Vec<Profile> = members(&group, "3D").unwrap();
        let exported = meshes_for(None, &fx, &shapes, &mut 0, usize::MAX, false).unwrap();
        assert_eq!(exported.len(), 2);
        let limit = exported[0].mesh.triangles.len();
        assert!(meshes_for(None, &fx, &shapes, &mut 0, limit, false).is_err());
        let mut total = 0;
        let rendered = meshes_for(None, &fx, &shapes, &mut total, limit, true).unwrap();
        assert_eq!(rendered.len(), 1);
        assert_eq!(total, limit);
        assert_eq!(rendered[0].projection, exported[0].projection);
        let lighting = lighting(id, &crate::merged_params(id, &fx.params));
        assert!(!images(&art(None, group.id, &lighting, &rendered, MEDIUM, false, false).unwrap().unwrap()).is_empty());
        group.appearance.effects.push(fx);
        assert_eq!(crate::rendered_warning(&vectorcraft_doc::Document::new(400.0, 400.0), &group), None);
        assert!(!images(&drawn(&group)).is_empty());
    }
}
