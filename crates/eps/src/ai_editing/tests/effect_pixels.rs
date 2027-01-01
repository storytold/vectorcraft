//! Drawn looks that hold what shadows, glows, feathers and blurs draw.

use craft_geom::Vec2;
use serde_json::json;
use vectorcraft_doc::{ColorMode, Effect};

use super::*;

fn with_pixels() -> AiEditingOptions {
    AiEditingOptions { effect_pixels: true, ..opts() }
}

/// A 100 × 100 document at 144 pixels an inch with a red square that has `effects`.
fn square_with(effects: Vec<Effect>) -> Document {
    let mut doc = Document::new(100.0, 100.0);
    doc.raster_effects_ppi = 144.0;
    let n = styled_rect(&mut doc, "Red", Rect::new(30.0, 30.0, 70.0, 70.0), solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, effects);
    put(&mut doc, n);
    doc
}

fn rasters(program: &[u8]) -> usize {
    shown(program).matches("%AI5_BeginRaster").count()
}

/// The document of `program` with each object as its drawn look: the objects name an art style that
/// the data doesn't have.
fn looks(program: &[u8]) -> Document {
    let (from, to) = (b"1 (Anon 1) XW".as_slice(), b"1 (Anon 9) XW".as_slice());
    let mut bytes = program.to_vec();
    let at: Vec<usize> = bytes.windows(from.len()).enumerate().filter(|(_, w)| *w == from).map(|(i, _)| i).collect();
    assert!(!at.is_empty(), "no object has a style");
    for i in at {
        bytes[i..i + to.len()].copy_from_slice(to);
    }
    crate::ai_alone(&bytes).unwrap().0
}

/// The mean difference of the channels of `a` and `b` drawn over the page.
fn difference(a: &Document, b: &Document) -> f64 {
    let draw = |d: &Document| vectorcraft_testkit::raster::render_region(d, Rect::new(0.0, 0.0, 100.0, 100.0), 2.0);
    let (a, b) = (draw(a), draw(b));
    assert_eq!((a.width, a.height), (b.width, b.height));
    let mut sum = 0.0;
    for y in 0..a.height {
        for x in 0..a.width {
            let (p, q) = (a.pixel(x, y), b.pixel(x, y));
            sum += (0..3).map(|c| f64::from(p[c].abs_diff(q[c]))).sum::<f64>();
        }
    }
    sum / (3.0 * f64::from(a.width) * f64::from(a.height))
}

fn cases() -> Vec<(&'static str, Vec<Effect>, usize)> {
    let shadow = || fx("stylize.dropShadow", json!({"x": 8.0, "y": 6.0, "blur": 5.0, "opacity": 75.0, "color": "#0000ff", "mode": "normal"}));
    let feather = || fx("stylize.feather", json!({"radius": 10.0}));
    vec![
        ("a shadow in a color", vec![shadow()], 1),
        (
            "a shadow with a darkness",
            vec![fx("stylize.dropShadow", json!({"x": 8.0, "y": 6.0, "blur": 5.0, "shade": "darkness", "darkness": 50.0}))],
            1,
        ),
        ("an outer glow", vec![fx("stylize.outerGlow", json!({"blur": 12.0, "opacity": 100.0, "mode": "normal", "color": "#00a000"}))], 1),
        (
            "an inner glow",
            vec![fx("stylize.innerGlow", json!({"source": "edge", "blur": 12.0, "opacity": 100.0, "mode": "normal", "color": "#0000ff"}))],
            1,
        ),
        ("a feather", vec![feather()], 1),
        ("a feather with a shadow", vec![feather(), shadow()], 2),
        ("a shadow that is feathered with the art", vec![shadow(), feather()], 1),
        (
            "a feather with an inner glow",
            vec![feather(), fx("stylize.innerGlow", json!({"source": "edge", "blur": 8.0, "opacity": 100.0, "mode": "normal", "color": "#0000ff"}))],
            2,
        ),
        ("a blur", vec![fx("blur.gaussian", json!({"radius": 12.0}))], 1),
    ]
}

/// The look of an object with a shadow, a glow, a Feather or a blur draws as the object does.
#[test]
fn looks_draw_as_the_objects_with_their_effects() {
    for (what, effects, images) in cases() {
        let doc = square_with(effects);
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert_eq!(rasters(&out.program), images, "{what}");
        let near = difference(&doc, &looks(&out.program));
        let far = difference(&doc, &square_with(vec![]));
        assert!(near < 1.5 && near < far / 3.0, "{what}: the look differs by {near}, art without effects by {far}");
    }

    let glow = fx("stylize.innerGlow", json!({"source": "center", "blur": 8.0, "opacity": 100.0, "mode": "normal", "color": "#ffffff"}));
    let mut doc = square_with(vec![glow]);
    doc.color_mode = ColorMode::Cmyk;
    let out = export_ai_editing(&doc, &with_pixels()).unwrap();
    assert_eq!(rasters(&out.program), 1);
    let look = looks(&out.program);
    assert_eq!(look.color_mode, ColorMode::Cmyk);
    let near = difference(&doc, &look);
    assert!(near < 1.5, "a CMYK inner glow: the look differs by {near}");
    let center = |d| vectorcraft_testkit::raster::render_region(d, Rect::new(49.0, 49.0, 51.0, 51.0), 2.0).pixel(2, 2);
    let (p, q) = (center(&doc), center(&look));
    assert!((0..3).all(|c| p[c].abs_diff(q[c]) <= 5), "the glow's center: {p:?}, {q:?}");
}

/// The objects keep their effects live, and the pixels of their looks don't stay in the document.
#[test]
fn objects_with_pixels_in_their_looks_stay_live() {
    for (what, effects, _) in cases() {
        let doc = square_with(effects.clone());
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert!(!out.warnings.iter().any(|w| w == writer::EFFECTS || w == writer::EFFECT_LOOKS), "{what}: {:?}", out.warnings);
        let back = crate::ai_alone(&out.program).unwrap().0;
        let [n] = back.layers[0].children().unwrap().as_slice() else { panic!("{what}: {:#?}", back.layers[0]) };
        assert!(matches!(n.kind, NodeKind::Path { .. }), "{what}: {:?}", n.kind);
        assert!(n.extras().mask.is_none(), "{what}");
        let ids = |list: &[Effect]| list.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&n.appearance.effects), ids(&effects), "{what}");
    }
}

/// A Darkness takes its amount from each channel of a gray, and a Feather softens the edge between a
/// fill and its stroke.
#[test]
fn looks_have_the_colors_the_effects_draw() {
    let gray = solid(Color::rgb(0.5, 0.5, 0.5));
    let dark = fx(
        "stylize.dropShadow",
        json!({"x": 25.0, "y": 0.0, "blur": 0.0, "opacity": 100.0, "mode": "normal", "shade": "darkness", "darkness": 40.0}),
    );
    let feather = fx("stylize.feather", json!({"radius": 16.0}));
    for (what, fill, stroke, effect, images) in [
        ("a darkness", gray, Paint::None, dark, 1),
        ("a feather over two colors", solid(Color::rgb(1.0, 0.0, 0.0)), solid(Color::rgb(0.0, 0.0, 1.0)), feather, 1),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 144.0;
        let mut n = styled_rect(&mut doc, "Square", Rect::new(30.0, 30.0, 70.0, 70.0), fill, stroke, vec![effect]);
        for item in &mut n.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.width = 12.0;
            }
        }
        put(&mut doc, n);
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert_eq!(rasters(&out.program), images, "{what}");
        let near = difference(&doc, &looks(&out.program));
        assert!(near < 1.0, "{what}: the look differs by {near}");
    }
}

/// A feathered gradient keeps its mask and warns when the mask leaves sharp color edges.
#[test]
fn feathered_gradient_looks_warn_when_colors_differ() {
    let smooth = vec![GradientStop::new(0.0, Color::rgb(0.45, 0.45, 0.45)), GradientStop::new(1.0, Color::rgb(0.55, 0.55, 0.55))];
    let hard = vec![
        GradientStop::new(0.0, Color::BLACK),
        GradientStop::new(0.5, Color::BLACK),
        GradientStop::new(0.5, Color::WHITE),
        GradientStop::new(1.0, Color::WHITE),
    ];
    let feather = fx("stylize.feather", json!({"radius": 10.0}));
    for (what, stops, stroke, warns) in
        [("smooth", smooth.clone(), Paint::None, false), ("hard stop", hard, Paint::None, true), ("with a stroke", smooth, solid(Color::BLACK), true)]
    {
        let fill = gradient_paint(Gradient::new(GradientKind::Linear, stops), None, None);
        let mut doc = Document::new(100.0, 100.0);
        let mut n = styled_rect(&mut doc, "Square", Rect::new(30.0, 30.0, 70.0, 70.0), fill, stroke, vec![feather.clone()]);
        for item in &mut n.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.width = 12.0;
            }
        }
        put(&mut doc, n);
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert_eq!(rasters(&out.program), 1, "{what}");
        assert!(shown(&out.program).contains("(AI9_Mask)"), "{what}");
        assert_eq!(out.warnings.iter().any(|w| w == writer::EFFECT_LOOKS), warns, "{what}: {:?}", out.warnings);
    }
}

/// Art shrunk for a large canvas has as many pixels in its look as at its own size.
#[test]
fn large_canvas_looks_keep_their_pixel_dimensions() {
    let size = |doc: &Document| {
        let out = export_ai_editing(doc, &with_pixels()).unwrap();
        assert_eq!(rasters(&out.program), 1, "{:?}", out.warnings);
        let program = shown(&out.program);
        let header = program.lines().find(|line| line.ends_with(" Xh")).unwrap();
        let mut fields = header.split_ascii_whitespace().rev().skip(2);
        let h = fields.next().unwrap().parse::<u32>().unwrap();
        let w = fields.next().unwrap().parse::<u32>().unwrap();
        (w, h)
    };
    for (id, params) in [("blur.gaussian", json!({"radius": 12.0})), ("stylize.outerGlow", json!({"blur": 12.0}))] {
        let doc = square_with(vec![fx(id, params)]);
        let (w, h) = size(&doc);
        let (large_w, large_h) = size(&on_large_canvas(doc));
        assert!(w.abs_diff(large_w) <= 2 && h.abs_diff(large_h) <= 2, "{id}: {w}x{h} became {large_w}x{large_h}");
    }
}

/// The RGB images in the looks of a CMYK document give one warning. Gray masks give none.
#[test]
fn cmyk_looks_warn_once_for_rgb_images() {
    let blur = fx("blur.gaussian", json!({"radius": 12.0}));
    let darkness = fx("stylize.dropShadow", json!({"shade": "darkness", "darkness": 50.0}));
    let feather = fx("stylize.feather", json!({"radius": 16.0}));
    let red = solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
    let blue = solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    for (what, effects, stroke, warns) in [
        ("blur and darkness", vec![blur, darkness], Paint::None, true),
        ("Feather over two colors", vec![feather.clone()], blue, true),
        ("gray masks", vec![feather, drop_shadow()], Paint::None, false),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        doc.color_mode = ColorMode::Cmyk;
        let images = effects.len();
        for (i, effect) in effects.into_iter().enumerate() {
            let bounds = Rect::new(15.0, 15.0, 55.0, 55.0) + Vec2::new(i as f64 * 30.0, i as f64 * 30.0);
            let mut n = styled_rect(&mut doc, "Square", bounds, red.clone(), stroke.clone(), vec![effect]);
            for item in &mut n.appearance.items {
                if let AppearanceItem::Stroke(s) = item {
                    s.width = 12.0;
                }
            }
            put(&mut doc, n);
        }
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert_eq!(rasters(&out.program), images, "{what}: {:?}", out.warnings);
        let warnings = out.warnings.iter().filter(|w| w.as_str() == writer::CMYK_EFFECT_LOOKS).count();
        assert_eq!(warnings, usize::from(warns), "{what}: {:?}", out.warnings);
        assert_eq!(shown(&out.program).matches("/DeviceRGB XN").count(), if warns { images } else { 0 }, "{what}");
    }
}

/// An effect of no radius adds nothing to the look, and the object keeps it.
#[test]
fn zero_radius_effects_stay_live_without_look_pixels() {
    for id in ["stylize.feather", "blur.gaussian"] {
        let doc = square_with(vec![fx(id, json!({"radius": 0.0}))]);
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert_eq!(rasters(&out.program), 0, "{id}");
        assert!(!shown(&out.program).contains("(AI9_Mask)"), "{id}");
        assert!(!out.warnings.iter().any(|w| w == writer::EFFECTS || w == writer::EFFECT_LOOKS), "{id}: {:?}", out.warnings);
        let back = crate::ai_alone(&out.program).unwrap().0;
        let n = &back.layers[0].children().unwrap()[0];
        let [effect] = n.appearance.effects.as_slice() else { panic!("{id}: {:?}", n.appearance.effects) };
        assert_eq!(effect.id, id);
        assert_eq!(effect.params["radius"].as_f64(), Some(0.0), "{id}");
    }
}

/// A group whose look lacks the shadow of a member gives a warning.
#[test]
fn a_members_shadow_missing_from_a_groups_look_warns() {
    for own in [vec![], vec![drop_shadow()]] {
        let mut doc = Document::new(100.0, 100.0);
        let mut member = square(&mut doc, Rect::new(20.0, 20.0, 50.0, 50.0), Color::BLACK);
        member.appearance.effects = own.clone();
        let mut n = group(&mut doc, vec![member], false);
        n.appearance = Appearance { effects: vec![drop_shadow()], ..Appearance::default() }.into();
        put(&mut doc, n);
        let out = export_ai_editing(&doc, &with_pixels()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == writer::EFFECT_LOOKS), !own.is_empty(), "{:?}", out.warnings);
    }
}

/// The looks of a group and of type with a shadow or a blur hold their pixels too.
#[test]
fn groups_and_type_have_pixels_in_their_looks() {
    let shadow = fx("stylize.dropShadow", json!({"x": 8.0, "y": 6.0, "blur": 4.0}));
    let make = |typed: bool, effect: &Effect| {
        let mut doc = Document::new(100.0, 100.0);
        let mut n = if typed {
            ann(&mut doc)
        } else {
            let (a, b) = (Rect::new(20.0, 20.0, 50.0, 50.0), Rect::new(40.0, 40.0, 70.0, 70.0));
            let members = vec![square(&mut doc, a, Color::BLACK), square(&mut doc, b, Color::rgb(1.0, 0.0, 0.0))];
            group(&mut doc, members, false)
        };
        n.appearance = Appearance { effects: vec![effect.clone()], ..Appearance::default() }.into();
        put(&mut doc, n);
        doc
    };
    for effect in [shadow, blurred()] {
        for typed in [false, true] {
            let what = format!("{}, typed {typed}", effect.id);
            let doc = make(typed, &effect);
            let out = export_ai_editing(&doc, &with_pixels()).unwrap();
            assert_eq!(rasters(&out.program), 1, "{what}");
            let back = crate::ai_alone(&out.program).unwrap().0;
            let n = &back.layers[0].children().unwrap()[0];
            assert_eq!((matches!(n.kind, NodeKind::Text(_)), n.appearance.effects.len()), (typed, 1), "{what}: {n:?}");
        }
    }
}

/// The group's members knock each other out, and its shadow shows under them.
#[test]
fn a_knockout_groups_shadow_matches_its_look() {
    let mut doc = Document::new(100.0, 100.0);
    doc.raster_effects_ppi = 144.0;
    let mut a = square(&mut doc, Rect::new(20.0, 10.0, 55.0, 50.0), Color::BLACK);
    let mut b = square(&mut doc, Rect::new(35.0, 10.0, 70.0, 50.0), Color::rgb(1.0, 0.0, 0.0));
    (a.opacity, b.opacity) = (0.5, 0.5);
    let mut n = group(&mut doc, vec![a, b], false);
    n.knockout = Knockout::On;
    n.appearance.effects = vec![fx("stylize.dropShadow", json!({"x": 0.0, "y": 35.0, "blur": 0.0, "opacity": 100.0, "mode": "normal"}))];
    put(&mut doc, n);

    let out = export_ai_editing(&doc, &with_pixels()).unwrap();
    assert_eq!(rasters(&out.program), 1);
    let near = difference(&doc, &looks(&out.program));
    assert!(near < 0.5, "the knockout group's look differs by {near}");
    let back = crate::ai_alone(&out.program).unwrap().0;
    let [n] = back.layers[0].children().unwrap().as_slice() else { panic!("{:#?}", back.layers[0]) };
    assert_eq!((n.knockout, n.appearance.effects.len()), (Knockout::On, 1));
}

/// A look that needs a mask keeps its vector art when the mask is too deep to write.
#[test]
fn looks_without_room_to_nest_their_masks_keep_their_vector_art() {
    for id in ["stylize.dropShadow", "stylize.outerGlow", "stylize.innerGlow", "stylize.feather"] {
        for (levels, fits) in [(writer::MAX_NEST - 1, true), (writer::MAX_NEST, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let bounds = Rect::new(25.0, 25.0, 75.0, 75.0);
            let mut n = styled_rect(&mut doc, "Square", bounds, solid(Color::WHITE), Paint::None, vec![fx(id, json!({}))]);
            for _ in 0..levels {
                let mut owner = square(&mut doc, bounds, Color::WHITE);
                owner.extras_mut().mask = Some(Box::new(OpacityMask::new(n, true)));
                n = owner;
            }
            put(&mut doc, n);

            let out = export_ai_editing(&doc, &with_pixels()).unwrap();
            assert_eq!(rasters(&out.program), usize::from(fits), "{id} at {levels}");
            assert_eq!(out.warnings.iter().any(|w| w == writer::EFFECT_LOOKS), !fits, "{id} at {levels}: {:?}", out.warnings);
            let program = shown(&out.program);
            assert_eq!(program.matches("(AI9_Mask)").count(), levels as usize + usize::from(fits), "{id} at {levels}");
            assert!(program.contains("1 (Anon 1) XW"), "{id} at {levels}: the effect stays live");
        }
    }
}

/// A look has no pixels where the caller asks for none, where the reader places the object's paint by
/// the look, and where the file has little room left. A warning says so, but for a hidden object and
/// where none are asked for.
#[test]
fn looks_without_pixels() {
    let feather = || fx("stylize.feather", json!({"radius": 5.0}));
    let result = |out: AiEditingOutput| (rasters(&out.program), out.warnings.iter().any(|w| w == writer::EFFECT_LOOKS));
    let doc = square_with(vec![feather()]);
    assert_eq!(result(export_ai_editing(&doc, &opts()).unwrap()), (0, false), "without the option");
    assert_eq!(result(export_within(&doc, &with_pixels(), 100).unwrap()), (0, true), "with room for few objects");
    let was = writer::IMAGE_DATA_LIMIT.with(|l| l.replace(1000));
    let limited = export_ai_editing(&doc, &with_pixels());
    writer::IMAGE_DATA_LIMIT.with(|l| l.set(was));
    assert_eq!(result(limited.unwrap()), (0, true), "with room for little image data");

    let two = square_with(vec![drop_shadow(), drop_shadow()]);
    assert_eq!(result(export_ai_editing(&two, &with_pixels()).unwrap()), (0, true), "two shadows");

    let mut hidden = square_with(vec![feather()]);
    let id = hidden.layers[0].children().unwrap()[0].id;
    hidden.node_mut(id).unwrap().visible = false;
    assert_eq!(result(export_ai_editing(&hidden, &with_pixels()).unwrap()), (0, false), "a hidden object");
}
