use craft_geom::BezPath;
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_doc::color::BlendMode;

use super::*;

const RED: Color = Color::Rgb { r: 0.8, g: 0.2, b: 0.1 };

/// The 3D and Materials panel's effects, which take a material.
const TAKES: [&str; 4] = [EXTRUDE, crate::REVOLVE, INFLATE, ROTATE];

fn square_node() -> Node {
    let mut b = BezPath::new();
    b.move_to((100.0, 100.0));
    b.line_to((200.0, 100.0));
    b.line_to((200.0, 200.0));
    b.line_to((100.0, 200.0));
    b.close_path();
    Node::path(NodeId(1), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::solid(Color::BLACK), 4.0))
}

/// A square with effect `id` and `params`, drawn.
fn art(id: &str, params: Value) -> Node {
    let mut n = square_node();
    n.appearance.effects.push(crate::new_effect(id, &params).unwrap_or_else(|| panic!("{id}")));
    let art = if id == crate::REVOLVE { crate::revolve_art(&n) } else { solid_art(&n) };
    art.unwrap_or_else(|| panic!("{id} draws"))
}

/// How many fills of `n` and its children screen their paint.
fn screened(n: &Node) -> usize {
    let own = n.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Fill(f) if f.blend == BlendMode::Screen)).count();
    own + n.children().map_or(0, |c| c.iter().map(|c| screened(c)).sum())
}

fn check(id: &str, material: Value) -> Result<(), String> {
    validate_three_d_params(id, &crate::merged_params(id, &json!({ MATERIAL: material })))
}

fn three_lights() -> Value {
    json!([
        {"color": "#ff8080", "rotation": 125.0, "height": 30.0, "intensity": 60.0},
        {"color": "#80ff80", "rotation": -40.0, "height": 50.0, "intensity": 30.0},
        {"color": "#8080ff", "rotation": 10.0, "height": 15.0, "intensity": 20.0}
    ])
}

fn extrude_scene() -> Value {
    json!({"bevel": "rounded"})
}

fn inflate_scene() -> Value {
    json!({"lights": three_lights()})
}

/// The colors of `n`'s fills and their gradient stops, depth first, other than the square's own
/// paint and stroke colors, with runs of one color kept once.
fn fill_colors(n: &Node) -> Vec<[f32; 3]> {
    let mut colors: Vec<_> = n
        .appearance
        .items
        .iter()
        .flat_map(|item| match item {
            AppearanceItem::Fill(f) => match &f.paint {
                Paint::Solid { color, .. } => vec![color.to_rgb()],
                Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color.to_rgb()).collect(),
                _ => vec![],
            },
            AppearanceItem::Stroke(_) => vec![],
        })
        .filter(|c| *c != RED.to_rgb() && *c != Color::BLACK.to_rgb())
        .collect();
    if let Some(children) = n.children() {
        for child in children {
            colors.extend(fill_colors(child));
        }
    }
    colors.dedup();
    colors
}

/// [`fill_colors`] of [`extrude_scene`] and [`inflate_scene`] before the 3D effects took a material:
/// their count, and the first, second, middle and last. The extrusion's corrected depth order
/// puts a different existing face at the middle sample (#7023).
const MAIN_EXTRUDE_LEN: usize = 24;
const EXTRUDE_COLORS: [[f32; 3]; 4] = [
    [0.7347116, 0.1836779, 0.09183895],
    [0.6111859, 0.15279648, 0.07639824],
    [0.26191688, 0.06547922, 0.03273961],
    [0.4674851, 0.116871275, 0.058435638],
];
const MAIN_INFLATE_LEN: usize = 93524;
const MAIN_INFLATE_COLORS: [[f32; 3]; 4] = [[0.25, 0.0, 0.0], [0.40080008, 0.0, 0.0], [0.0, 0.5603895, 0.0], [0.0, 0.0, 0.5744827]];

fn sampled_colors(colors: &[[f32; 3]]) -> [[f32; 3]; 4] {
    [colors[0], colors[1], colors[colors.len() / 2], colors[colors.len() - 1]]
}

#[test]
fn a_material_takes_roughness_and_metallic_from_0_to_1() {
    for id in TAKES {
        for ok in [json!({}), json!({"roughness": 0.0}), json!({"metallic": 1}), json!({"roughness": 0.35, "metallic": 0.8})] {
            assert_eq!(check(id, ok.clone()), Ok(()), "{id} {ok}");
        }
        for bad in [
            json!({"roughness": 1.5}),
            json!({"roughness": -0.01}),
            json!({"metallic": 2}),
            json!({"metallic": "0.5"}),
            json!({"roughness": null}),
            json!({"shine": 0.5}),
            json!(0.5),
            json!([0.5, 0.5]),
            json!(null),
        ] {
            let Err(e) = check(id, bad.clone()) else { panic!("{id} takes {bad}") };
            assert!(e.contains("`material`"), "{id} {bad}: {e}");
        }
    }
}

#[test]
fn the_classic_effects_take_no_material() {
    for id in [CLASSIC_EXTRUDE, CLASSIC_ROTATE, crate::CLASSIC_REVOLVE] {
        let p = crate::merged_params(id, &json!({ MATERIAL: {"roughness": 0.5} }));
        assert!(validate_three_d_params(id, &p).is_err(), "{id}");
        assert!(material::of(id, &p).is_default(), "{id}");
    }
}

/// The default material, given or left out, draws exactly what the effects drew before materials.
#[test]
fn the_default_material_draws_as_before() {
    for id in TAKES {
        for lights in [None, Some(three_lights())] {
            let mut params = if id == EXTRUDE { extrude_scene() } else { json!({}) };
            if let Some(lights) = lights {
                params["lights"] = lights;
            }
            let plain = art(id, params.clone());
            for material in [json!({}), json!({"roughness": 1.0, "metallic": 0.0})] {
                params[MATERIAL] = material;
                assert_eq!(art(id, params.clone()), plain, "{id} {params}");
            }
            assert_eq!(screened(&plain), 0, "{id}");
        }
    }
    for (id, params, len, expected) in
        [(EXTRUDE, extrude_scene(), MAIN_EXTRUDE_LEN, EXTRUDE_COLORS), (INFLATE, inflate_scene(), MAIN_INFLATE_LEN, MAIN_INFLATE_COLORS)]
    {
        let colors = fill_colors(&art(id, params));
        assert_eq!(colors.len(), len, "{id} fill count");
        for (got, want) in sampled_colors(&colors).iter().zip(expected) {
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() <= 1e-6, "{id} channel {c}: {got:?} vs {want:?}");
            }
        }
    }
}

#[test]
fn a_colored_inflate_with_no_stroke_keeps_its_highlight() {
    let mut n = square_node();
    n.appearance = Appearance::basic(Paint::solid(RED), Paint::None, 0.0).into();
    let params = json!({"lights": [{"color": "#ff8080"}], "material": {"roughness": 0.3}});
    n.appearance.effects.push(crate::new_effect(INFLATE, &params).unwrap_or_else(|| panic!("inflate")));
    let art = solid_art(&n).unwrap_or_else(|| panic!("inflate draws"));
    assert!(screened(&art) > 0);
}

fn loaded_art(id: &str, params: Value) -> Node {
    let mut n = square_node();
    n.appearance.effects.push(Effect { id: id.into(), params, visible: true });
    let art = if id == crate::REVOLVE { crate::revolve_art(&n) } else { solid_art(&n) };
    art.unwrap_or_else(|| panic!("{id} draws"))
}

#[test]
fn a_loaded_invalid_material_draws_the_default() {
    for id in TAKES {
        let default = art(id, json!({}));
        for material in [
            json!({"roughness": 7}),
            json!("shiny"),
            json!({"metallic": -1}),
            json!({"roughness": 7, "metallic": 0.6}),
            json!({"roughness": 0.3, "metallic": -1}),
        ] {
            assert_eq!(loaded_art(id, json!({MATERIAL: material})), default, "{id} {material}");
        }
    }
}

#[test]
fn a_saved_effect_without_material_merges_to_the_default() {
    for id in TAKES {
        let effect = Effect { id: id.into(), params: json!({}), visible: true };
        assert_eq!(crate::merged_params(&effect.id, &effect.params)[MATERIAL], json!({"roughness": 1.0, "metallic": 0.0}), "{id}");
        assert_eq!(loaded_art(id, effect.params), art(id, json!({})), "{id}");
    }
}

fn bevel_highlights_meet(facets: &[Facet]) {
    let bevels: Vec<_> = facets.iter().filter(|f| f.side && !f.away).collect();
    let color = |f: &Facet, p: Point| {
        let h = f.highlight.unwrap_or_else(|| panic!("a material highlight"));
        h.ramp.map_or(h.flat.map(|c| c.clamp(0.0, 1.0)), |r| r.at(p))
    };
    let edges =
        |f: &Facet| f.contours.iter().flat_map(|c| c.iter().zip(c.iter().cycle().skip(1)).take(c.len()).map(|(a, b)| (*a, *b))).collect::<Vec<_>>();
    let mut shared = 0;
    let mut diagonals = 0;
    let mut bands = 0;
    for (i, a) in bevels.iter().enumerate() {
        for b in bevels.iter().skip(i + 1) {
            for (p, q) in edges(a) {
                if edges(b).iter().any(|(r, s)| (p.distance(*r) < 1e-7 && q.distance(*s) < 1e-7) || (p.distance(*s) < 1e-7 && q.distance(*r) < 1e-7))
                {
                    if let Some(cell) = &a.surface {
                        // Planar walls meet the bevel at a hard edge.
                        if a.rgb_gradient.is_none() || b.rgb_gradient.is_none() {
                            continue;
                        }
                        let uv = |p: Point| cell.page.iter().position(|v| v.distance(p) < 1e-7).map(|i| cell.uv[i]);
                        let (Some(u), Some(v)) = (uv(p), uv(q)) else { panic!("shared corners have side coordinates") };
                        // Edges along the extrusion can cross a hard profile corner or a wall cut.
                        if (u.x - v.x).abs() < 1e-7 {
                            continue;
                        }
                        if (u.y - v.y).abs() < 1e-7 {
                            bands += 1;
                        } else {
                            diagonals += 1;
                        }
                    }
                    shared += 1;
                    for p in [p, p.lerp(q, 0.5), q] {
                        let (a, b) = (color(a, p), color(b, p));
                        for c in 0..3 {
                            assert!((a[c] - b[c]).abs() <= 2.0 / 255.0, "shared corner {p:?} channel {c}: {a:?} vs {b:?}");
                        }
                    }
                }
            }
        }
    }
    assert!(shared >= 4, "neighboring bevel facets were compared: {shared}");
    if bevels.iter().any(|f| f.surface.is_some() && f.contours.first().is_some_and(|c| c.len() == 3)) {
        assert!(diagonals > 0 && bands > 0, "triangle diagonals and neighboring bands were compared: {diagonals}, {bands}");
    }
}

fn front_lit_bevel(shape: &str, roughness: f64) -> Value {
    json!({
        "bevel": shape, "bevelWidth": 8.0, "bevelHeight": 8.0,
        "rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0,
        "lightHeight": 90.0, "ambient": 0.0, "material": {"roughness": roughness}
    })
}

#[test]
fn issue_1407_bevel_bands_meet() {
    // #1407: the highlight agrees at the shared corners of neighboring rounded bevel bands.
    let n = square_node();
    let path = n.path_data().unwrap_or_else(|| panic!("square path"));
    let params = crate::merged_params(EXTRUDE, &front_lit_bevel("rounded", 0.4));
    let facets =
        facets(EXTRUDE, path, FillRule::NonZero, path.bounds().unwrap_or(Rect::ZERO), &params).unwrap_or_else(|e| panic!("rounded bevel: {e}"));
    bevel_highlights_meet(&facets);
}

#[test]
fn issue_1407_twisted_perspective_bevel_bands_meet() {
    let n = square_node();
    let path = n.path_data().unwrap_or_else(|| panic!("square path"));
    let mut params = front_lit_bevel("rounded", 0.4);
    params["perspectiveAngle"] = json!(60.0);
    params["twist"] = json!(30.0);
    params["rotationX"] = json!(20.0);
    params["rotationY"] = json!(-30.0);
    let params = crate::merged_params(EXTRUDE, &params);
    let facets = side_facets(path, FillRule::NonZero, path.bounds().unwrap_or(Rect::ZERO), &params, 0.0)
        .unwrap_or_else(|e| panic!("twisted perspective bevel: {e}"));
    bevel_highlights_meet(&facets);
}

/// Wireframe mode draws the same edges for every material: the bevel bands a material splits into
/// triangles for its highlight add no edges.
#[test]
fn a_material_leaves_the_wireframe_as_it_is() {
    for id in TAKES {
        let mut params = if id == EXTRUDE { extrude_scene() } else { json!({}) };
        params["render"] = json!({"mode": "wireframe"});
        let plain = art(id, params.clone());
        params[MATERIAL] = json!({"roughness": 0.4, "metallic": 0.5});
        assert_eq!(art(id, params), plain, "{id}");
    }
}

fn finite_art_colors(n: &Node, counts: &mut [usize; 2]) {
    let check = |color: Color| {
        assert!(color.to_rgb().iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)), "finite unit color: {color:?}");
    };
    for item in &n.appearance.items {
        let (paint, screen) = match item {
            AppearanceItem::Fill(f) => (&f.paint, f.blend == BlendMode::Screen),
            AppearanceItem::Stroke(s) => (&s.paint, s.blend == BlendMode::Screen),
        };
        if let Paint::Gradient(g) = paint {
            for stop in &g.gradient.stops {
                check(stop.color);
                counts[0] += 1;
            }
        }
        if screen {
            counts[1] += 1;
            match paint {
                Paint::Solid { color, .. } => check(*color),
                Paint::Gradient(_) => {}
                _ => panic!("a Screen layer has colors"),
            }
        }
    }
    if let Some(mask) = &n.extras().mask {
        finite_art_colors(&mask.art, counts);
    }
    if let Some(children) = n.children() {
        for child in children {
            finite_art_colors(child, counts);
        }
    }
}

#[test]
fn issue_2126_bevel_facets_are_finite_and_continuous() {
    use craft_geom::{Shape, kurbo::RoundedRect};
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};

    // #2126: a curved outline with a Classic bevel shape keeps finite colors and joined highlights.
    let path = PathData::from_bezpath(&RoundedRect::new(100.0, 100.0, 240.0, 200.0, 20.0).to_path(0.1));
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, RED), GradientStop::new(1.0, Color::WHITE)],
    ))));
    let mut n = Node::path(NodeId(1), path.clone(), Appearance::basic(paint, Paint::None, 0.0));
    let params = front_lit_bevel("classic", 0.5);
    n.appearance.effects.push(crate::new_effect(EXTRUDE, &params).unwrap_or_else(|| panic!("extrude")));
    let art = solid_art(&n).unwrap_or_else(|| panic!("gradient extrusion draws"));
    let mut counts = [0; 2];
    finite_art_colors(&art, &mut counts);
    assert!(counts[0] > 0 && counts[1] > 0, "gradient stops and Screen layers: {counts:?}");
    let params = crate::merged_params(EXTRUDE, &params);
    let facets =
        facets(EXTRUDE, &path, FillRule::NonZero, path.bounds().unwrap_or(Rect::ZERO), &params).unwrap_or_else(|e| panic!("classic bevel: {e}"));
    bevel_highlights_meet(&facets);
}

/// Any other material screens its highlight over each lit face, and the paint keeps its hue on a
/// dielectric.
#[test]
fn a_shiny_material_screens_a_highlight_over_its_faces() {
    for id in TAKES {
        let shiny = art(id, json!({ MATERIAL: {"roughness": 0.3, "metallic": 0.0} }));
        assert!(screened(&shiny) > 0, "{id}");
        assert_ne!(shiny, art(id, json!({})), "{id}");
        let unshaded = art(id, json!({ "shade": false, MATERIAL: {"roughness": 0.3, "metallic": 0.0} }));
        assert_eq!(screened(&unshaded), 0, "{id} unshaded");
    }
}

fn studio() -> Value {
    json!({"environment": "studio", "environmentRotation": 0, "environmentIntensity": 100})
}

fn check_params(id: &str, params: &Value) -> Result<(), String> {
    validate_three_d_params(id, &crate::merged_params(id, params))
}

#[test]
fn an_environment_takes_known_names_and_values_in_range() {
    for id in TAKES {
        for name in ["studio", "studioSoft", "studioContrast", "overcast", "sunset", "warehouse", "night"] {
            assert_eq!(check_params(id, &json!({ "environment": name })), Ok(()), "{id} {name}");
        }
        for ok in
            [json!({"environmentRotation": -180, "environmentIntensity": 0}), json!({"environmentRotation": 180, "environmentIntensity": 200.0})]
        {
            assert_eq!(check_params(id, &ok), Ok(()), "{id} {ok}");
        }
        for (bad, why) in [
            (json!({"environment": "beach"}), "environment must be one of studio, studioSoft,"),
            (json!({"environment": ""}), "environment must be one of"),
            (json!({"environment": 1}), "environment must be one of"),
            (json!({"environment": null}), "environment must be one of"),
            (json!({"environmentRotation": 180.5}), "environmentRotation must be a number from -180 to 180"),
            (json!({"environmentRotation": "90"}), "environmentRotation must be a number from -180 to 180"),
            (json!({"environmentIntensity": -1}), "environmentIntensity must be a number from 0 to 200"),
            (json!({"environmentIntensity": 201}), "environmentIntensity must be a number from 0 to 200"),
            (json!({"environmentIntensity": null}), "environmentIntensity must be a number from 0 to 200"),
        ] {
            let Err(e) = check_params(id, &bad) else { panic!("{id} takes {bad}") };
            assert!(e.contains(why), "{id} {bad}: {e}");
        }
    }
    for id in [CLASSIC_EXTRUDE, CLASSIC_ROTATE, crate::CLASSIC_REVOLVE] {
        assert!(check_params(id, &json!({"environment": "night"})).is_err(), "{id}");
    }
}

/// The default environment, given or left out, draws the same art, and so does a loaded value that
/// is out of range or of the wrong kind.
#[test]
fn the_default_environment_draws_as_before() {
    for id in TAKES {
        for material in [json!({}), json!({"roughness": 0.2, "metallic": 1.0})] {
            let mut given = studio();
            given[MATERIAL] = material.clone();
            let plain = art(id, json!({ MATERIAL: material.clone() }));
            assert_eq!(art(id, given), plain, "{id} {material}");
            for bad in [json!({"environment": "beach"}), json!({"environmentRotation": 900}), json!({"environmentIntensity": "50"})] {
                let mut loaded = bad.clone();
                loaded[MATERIAL] = material.clone();
                assert_eq!(loaded_art(id, loaded), plain, "{id} {material} {bad}");
            }
        }
    }
}

/// Each environment setting changes a reflecting surface, a chosen environment lights the default
/// material too, and neither Shading off nor Ambient Light 0% shows one.
#[test]
fn a_chosen_environment_is_reflected_in_proportion_to_ambient_light() {
    let metal = json!({"roughness": 0.2, "metallic": 1.0});
    // Seen from straight in front, so a face toward the viewer reflects the light behind the viewer.
    let front = |id: &str, settings: [&Value; 2]| {
        let mut params = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0});
        for (key, value) in settings.into_iter().filter_map(Value::as_object).flatten() {
            params[key] = value.clone();
        }
        art(id, params)
    };
    let none = json!({});
    for id in TAKES {
        for changed in [json!({"environment": "sunset"}), json!({"environmentRotation": -90}), json!({"environmentIntensity": 20})] {
            let polished = json!({ MATERIAL: metal });
            assert_ne!(front(id, [&changed, &polished]), front(id, [&none, &polished]), "{id} {changed}");
            assert!(screened(&front(id, [&changed, &none])) > 0, "{id} {changed} on the default material");
            let unshaded = json!({"shade": false});
            assert_eq!(front(id, [&changed, &unshaded]), front(id, [&none, &unshaded]), "{id} {changed} unshaded");
            for unlit in [json!({ MATERIAL: metal, "ambient": 0 }), json!({"ambient": 0})] {
                assert_eq!(front(id, [&changed, &unlit]), front(id, [&none, &unlit]), "{id} {changed} {unlit}");
            }
        }
    }
}

/// Wireframe mode draws the same edges in every environment.
#[test]
fn an_environment_leaves_the_wireframe_as_it_is() {
    for id in TAKES {
        let mut params = if id == EXTRUDE { extrude_scene() } else { json!({}) };
        params["render"] = json!({"mode": "wireframe"});
        let plain = art(id, params.clone());
        params["environment"] = json!("night");
        assert_eq!(art(id, params), plain, "{id}");
    }
}

/// A surface painted with a pattern draws no material highlight, so no highlight covers the gaps
/// between the pattern's tiles.
#[test]
fn a_pattern_takes_no_material_highlight() {
    for id in TAKES {
        let mut n = square_node();
        let paint = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
        n.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        n.appearance.effects.push(crate::new_effect(id, &json!({ MATERIAL: {"roughness": 0.3, "metallic": 0.0} })).unwrap_or_else(|| panic!("{id}")));
        let art = if id == crate::REVOLVE { crate::revolve_art(&n) } else { solid_art(&n) };
        let art = art.unwrap_or_else(|| panic!("{id} draws"));
        assert_eq!(screened(&art), 0, "{id}");
    }
}

/// The meshes a 3D export writes carry the material: the effects that take one keep it, and every
/// other is the default.
#[test]
fn meshes_carry_the_material() {
    for id in TAKES {
        let mut n = square_node();
        let Some(fx) = crate::new_effect(id, &json!({ MATERIAL: {"roughness": 0.25, "metallic": 0.75} })) else { panic!("{id}") };
        n.appearance.effects.push(fx);
        let meshes = three_d_meshes(&n).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(!meshes.is_empty(), "{id}");
        assert!(meshes.iter().all(|m| (m.material.roughness(), m.material.metallic()) == (0.25, 0.75)), "{id}");
    }
    let mut n = square_node();
    let Some(fx) = crate::new_effect(EXTRUDE, &json!({})) else { panic!("extrude") };
    n.appearance.effects.push(fx);
    let meshes = three_d_meshes(&n).unwrap_or_else(|e| panic!("extrude: {e}"));
    assert!(!meshes.is_empty(), "extrude");
    assert!(meshes.iter().all(|m| m.material.is_default()));
}
