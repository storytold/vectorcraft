//! The shaded faces that a 3D effect in rendered mode draws in place of its image, with a library material.

use craft_geom::shapes;
use craft_raster3d::linear_to_srgb;
use serde_json::json;
use vectorcraft_doc::color::{Gradient, GradientPaint};
use vectorcraft_doc::{ImageBlob, Shared, Symbol};

use super::testing::faces_of;
use super::*;

const RED: Color = Color::Rgb { r: 0.8, g: 0.2, b: 0.1 };
const BLUE: Color = Color::Rgb { r: 0.1, g: 0.2, b: 0.8 };

/// The base color of the materials, in linear light.
const BASE: [f32; 3] = [0.1, 0.6, 0.3];

/// The 3D and Materials panel's effects, which take a material.
const TAKES: [&str; 4] = [EXTRUDE, crate::REVOLVE, INFLATE, ROTATE];

/// The color that shows `rgb`, which is in linear light.
fn shown(rgb: [f32; 3]) -> Color {
    Color::from_display_rgb(rgb.map(linear_to_srgb))
}

/// A document with the symbol "Mark", a yellow square, and the image "Red", one opaque red pixel.
fn document() -> Document {
    let mut doc = Document::new(400.0, 400.0);
    let yellow = Appearance::basic(Paint::solid(Color::rgb(0.9, 0.9, 0.2)), Paint::None, 0.0);
    let mark = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), yellow);
    doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    doc.images.insert("Red".into(), ImageBlob::png(png.into_inner()));
    doc
}

/// A red square with a blue stroke, or with `grouped` a group of it and a blue square with a red stroke, in rendered
/// mode with effect `id` and `params`. Every fill and stroke has the opacity `opacity` and, when it is given, `color`.
fn object(id: &str, grouped: bool, color: Option<Color>, opacity: f32, params: &Value) -> Node {
    let square = |at: u64, fill: Color, stroke: Color| {
        let x = 150.0 * at as f64;
        let paint = |own: Color| Paint::solid(color.unwrap_or(own));
        let mut appearance = Appearance::basic(paint(fill), paint(stroke), 4.0);
        for item in &mut appearance.items {
            match item {
                AppearanceItem::Fill(fill) => fill.opacity = opacity,
                AppearanceItem::Stroke(stroke) => stroke.opacity = opacity,
            }
        }
        Node::path(NodeId(at), shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), appearance)
    };
    let mut n = square(1, RED, BLUE);
    if grouped {
        n = Node::group(NodeId(3), vec![Arc::new(n), Arc::new(square(2, BLUE, RED))]);
    }
    let mut effect = crate::new_effect(id, params).unwrap();
    effect.params["render"] = json!({"mode": "rendered", "quality": "low"});
    n.appearance.effects.push(effect);
    n
}

type Art = fn(&Document, &Node) -> Node;

/// The art that is drawn and exported.
fn drawn(doc: &Document, n: &Node) -> Node {
    crate::revolve_art_drawn_in(Some(doc), n).or_else(|| solid_art_drawn_in(Some(doc), n)).unwrap()
}

/// The shadows in the art of one object, which are paths filled black, and the surfaces in front of them.
fn shadows_and_surfaces(art: &Node) -> [Vec<Arc<Node>>; 2] {
    let (shadows, surfaces) = art.children().unwrap().iter().cloned().partition(|n| {
        matches!(n.kind, NodeKind::Path { .. })
            && matches!(n.appearance.items.as_slice(), [AppearanceItem::Fill(fill)] if fill.paint.color() == Some(Color::BLACK))
    });
    [shadows, surfaces]
}

/// A mapped graphic keeps an object from being drawn as an image. The faces drawn in its place are those of an
/// object painted in the base color of the library material: with every effect, for an object and for each member of
/// a group, and in the same way for the mapped graphic, which shares the material's transparency and is not
/// shaded on an unlit one. The faces that stand for an image in hit testing have the same colors.
#[test]
fn shaded_faces_have_the_base_color_of_a_library_material() {
    let doc = document();
    let [r, g, b] = BASE;
    let plain = json!({"roughness": 0.6, "metallic": 0.2});
    let [mapped, bare] = [json!([{"symbol": "Mark"}]), json!([])];
    for (library, alpha, shade) in [
        (json!({"roughness": 0.6, "metallic": 0.2, "baseColor": [r, g, b, 1.0]}), 1.0, true),
        (json!({"roughness": 0.6, "metallic": 0.2, "baseColor": [r, g, b, 0.5], "unlit": true}), 0.5, false),
    ] {
        for (id, grouped) in TAKES.into_iter().flat_map(|id| [(id, false), (id, true)]) {
            let what = format!("{id}, grouped {grouped}, {library}");
            let on_graphic = object(id, grouped, None, 0.8, &json!({"material": library, "graphics": mapped}));
            assert_eq!(crate::rendered_warning(&doc, &on_graphic).as_deref(), Some(rendered::OPAQUE_ONLY), "{what}");
            for (art, graphics) in [(drawn as Art, &mapped), (faces_of as Art, &bare)] {
                let params = |material: &Value, shade: bool| json!({"material": material, "graphics": graphics, "shade": shade});
                let own = art(&doc, &object(id, grouped, None, 0.8, &params(&plain, true)));
                let painted = art(&doc, &object(id, grouped, Some(shown(BASE)), 0.8 * alpha, &params(&plain, shade)));
                let faces = art(&doc, &object(id, grouped, None, 0.8, &params(&library, true)));
                assert!(faces == painted, "{what}, {graphics}: the faces of an object in the base color");
                assert!(faces != own, "{what}, {graphics}: not the faces without the base color");
            }
        }
    }
}

/// The faces are those of an object painted in the color, at the opacity and with the Shading that the rest of a
/// library material gives: its base color and emission with the average of their textures, the part of a mask that
/// shows, and an unlit surface. A texture that can't be read counts as none. The object casts the shadow
/// that it casts without the material.
#[test]
fn shaded_faces_follow_the_rest_of_a_library_material() {
    let doc = document();
    let [r, g, b] = BASE;
    let base = Some(shown(BASE));
    let texture = |key: &str| json!({"key": key, "linear": true});
    for (library, color, opacity, shade) in [
        (json!({"baseColor": [r, g, b, 1.0], "unlit": true}), base, 1.0, false),
        (json!({"unlit": true}), None, 1.0, false),
        (json!({"baseColor": [0.0, g, 0.0, 1.0], "emissive": [r, 0.0, b]}), base, 1.0, true),
        (json!({"emissive": [1.0, 1.0, 1.0]}), Some(shown([1.0; 3])), 1.0, true),
        (json!({"baseColor": [r, g, b, 1.0], "maps": {"baseColor": texture("Red")}}), Some(shown([r, 0.0, 0.0])), 1.0, true),
        (
            json!({"baseColor": [0.0, g, 0.0, 1.0], "emissive": [r, 1.0, 1.0], "maps": {"emissive": texture("Red")}}),
            Some(shown([r, g, 0.0])),
            1.0,
            true,
        ),
        (json!({"baseColor": [r, g, b, 1.0], "maps": {"baseColor": texture("Missing")}}), base, 1.0, true),
        (json!({"baseColor": [r, g, b, 0.5]}), base, 0.5, true),
        (json!({"baseColor": [r, g, b, 0.25], "alpha": "blend"}), base, 0.25, true),
        (json!({"baseColor": [r, g, b, 0.25], "alpha": "opaque"}), base, 1.0, true),
        (json!({"baseColor": [r, g, b, 0.5], "alpha": "mask", "alphaCutoff": 0.5}), base, 1.0, true),
        (json!({"baseColor": [r, g, b, 0.25], "alpha": "mask", "alphaCutoff": 0.5}), base, 0.0, true),
    ] {
        for id in TAKES {
            let params = |material: &Value, shade: bool| json!({"material": material, "shade": shade, "shadow": true, "shadowDistance": 50});
            let of = |color: Option<Color>, opacity: f32, params: Value| {
                shadows_and_surfaces(&faces_of(&doc, &object(id, false, color, opacity, &params)))
            };
            let [shadows, own] = of(None, 0.8, params(&json!({}), true));
            let [_, painted] = of(color, 0.8 * opacity, params(&json!({}), shade));
            let [cast, faces] = of(None, 0.8, params(&library, true));
            assert!(faces == painted, "{id} {library}: the faces of an object painted that way");
            assert!(faces != own, "{id} {library}: not the faces without the material");
            assert_eq!((cast.len(), cast == shadows), (1, true), "{id} {library}: the shadow");
        }
    }
}

/// The parameters of an effect whose material has the base color texture `key` and no other property.
fn textured(key: &str, graphics: &Value) -> Value {
    mapped_texture("baseColor", key, graphics)
}

/// The parameters of an effect with one texture in `role`.
fn mapped_texture(role: &str, key: &str, graphics: &Value) -> Value {
    json!({"material": {"maps": {(role): {"key": key, "linear": true}}}, "graphics": graphics})
}

/// [`document`] with the image "Cut" too: the file of "Red" without its last bytes, which still gives its size.
fn document_with_a_cut_image() -> Document {
    let mut doc = document();
    let red = doc.images["Red"].bytes.clone();
    doc.images.insert("Cut".into(), ImageBlob::png(red[..red.len() - 20].to_vec()));
    doc
}

/// The faces leave out a texture that can't be read, and the warning tells of it in place of the reason for the
/// faces: with every effect, for an object and for a group.
#[test]
fn a_texture_that_cannot_be_read_is_told_in_place_of_the_reason_for_the_faces() {
    let doc = document_with_a_cut_image();
    let [mapped, bare] = [json!([{"symbol": "Mark"}]), json!([])];
    for (id, grouped) in TAKES.into_iter().flat_map(|id| [(id, false), (id, true)]) {
        let what = format!("{id}, grouped {grouped}");
        let warning = |key: &str, graphics: &Value| crate::rendered_warning(&doc, &object(id, grouped, None, 1.0, &textured(key, graphics)));
        assert_eq!(warning("Red", &bare), None, "{what}: an image");
        assert_eq!(warning("Red", &mapped).as_deref(), Some(rendered::OPAQUE_ONLY), "{what}: faces with the texture");
        let told = warning("Missing", &bare).unwrap();
        assert_eq!(told, material_textures::INVALID, "{what}");
        assert_eq!(warning("Missing", &mapped).as_ref(), Some(&told), "{what}: faces without the image");
        for role in ["baseColor", "roughness", "normal"] {
            for graphics in [&bare, &mapped] {
                let good = object(id, grouped, None, 1.0, &mapped_texture(role, "Red", graphics));
                let cut = object(id, grouped, None, 1.0, &mapped_texture(role, "Cut", graphics));
                let want = (graphics == &mapped).then_some(rendered::OPAQUE_ONLY);
                assert_eq!(crate::rendered_warning(&doc, &good).as_deref(), want, "{what}, {role}, {graphics}: readable");
                assert_eq!(crate::rendered_warning(&doc, &cut).as_ref(), Some(&told), "{what}, {role}, {graphics}: cut");
            }
        }
    }
}

/// A 3D effect draws no faces for a group that holds an image, or for a path without a paint, so a texture that can't be
/// read gives no warning there. Revolve has a message of its own for such a group.
#[test]
fn a_texture_that_cannot_be_read_gives_no_warning_where_the_effect_draws_no_faces() {
    let doc = document_with_a_cut_image();
    let image = || {
        let image = vectorcraft_doc::ImageObject {
            key: "Red".into(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::scale(100.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        Node::new(NodeId(5), NodeKind::Image(Box::new(image)))
    };
    for (id, key) in TAKES.into_iter().flat_map(|id| [(id, "Missing"), (id, "Cut")]) {
        let square = || object(id, false, None, 1.0, &textured(key, &json!([])));
        let effects = square().appearance.effects.clone();
        let plain = || {
            let mut n = square();
            n.appearance.effects.clear();
            n
        };
        let group = |members: Vec<Node>| {
            let mut n = Node::group(NodeId(3), members.into_iter().map(Arc::new).collect());
            n.appearance.effects = effects.clone();
            n
        };
        let mut unpainted = square();
        unpainted.appearance.items.iter_mut().for_each(|item| *item.paint_mut() = Paint::None);
        for (what, n, told) in [
            ("a square", square(), true),
            ("a group of a square", group(vec![plain()]), true),
            ("a group of an image", group(vec![image()]), false),
            ("a group of a square and an image", group(vec![plain(), image()]), false),
            ("a square without a paint", unpainted, false),
        ] {
            let warnings = rendered::rendered_warnings(&doc, &n);
            assert_eq!(warnings.contains(&material_textures::INVALID.to_owned()), told, "{id}, {key}, {what}: {warnings:?}");
        }
    }
}

/// An unread texture comes first, with a separate reason for the Offset Path that reshapes the faces.
#[test]
fn a_texture_that_cannot_be_read_is_told_for_the_faces_that_a_group_reshapes() {
    let told = |key: &str| {
        let mut doc = document_with_a_cut_image();
        let mut solid = object(EXTRUDE, false, None, 1.0, &textured(key, &json!([])));
        solid.id = NodeId(20);
        let mut group = Node::group(NodeId(10), vec![Arc::new(solid)]);
        group.appearance.effects.push(crate::new_effect("path.offsetPath", &json!({"offset": 2})).unwrap());
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, group).unwrap();
        let solid = doc.node(NodeId(20)).unwrap();
        let warning = crate::rendered_warning(&doc, solid).unwrap();
        let mut want = vec![warning.clone()];
        if key != "Red" {
            want.push(rendered::PATHS_ONLY.into());
        }
        assert_eq!(rendered::rendered_warnings(&doc, solid), want, "{key}: each once");
        warning
    };
    assert_eq!(told("Red"), rendered::PATHS_ONLY);
    let missing = told("Missing");
    assert_eq!(missing, material_textures::INVALID);
    assert_eq!(told("Cut"), missing);
}

/// The image check reads no pixels, including after a warning remembers a failed decode.
#[test]
fn image_checks_skip_decoding_and_warnings_reuse_decode_results() {
    let doc = document_with_a_cut_image();
    let reads = || material_textures::TEXTURES_READ.with(std::cell::Cell::get);
    for (key, good) in [("Red", true), ("Cut", false)] {
        assert!(vectorcraft_doc::header_size(&doc.images[key].bytes).is_some(), "{key}");
        let solid = object(EXTRUDE, false, None, 1.0, &mapped_texture("normal", key, &json!([])));
        let before = reads();
        assert!(rendered::makes_image(Some(&doc), &solid), "{key}: an unknown image with a readable header");
        assert_eq!(reads(), before, "{key}: the check reads no pixels");
        let warning = crate::rendered_warning(&doc, &solid);
        assert_eq!(warning.is_none(), good, "{key}");
        assert_eq!(reads(), before + 1, "{key}: the warning checks the pixels");
        assert_eq!(crate::rendered_warning(&doc, &solid), warning, "{key}: the same warning");
        assert_eq!(rendered::makes_image(Some(&doc), &solid), good, "{key}: the check uses the remembered result");
        assert_eq!(reads(), before + 1, "{key}: neither check decodes the image again");
    }
}

/// In [`rendered::leaving_textures_unread`], a warning decodes no texture, and the images of those that nothing has
/// decoded are returned for [`rendered::texture_readable`].
#[test]
fn warnings_leave_unknown_textures_for_a_later_check() {
    let doc = document_with_a_cut_image();
    let reads = || material_textures::TEXTURES_READ.with(std::cell::Cell::get);
    for (key, good) in [("Red", true), ("Cut", false)] {
        let solid = object(EXTRUDE, false, None, 1.0, &mapped_texture("normal", key, &json!([])));
        let warned = || crate::rendered_warning(&doc, &solid).is_some();
        let before = reads();
        let (told, left) = rendered::leaving_textures_unread(|| [warned(), warned()]);
        assert_eq!((told, left.len(), reads()), ([false; 2], 1, before), "{key}: one texture, which is not decoded");
        assert_eq!(rendered::texture_known_readable(&left[0]), None, "{key}");
        assert_eq!(rendered::texture_readable(&left[0]), good, "{key}");
        assert_eq!(rendered::texture_known_readable(&left[0]), Some(good), "{key}");
        let (told, left) = rendered::leaving_textures_unread(warned);
        assert_eq!((told, left.len()), (!good, 0), "{key}: the result is known");
        assert_eq!((warned(), reads()), (!good, before + 1), "{key}: outside, with the same result");
    }
}

/// An image is drawn with the Normal map of a material in place of its Height map. A Height map that can't be read then
/// keeps nothing from being drawn and gives no warning.
#[test]
fn a_height_map_that_cannot_be_read_counts_only_without_a_normal_map() {
    let doc = document_with_a_cut_image();
    let mark = json!([{"symbol": "Mark"}]);
    for (height, readable) in [("Red", true), ("Cut", false), ("Missing", false)] {
        for (normal, drawn_with_height) in [(None, true), (Some("Red"), false)] {
            let params = |graphics: &Value| {
                let mut params = mapped_texture("height", height, graphics);
                if let Some(key) = normal {
                    params["material"]["maps"]["normal"] = json!({"key": key, "linear": true});
                }
                params
            };
            let what = format!("height {height}, normal {normal:?}");
            let told = (drawn_with_height && !readable).then_some(material_textures::INVALID);
            let [plain, mapped] = [&json!([]), &mark].map(|graphics| object(EXTRUDE, false, None, 1.0, &params(graphics)));
            assert_eq!(crate::rendered_warning(&doc, &plain).as_deref(), told, "{what}");
            assert_eq!(rendered::makes_image(Some(&doc), &plain), told.is_none(), "{what}");
            assert_eq!(drawn(&doc, &plain) == faces_of(&doc, &plain), told.is_some(), "{what}: drawn with its faces");
            assert_eq!(crate::rendered_warning(&doc, &mapped).as_deref(), told.or(Some(rendered::OPAQUE_ONLY)), "{what}, with a graphic");
        }
    }
}

/// A gradient that Don't Fill Open Paths leaves out of the drawing is no reason for shaded faces: the object is drawn
/// as the image of its stroke.
#[test]
fn a_fill_that_is_not_drawn_gives_no_warning() {
    let mut doc = document();
    let mut corner = BezPath::new();
    corner.move_to((0.0, 0.0));
    corner.line_to((100.0, 0.0));
    corner.line_to((100.0, 100.0));
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    for id in TAKES {
        let look = Appearance::basic(gradient.clone(), Paint::solid(BLUE), 4.0);
        let mut open = Node::path(NodeId(1), PathData::from_bezpath(&corner), look);
        open.appearance.effects = object(id, false, None, 1.0, &json!({})).appearance.effects.clone();
        for (hidden, want) in [(false, Some(rendered::OPAQUE_ONLY)), (true, None)] {
            doc.setup.dont_fill_open_paths = hidden;
            assert_eq!(crate::rendered_warning(&doc, &open).as_deref(), want, "{id}, the fill is hidden: {hidden}");
        }
    }
}

/// A gradient keeps an object from being drawn as an image too. The faces show the base color of a library material
/// in place of the gradient, and keep the gradient as it is under a material without one, also when it emits light.
#[test]
fn a_gradient_stays_only_under_a_material_without_a_base_color() {
    let doc = document();
    let [r, g, b] = BASE;
    let [base, emission] = [json!({"baseColor": [r, g, b, 1.0]}), json!({"emissive": [r, g, b]})];
    for id in TAKES {
        let gradient = |material: &Value| {
            let mut n = object(id, false, None, 1.0, &json!({"material": material}));
            n.appearance.items.iter_mut().for_each(|item| *item.paint_mut() = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
            n
        };
        let own = drawn(&doc, &gradient(&json!({})));
        assert!(drawn(&doc, &gradient(&emission)) == own, "{id}: the gradient with emission");
        let colored = gradient(&base);
        assert_eq!(crate::rendered_warning(&doc, &colored).as_deref(), Some(rendered::OPAQUE_ONLY), "{id}");
        let (faces, solid) = (drawn(&doc, &colored), faces_of(&doc, &object(id, false, None, 1.0, &json!({"material": base}))));
        assert!(faces == solid && faces != own, "{id}: the base color");
    }
}

/// Where a 3D effect is: whether the object is a group, and the index of the fill that has the effect in place of the
/// object.
const PLACES: [(bool, Option<usize>); 3] = [(false, None), (true, None), (false, Some(0))];

/// A red that is linked to a swatch with a very long name. When every fill of `n` has this paint and `n` has no strokes,
/// its copies take `tenths` tenths of the limit on the faces that the 3D effect of `n` has without mapped graphics.
fn large_paint(n: &Node, tenths: usize) -> Paint {
    let effect = &n.appearance.effects[0];
    let params = crate::merged_params(&effect.id, &effect.params);
    let mut squares: Vec<(PathData, FillRule)> = vec![];
    n.walk(&mut |n| squares.extend(profile(n)));
    let bounds = squares.iter().filter_map(|(path, _)| path.bounds()).reduce(|a, b| a.union(b)).unwrap();
    let copies: usize = squares
        .iter()
        .map(|(path, rule)| {
            if effect.id == crate::REVOLVE {
                4 * vectorcraft_three_d::revolve(path, bounds, crate::revolve::revolve_options(&params)).unwrap().len()
            } else {
                facet_copies(&facets(&effect.id, path, *rule, bounds, &params).unwrap(), &Paint::solid(RED), false)
            }
        })
        .sum();
    Paint::Solid { color: RED, swatch: Some("s".repeat(crate::revolve::MAX_PAINT_COPIES * tenths / 10 / copies)), tint: 1.0 }
}

/// `n` with `paint` on every fill and without strokes, and with its 3D effect on fill `at` when that is given.
fn filled(mut n: Node, paint: Paint, at: Option<usize>) -> Node {
    let look: Shared<Appearance> = Appearance::basic(paint, Paint::None, 0.0).into();
    let effects = std::mem::take(&mut n.appearance.effects);
    match n.children_mut() {
        Some(squares) => squares.iter_mut().for_each(|square| Arc::make_mut(square).appearance = look.clone()),
        None => n.appearance = look,
    }
    *n.appearance.effects_mut(at).unwrap() = effects;
    n
}

/// The check that a command makes of the 3D effect of `n`, which is on fill `at` when that is given.
fn checked(doc: &Document, n: &Node, at: Option<usize>) -> Result<(), String> {
    let effect = &at.map_or(&n.appearance.effects, |k| n.appearance.items[k].effects())[0];
    validate_three_d_at_in(Some(doc), n, &effect.id, &effect.params, (at, 0))
}

/// Whether a command accepts the 3D effect of `n`, which is on fill `at` when that is given, and whether its shaded faces
/// are drawn.
fn accepted_and_drawn(doc: &Document, n: &Node, at: Option<usize>) -> (bool, bool) {
    let art = crate::revolve_art_in(Some(doc), n).or_else(|| solid_art_in(Some(doc), n));
    (checked(doc, n, at).is_ok(), art.is_some())
}

/// The copies of a paint are limited, and they are counted in the color that the faces show. A fill that is too large to
/// copy to every face is refused under a material that keeps the fill, and its object is drawn without the effect. Under
/// a material with a base color the same fill is accepted, and the faces are drawn.
#[test]
fn a_fill_that_the_base_color_replaces_does_not_count_toward_the_limit_on_copies() {
    let doc = document();
    let [r, g, b] = BASE;
    let [kept, replaced] = [json!({"roughness": 0.6}), json!({"roughness": 0.6, "baseColor": [r, g, b, 1.0]})];
    let cases = [EXTRUDE, crate::REVOLVE, INFLATE].into_iter().flat_map(|id| PLACES.map(|place| (id, place)));
    // Rotate has one face with two copies of its paint, so the large paint of this case takes 128 MB.
    for (id, (grouped, at)) in cases.chain([(ROTATE, PLACES[0])]) {
        for (material, tenths, want) in [(&kept, 0, true), (&kept, 10, false), (&replaced, 10, true)] {
            let n = object(id, grouped, None, 1.0, &json!({"material": material, "graphics": [{"symbol": "Mark"}]}));
            let paint = large_paint(&n, tenths);
            let found = accepted_and_drawn(&doc, &filled(n, paint, at), at);
            assert_eq!(found, (want, want), "{id}, grouped {grouped}, on fill {at:?}, {material}, {tenths} tenths");
        }
    }
}

/// The copies on an unlit material are counted on the faces without Shading. Colored light adds faces and puts an
/// underlay below them, so a fill that fits the unlit faces is too large for the lit ones.
#[test]
fn the_copies_of_a_fill_are_counted_on_the_faces_of_an_unlit_material() {
    let doc = document();
    // Inflate cuts a face with a mapped graphic into more faces, so its share of the limit is smaller.
    for (id, share) in [(crate::REVOLVE, 5), (INFLATE, 3)] {
        for (grouped, at) in PLACES {
            let with = |material: &Value, shade: bool| {
                let params = json!({"material": material, "shade": shade, "lightColor": "#ff0000", "graphics": [{"symbol": "Mark"}]});
                object(id, grouped, None, 1.0, &params)
            };
            let [lit, unlit] = [json!({}), json!({"unlit": true})];
            for (material, tenths, want) in [(&lit, 0, true), (&lit, share, false), (&unlit, share, true)] {
                let paint = large_paint(&with(&lit, false), tenths);
                let found = accepted_and_drawn(&doc, &filled(with(material, true), paint, at), at);
                assert_eq!(found, (want, want), "{id}, grouped {grouped}, on fill {at:?}, {material}, {tenths} tenths");
            }
        }
    }
}

/// The limit on the faces of an object counts the faces that are drawn. Colored light cuts the cells of an Inflate into
/// triangles, and an unlit material leaves them whole, so a limit between the two counts refuses the lit material alone.
/// A shape without a fill, whose outline is checked too, counts in the same way. The shadow has a limit of its own.
#[test]
fn the_faces_of_an_inflate_are_counted_as_its_material_shows_them() {
    let doc = document();
    let with = |grouped: bool, filled: bool, material: &Value, shadow: bool| {
        let params = json!({"material": material, "lightColor": "#ff0000", "shadow": shadow});
        let mut n = object(INFLATE, grouped, None, 1.0, &params);
        let hide_fills = |look: &mut Appearance| look.items.retain(|item| filled || matches!(item, AppearanceItem::Stroke(_)));
        match n.children_mut() {
            Some(squares) => squares.iter_mut().for_each(|square| hide_fills(&mut Arc::make_mut(square).appearance)),
            None => hide_fills(&mut n.appearance),
        }
        n
    };
    // The fewest faces that the limit has to allow for a command to accept `n`.
    let counted = |n: &Node| {
        let accepted = |limit: usize| {
            let _limit = super::tests::FaceLimit::set(limit);
            checked(&doc, n, None).is_ok()
        };
        let (mut refused, mut fits) = (0, MAX_OBJECT_FACES);
        assert!(accepted(fits) && !accepted(refused));
        while fits - refused > 1 {
            let middle = refused.midpoint(fits);
            *(if accepted(middle) { &mut fits } else { &mut refused }) = middle;
        }
        fits
    };
    let [lit, unlit] = [json!({}), json!({"unlit": true})];
    for (grouped, filled) in [(false, true), (true, true), (false, false)] {
        let [most, fewest] = [&lit, &unlit].map(|material| counted(&with(grouped, filled, material, false)));
        assert!(fewest < most, "grouped {grouped}, filled {filled}: {fewest} faces without light, {most} with it");
        let _limit = super::tests::FaceLimit::set(fewest.midpoint(most));
        for (material, shadow, want) in [(&lit, false, false), (&unlit, false, true), (&lit, true, false), (&unlit, true, true)] {
            let found = accepted_and_drawn(&doc, &with(grouped, filled, material, shadow), None);
            assert_eq!(found, (want, want), "grouped {grouped}, filled {filled}, {material}, shadow {shadow}");
        }
    }
}

/// Wireframe mode draws the edges of the lit faces, whatever the material, so the limit on the faces of an object counts
/// those under an unlit material too. A limit that the unlit faces fit in and the lit ones do not refuses both.
#[test]
fn the_edges_of_an_inflate_are_counted_as_wireframe_mode_draws_them() {
    let doc = document();
    let with = |grouped: bool, filled: bool, unlit: bool, mode: &str| {
        let mut n = object(INFLATE, grouped, None, 1.0, &json!({"material": {"unlit": unlit}, "lightColor": "#ff0000"}));
        n.appearance.effects[0].params["render"] = json!({"mode": mode});
        let hide_fills = |look: &mut Appearance| look.items.retain(|item| filled || matches!(item, AppearanceItem::Stroke(_)));
        match n.children_mut() {
            Some(squares) => squares.iter_mut().for_each(|square| hide_fills(&mut Arc::make_mut(square).appearance)),
            None => hide_fills(&mut n.appearance),
        }
        n
    };
    let found_at = |limit: usize, n: &Node| {
        let _limit = super::tests::FaceLimit::set(limit);
        accepted_and_drawn(&doc, n, None)
    };
    for (grouped, filled) in [(false, true), (true, true), (false, false)] {
        // The fewest faces that the limit has to allow for the lit edges, and the same for the unlit shaded faces.
        let [edges, unlit_faces] = [(false, "wireframe"), (true, "shaded")].map(|(unlit, mode)| {
            let n = with(grouped, filled, unlit, mode);
            let (mut refused, mut fits) = (0, MAX_OBJECT_FACES);
            while fits - refused > 1 {
                let middle = refused.midpoint(fits);
                *(if found_at(middle, &n).1 { &mut fits } else { &mut refused }) = middle;
            }
            fits
        });
        assert!(unlit_faces < edges, "grouped {grouped}, filled {filled}: {unlit_faces} faces without light, {edges} with it");
        for (limit, want) in [(unlit_faces, false), (edges - 1, false), (edges, true)] {
            for unlit in [false, true] {
                let found = found_at(limit, &with(grouped, filled, unlit, "wireframe"));
                assert_eq!(found, (want, want), "grouped {grouped}, filled {filled}, unlit {unlit}, at most {limit} faces");
            }
        }
    }
}

/// A command builds the surface of a Revolve once to check it, as it is drawn, also under an unlit material. Shading
/// makes two faces where a surface without it has one, so a polygon with 700 sides is within the limit on faces only
/// under the unlit material.
#[test]
fn a_revolve_is_checked_on_one_build_of_its_drawn_faces() {
    let doc = document();
    let materials = [json!({}), json!({"unlit": true})];
    for (grouped, at) in PLACES {
        let [lit, unlit] = materials.each_ref().map(|material| {
            let n = filled(object(crate::REVOLVE, grouped, None, 1.0, &json!({"material": material})), Paint::solid(RED), at);
            let before = vectorcraft_three_d::geometry_work();
            checked(&doc, &n, at).unwrap();
            vectorcraft_three_d::geometry_work() - before
        });
        assert_eq!(unlit, lit, "grouped {grouped}, on fill {at:?}: the work of the check");
    }
    for at in [None, Some(0)] {
        let accepted = materials.each_ref().map(|material| {
            let sides = shapes::polygon(Point::new(50.0, 50.0), 50.0, 700, 0.0);
            let mut n = Node::path(NodeId(1), sides, Appearance::default());
            let params = json!({"material": material, "segments": 128});
            n.appearance.effects = object(crate::REVOLVE, false, None, 1.0, &params).appearance.effects.clone();
            checked(&doc, &filled(n, Paint::solid(RED), at), at).is_ok()
        });
        assert_eq!(accepted, [false, true], "on fill {at:?}");
    }
}
