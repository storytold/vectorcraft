//! Blending in CMYK documents ([`crate::ink`]): blend modes and opacity composite inks.

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::blend::MASK_LUM;
use vectorcraft_color::{BlendMode as Blend, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, ColorMode, ImageBlob, ImageObject, Node, OpacityMask};

fn rect(d: &mut Document, r: Rect, c: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

fn add(d: &mut Document, n: Node) {
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

/// `below` over the whole 20 pt page and `top` (10 pt in the middle) with `mode` and `opacity`.
fn doc(mode: ColorMode, below: Option<Color>, top: Color, blend: Blend, opacity: f32) -> Document {
    let mut d = Document::new_with_mode(20.0, 20.0, mode);
    if let Some(b) = below {
        let n = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), b);
        add(&mut d, n);
    }
    let mut n = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), top);
    (n.blend, n.opacity) = (blend, opacity);
    add(&mut d, n);
    d
}

/// The centre pixel, rendered on white.
fn centre(d: &Document) -> [u8; 4] {
    Renderer::new().render_region(d, d.artboards[0].rect, 1.0, true).pixel(10, 10)
}

/// Screen colour of inks `cmyk`.
fn shown(cmyk: [f32; 4]) -> [u8; 4] {
    Color::cmyk(cmyk[0], cmyk[1], cmyk[2], cmyk[3]).to_rgba8(1.0)
}

fn near(a: [u8; 4], b: [u8; 4], tol: i32) -> bool {
    a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= tol)
}

const CYAN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
const MAGENTA: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };

#[test]
fn cyan_multiplied_over_magenta_prints_both_inks() {
    let got = centre(&doc(ColorMode::Cmyk, Some(MAGENTA), CYAN, Blend::Multiply, 1.0));
    let want = shown([1.0, 1.0, 0.0, 0.0]);
    assert!(near(got, want, 1), "{got:?} ≠ C100 M100 {want:?}");
    // Multiplying the screen colours instead gives a visibly different blue.
    let (c, m) = (CYAN.to_rgb(), MAGENTA.to_rgb());
    let screen = [0, 1, 2].map(|i| (c[i] * m[i] * 255.0).round() as i32);
    assert!((0..3).any(|i| (screen[i] - want[i] as i32).abs() > 10), "{screen:?} vs {want:?}");
}

/// Dark inks in a live Bitmap Rasterize effect on a transparent background show as black, in black
/// ink alone and in the other inks alone, and light ones show what is under the art; also when
/// another effect comes first.
#[test]
fn a_transparent_bitmap_reads_all_the_inks() {
    let bitmap = ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap"}));
    let blur = ("blur.gaussian", serde_json::json!({"radius": 0.1}));
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let violet = Color::cmyk(1.0, 1.0, 0.0, 0.0);
    let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    for fx in [vec![bitmap.clone()], vec![blur, bitmap]] {
        for (top, dark) in [(black, true), (violet, true), (yellow, false)] {
            let mut d = doc(ColorMode::Cmyk, Some(Color::WHITE), top, Blend::Normal, 1.0);
            let l = d.layers[0].id;
            let n = std::sync::Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[1]);
            n.appearance.effects =
                fx.iter().map(|(id, params)| vectorcraft_doc::Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
            let want = if dark { [0, 0, 0, 255] } else { [255; 4] };
            let got = centre(&d);
            assert!(near(got, want, 40), "{} effects, {top:?}: {got:?}", fx.len());
        }
        // CMYK white blends with black ink inside the group before the bitmap cutoff.
        for (blend, want) in [(Blend::Difference, [0, 0, 0, 255]), (Blend::Normal, CYAN.to_rgba8(1.0))] {
            let mut d = doc(ColorMode::Cmyk, Some(black), Color::cmyk(0.0, 0.0, 0.0, 0.0), blend, 1.0);
            let l = d.layers[0].id;
            let members = std::mem::take(d.children_mut(Some(l)).unwrap());
            let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), CYAN);
            add(&mut d, below);
            let mut group = Node::group(d.alloc_id(), members);
            group.appearance.effects =
                fx.iter().map(|(id, params)| vectorcraft_doc::Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
            add(&mut d, group);
            let got = centre(&d);
            assert!(near(got, want, 40), "{} effects, {blend:?}: {got:?}, expected {want:?}", fx.len());
        }
    }
}

/// Nested transparent Bitmap Rasterize effects in a CMYK document that blends in inks make a
/// number of images that grows linearly with their depth.
#[test]
fn nested_transparent_bitmaps_keep_dark_art_black_with_linear_raster_work() {
    let depth = 12;
    // A translucent corner makes the document blend in inks.
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let mut corner = rect(&mut d, Rect::new(0.0, 0.0, 2.0, 2.0), CYAN);
    corner.opacity = 0.5;
    add(&mut d, corner);
    let mut art = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for _ in 0..depth {
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        group.appearance.effects.push(vectorcraft_doc::Effect {
            id: "rasterize".into(),
            params: serde_json::json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap", "background": "transparent"}),
            visible: true,
        });
        art = group;
    }
    add(&mut d, art);
    let before = crate::fx::RASTERIZED.get();
    let got = centre(&d);
    let rasters = crate::fx::RASTERIZED.get() - before;
    assert!(near(got, [0, 0, 0, 255], 40), "dark art stays black: {got:?}");
    assert!(rasters > 0 && rasters <= 8 * depth, "{depth} effects used {rasters} rasters");
}

/// Transparent Bitmap Rasterize effects stacked in one object's appearance in a CMYK document
/// that blends in inks make a number of images that grows linearly with their count.
#[test]
fn stacked_transparent_bitmaps_keep_dark_art_black_with_linear_raster_work() {
    let count = 12;
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let mut corner = rect(&mut d, Rect::new(0.0, 0.0, 2.0, 2.0), CYAN);
    corner.opacity = 0.5;
    add(&mut d, corner);
    let mut art = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for _ in 0..count {
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "rasterize".into(),
            params: serde_json::json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap", "background": "transparent"}),
            visible: true,
        });
    }
    add(&mut d, art);
    let before = crate::fx::RASTERIZED.get();
    let got = centre(&d);
    let rasters = crate::fx::RASTERIZED.get() - before;
    assert!(near(got, [0, 0, 0, 255], 40), "dark art stays black: {got:?}");
    assert!(rasters > 0 && rasters <= 8 * count, "{count} effects used {rasters} rasters");
}

/// A Rasterize effect at 72 ppi with the Bitmap color model on a transparent background.
fn transparent_bitmap() -> vectorcraft_doc::Effect {
    let params = serde_json::json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap", "background": "transparent"});
    vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true }
}

/// A 60 pt page with a group of `art` that has `effects`.
fn filtered(mode: ColorMode, art: &[(Rect, Color)], effects: &[(&str, serde_json::Value)]) -> Document {
    let mut d = Document::new_with_mode(60.0, 60.0, mode);
    let members = art.iter().map(|(r, c)| Arc::new(rect(&mut d, *r, *c))).collect();
    let mut group = Node::group(d.alloc_id(), members);
    group.appearance.effects =
        effects.iter().map(|(id, params)| vectorcraft_doc::Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    add(&mut d, group);
    d
}

/// Pixel `(x, y)` of `d` (a 60 pt page) drawn with `opts`.
fn pixel(d: &Document, (x, y): (u32, u32), opts: &RenderOptions) -> [u8; 4] {
    Renderer::new().render(d, 60, 60, Affine::IDENTITY, opts).pixel(x, y)
}

const ART: Rect = Rect::new(10.0, 10.0, 50.0, 50.0);
const PAPER_WHITE: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };
const BLACK_INK: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 };

/// The Sketch filters, Neon Glow, Colored Pencil, Glowing Edges, Smart Blur's Edge Only mode and Cutout draw
/// art in a CMYK document as they draw art of the same screen color in an RGB document, whichever
/// inks hold it: none, black, the other three, or both.
#[test]
fn filters_that_redraw_tones_read_all_the_inks_once() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let relief = [("sketch.basRelief", serde_json::json!({}))];
    let plaster = [("sketch.plaster", serde_json::json!({}))];
    let neon = [("artistic.neonGlow", serde_json::json!({"glowBrightness": 50}))];
    let glowing = [("stylize.glowingEdges", serde_json::json!({"edgeWidth": 1, "edgeBrightness": 3, "smoothness": 1}))];
    let edges = [("blur.smart", serde_json::json!({"radius": 3, "blurMode": "edgeOnly"}))];
    let pencil = [("artistic.coloredPencil", serde_json::json!({"strokePressure": 15}))];
    // All of the art becomes one piece in its mean color.
    let one_piece = [("artistic.cutout", serde_json::json!({"edgeSimplicity": 10}))];
    let black_and_cyan = vec![(ART, BLACK_INK), (Rect::new(10.0, 10.0, 30.0, 50.0), Color::cmyk(1.0, 0.0, 0.0, 0.0))];
    let white_in_gray = vec![(ART, Color::cmyk(0.0, 0.0, 0.0, 0.3)), (Rect::new(20.0, 20.0, 40.0, 40.0), PAPER_WHITE)];
    // Bare gray paper, and the lightest strokes.
    let no_strokes = [("sketch.chalkCharcoal", serde_json::json!({"chalkArea": 0, "charcoalArea": 0}))];
    let no_pressure = [("sketch.chalkCharcoal", serde_json::json!({"strokePressure": 0}))];
    let (white, middle) = (vec![(ART, PAPER_WHITE)], (30, 30));
    let light_in_black = vec![(ART, BLACK_INK), (Rect::new(20.0, 20.0, 40.0, 40.0), Color::cmyk(0.0, 0.0, 0.0, 0.3))];
    for (art, effects, at) in [
        (white.clone(), &relief, middle),
        (white.clone(), &plaster, (30, 18)),
        (vec![(ART, Color::cmyk(0.0, 1.0, 0.0, 0.5))], &plaster, (30, 18)),
        (vec![(ART, BLACK_INK)], &relief, middle),
        (vec![(ART, Color::cmyk(1.0, 1.0, 0.0, 0.0))], &relief, middle),
        (vec![(ART, Color::cmyk(0.0, 1.0, 0.0, 0.5))], &relief, middle),
        (white.clone(), &neon, middle),
        // Beside the white square, where the pencil lines hide the gray paper.
        (white_in_gray, &pencil, (16, 30)),
        // Just inside the art's left side, where it ends at its bounds without a line.
        (white, &glowing, (11, 30)),
        // On the light square's left side, where a line glows.
        (light_in_black.clone(), &glowing, (20, 30)),
        // Just inside the light square's left side.
        (light_in_black, &edges, (21, 30)),
        (vec![(ART, Color::cmyk(0.0, 1.0, 0.0, 0.5))], &no_strokes, middle),
        (vec![(ART, Color::cmyk(0.0, 1.0, 0.0, 0.5))], &no_pressure, middle),
        (black_and_cyan, &one_piece, middle),
    ] {
        let [r, g, b, a] = pixel(&filtered(ColorMode::Rgb, &art, effects), at, &opts);
        assert_eq!(a, 255, "{effects:?} on {art:?}");
        // The filtered color shown through the CMYK document's inks, as a plain fill.
        let color = Color::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0);
        let want = pixel(&filtered(ColorMode::Cmyk, &[(ART, color)], &[]), at, &opts);
        let got = pixel(&filtered(ColorMode::Cmyk, &art, effects), at, &opts);
        assert!(near(got, want, 10), "{effects:?} on {art:?}: {got:?}, expected {want:?}");
    }
}

/// A Drop Shadow after a Rasterize and a Sketch filter keeps the filter's picture: the filter reads
/// the image in both ink planes and in the art's colors, not the plane or the darkened colors the
/// shadow is made in.
#[test]
fn a_shadow_after_a_sketch_filter_keeps_its_tones() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let image = ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72}));
    let relief = ("sketch.basRelief", serde_json::json!({}));
    for (ink, shade) in [(BLACK_INK, "color"), (PAPER_WHITE, "darkness")] {
        let shadow = ("stylize.dropShadow", serde_json::json!({"x": 4.0, "y": 4.0, "blur": 0.0, "opacity": 100.0, "shade": shade}));
        let draw = |effects: &[_]| pixel(&filtered(ColorMode::Cmyk, &[(ART, ink)], effects), (30, 30), &opts);
        let want = draw(&[image.clone(), relief.clone()]);
        let got = draw(&[image.clone(), relief.clone(), shadow]);
        assert!(near(got, want, 2), "{shade}: {got:?}, expected {want:?}");
    }
}

/// A Drop Shadow with Darkness after a Rasterize darkens the shadow and not the object's image.
#[test]
fn a_darkness_shadow_leaves_the_rasterized_object_its_own_colors() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let image = ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72}));
    let shadow = ("stylize.dropShadow", serde_json::json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "shade": "darkness"}));
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let draw = |effects: &[_], at| pixel(&filtered(mode, &[(ART, CYAN)], effects), at, &opts);
        let (got, want) = (draw(&[image.clone(), shadow.clone()], (30, 30)), draw(std::slice::from_ref(&image), (30, 30)));
        assert!(near(got, want, 2), "{mode:?}: {got:?}, expected {want:?}");
        let cast = draw(&[image.clone(), shadow.clone()], (55, 55));
        assert!(cast[3] == 255 && cast[..3].iter().all(|v| *v < 80), "{mode:?}: the shadow is dark: {cast:?}");
    }
}

/// The Darkness shadow of a group darkens a member's image by its own amount, not by the amount of
/// the shadow the member has after its Rasterize.
#[test]
fn a_groups_darkness_shadow_is_not_darkened_by_a_members_shadow() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let shadow = |at: i32, darkness: u32| {
        let params = serde_json::json!({"x": at, "y": at, "blur": 0, "opacity": 100, "mode": "normal", "shade": "darkness", "darkness": darkness});
        vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true }
    };
    let image = vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"useDocumentResolution": false, "resolution": 72}),
        visible: true,
    };
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let draw = |member: Vec<vectorcraft_doc::Effect>| {
            let mut d = filtered(mode, &[(ART, CYAN)], &[]);
            let layer = d.layers[0].id;
            let group = Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]);
            group.appearance.effects.push(shadow(8, 20));
            Arc::make_mut(&mut group.children_mut().unwrap()[0]).appearance.effects = member;
            pixel(&d, (55, 55), &opts)
        };
        let (got, want) = (draw(vec![image.clone(), shadow(-4, 60)]), draw(vec![image.clone()]));
        assert_eq!(want[3], 255, "{mode:?}: the group's shadow covers the pixel");
        assert!(near(got, want, 2), "{mode:?}: {got:?}, expected {want:?}");
    }
}

/// Repeating a Rasterize, a Sketch filter and a Drop Shadow in one appearance makes a bounded
/// number of images, not one that doubles with each repeat.
#[test]
fn stacked_sketch_filters_and_shadows_make_a_bounded_number_of_images() {
    let count = 10_u64;
    let image = ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72}));
    let relief = ("sketch.basRelief", serde_json::json!({}));
    let shadow = ("stylize.dropShadow", serde_json::json!({"x": 1, "y": 1, "blur": 0}));
    let shade = ("stylize.dropShadow", serde_json::json!({"x": 1, "y": 1, "blur": 0, "shade": "darkness", "darkness": 5}));
    // An image is made once for each color it is drawn in, and the colors below it change only a
    // few times on the way down the stack.
    for (step, most) in [(vec![image.clone(), relief, shadow], 2 * count * count * count), (vec![image, shade], 2 * count * count)] {
        let effects: Vec<_> = (0..count).flat_map(|_| step.clone()).collect();
        let before = crate::fx::RASTERIZED.get();
        pixel(&filtered(ColorMode::Cmyk, &[(ART, BLACK_INK)], &effects), (30, 30), &RenderOptions::default());
        let rasters = crate::fx::RASTERIZED.get() - before;
        assert!(rasters >= count && rasters <= most, "{count} repeats of {} effects used {rasters} rasters", step.len());
    }
}

/// Make `n` an empty area type object whose frame, over [`ART`], has `n`'s paint changed by `edit`.
fn type_frame(n: &mut Node, edit: impl Fn(&mut Appearance)) {
    let mut paint = Appearance::basic(Paint::solid(BLACK_INK), Paint::None, 0.0);
    edit(&mut paint);
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", vectorcraft_doc::CharStyle::default());
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(ART) };
    text.type_path_paint = Some(Box::new(paint));
    *n = Node::new(n.id, NodeKind::Text(Box::new(text)));
}

/// Separations Preview shows the dots of a Vector Halftone on an object that also has a Sketch
/// filter on the visible plates, not in the dots' own color.
#[test]
fn halftone_dots_of_sketch_filtered_art_follow_visible_separations() {
    use vectorcraft_color::cms::ProofSetup;

    let halftone = (vectorcraft_effects::addons::halftone::HALFTONE, serde_json::json!({"color": "#ff0000"}));
    let d = filtered(ColorMode::Cmyk, &[(ART, Color::cmyk(0.0, 0.0, 0.0, 0.7))], &[("sketch.basRelief", serde_json::json!({})), halftone]);
    let opts = RenderOptions {
        background: None,
        artboards: false,
        proof: Some(ProofSetup { separations: Some(vec!["Magenta".into()]), ..Default::default() }),
        ..Default::default()
    };
    let shown = Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &opts);
    let dots: Vec<_> = shown.pixels.as_chunks::<4>().0.iter().filter(|p| p[3] == 255).collect();
    assert!(!dots.is_empty(), "the object has dots");
    let tinted = dots.iter().find(|p| p[0].abs_diff(p[1]) > 4 || p[1].abs_diff(p[2]) > 4);
    assert_eq!(tinted, None, "a dot shows its own color on the grayscale plate");
}

/// Separations Preview shows a Sketch filter's finished grays on the visible plates, on an object,
/// one of its fills, a group or the frame of area type: the filter does not redraw each plate's tones.
#[test]
fn sketch_filters_are_independent_of_visible_separations() {
    use vectorcraft_color::cms::ProofSetup;

    let neutral = RenderOptions { background: None, artboards: false, ..Default::default() };
    let relief = [("sketch.basRelief", serde_json::json!({}))];
    let effect = vectorcraft_doc::Effect { id: relief[0].0.into(), params: relief[0].1.clone(), visible: true };
    let [r, g, b, _] = pixel(&filtered(ColorMode::Rgb, &[(ART, BLACK_INK)], &relief), (30, 30), &neutral);
    let color = Color::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0);
    let finished = filtered(ColorMode::Cmyk, &[(ART, color)], &[]);
    let on_member = |place: &dyn Fn(&mut Node)| {
        let mut d = filtered(ColorMode::Cmyk, &[(ART, BLACK_INK)], &[]);
        let layer = d.layers[0].id;
        let group = Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]);
        place(Arc::make_mut(&mut group.children_mut().unwrap()[0]));
        d
    };
    for (placement, d) in [
        ("group", filtered(ColorMode::Cmyk, &[(ART, BLACK_INK)], &relief)),
        ("object", on_member(&|n| n.appearance.effects.push(effect.clone()))),
        ("fill", on_member(&|n| n.appearance.items[0].effects_mut().push(effect.clone()))),
        ("type frame", on_member(&|n| type_frame(n, |paint| paint.effects.push(effect.clone())))),
        ("type frame fill", on_member(&|n| type_frame(n, |paint| paint.items[0].effects_mut().push(effect.clone())))),
    ] {
        for plate in ["Cyan", "Black"] {
            let options =
                RenderOptions { proof: Some(ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() }), ..neutral.clone() };
            let (got, want) = (pixel(&d, (30, 30), &options), pixel(&finished, (30, 30), &options));
            assert!(near(got, want, 8), "{placement}, {plate}: {got:?}, expected {want:?}");
        }
    }
}

/// Separations Preview gives a filter listed after a copying Transform effect the copies in their
/// own colors, also when the copies carry crop marks: Stamp prints a dark violet square (12..22
/// across, 24..34 down) and its copy 20 pt to the right black on the Black plate, though violet
/// holds no black ink. The highest balance has Stamp print violet whole, not as an outline.
#[test]
fn sketch_filters_on_copies_with_crop_marks_are_independent_of_visible_separations() {
    use vectorcraft_color::cms::ProofSetup;

    let opts = RenderOptions {
        background: None,
        artboards: false,
        proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }),
        ..Default::default()
    };
    let violet = Color::cmyk(1.0, 1.0, 0.0, 0.0);
    let marks = ("cropMarks", serde_json::json!({}));
    let copies = ("distort.transform", serde_json::json!({"moveH": 20, "copies": 1}));
    let stamp = ("sketch.stamp", serde_json::json!({"lightDarkBalance": 50}));
    for on_path in [false, true] {
        let draw = |effects: &[_]| {
            let mut d = filtered(ColorMode::Cmyk, &[(Rect::new(12.0, 24.0, 22.0, 34.0), violet)], effects);
            if on_path {
                let layer = d.layers[0].id;
                let group = Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]);
                let effects = std::mem::take(&mut group.appearance.effects);
                Arc::make_mut(&mut group.children_mut().unwrap()[0]).appearance.effects = effects;
            }
            Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &opts)
        };
        // The mark above the square's left side (15 pt down and up) lies on the edge of two pixels.
        let marked = |img: &Rendered| (11..=12).any(|x| img.pixel(x, 8)[3] > 0);
        let plain = draw(&[copies.clone(), stamp.clone()]);
        assert!(!marked(&plain), "on a path: {on_path}: no marks without Crop Marks");
        for effects in [vec![marks.clone(), copies.clone(), stamp.clone()], vec![marks.clone(), copies.clone(), marks.clone(), stamp.clone()]] {
            let img = draw(&effects);
            assert!(marked(&img), "on a path: {on_path}, {effects:?}: the square has its marks");
            for x in [17, 37] {
                let (got, want) = (img.pixel(x, 29), plain.pixel(x, 29));
                assert!(want[3] == 255 && want[0] < 128, "on a path: {on_path}: the copies without marks print black at {x}: {want:?}");
                assert!(near(got, want, 2), "on a path: {on_path}, {effects:?} at {x}: {got:?}, expected {want:?}");
            }
        }
    }
}

/// Separations Preview shows a Darkness shadow of filtered art on the visible plates: the shadow
/// of black art holds no cyan, one listed after a filter has the inks that the filter draws, and the
/// shadow of a group darkens the art a member's filter reads.
#[test]
fn darkness_shadows_of_sketch_filtered_art_follow_visible_separations() {
    use vectorcraft_color::cms::ProofSetup;

    let on_plate = |plate: &str| RenderOptions {
        background: None,
        artboards: false,
        proof: Some(ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() }),
        ..Default::default()
    };
    let shadow = |darkness: u32| {
        let params = serde_json::json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "shade": "darkness", "darkness": darkness});
        ("stylize.dropShadow", params)
    };
    let relief = ("sketch.basRelief", serde_json::json!({}));
    let at = (55, 55);
    let art = |effects: &[_]| filtered(ColorMode::Cmyk, &[(ART, BLACK_INK)], effects);
    assert_eq!(pixel(&art(&[shadow(0)]), at, &on_plate("Cyan")), [255; 4], "black art's shadow holds no cyan");
    // The shadow falls 10 pt right of and below what the filter listed before it draws.
    let (filter, cast) = (art(std::slice::from_ref(&relief)), art(&[relief, shadow(0)]));
    for plate in ["Cyan", "Black"] {
        let (got, want) = (pixel(&cast, at, &on_plate(plate)), pixel(&filter, (45, 45), &on_plate(plate)));
        assert!(near(got, want, 8), "the {plate} plate: {got:?}, expected {want:?}");
    }

    let mut d = filtered(ColorMode::Cmyk, &[(ART, Color::cmyk(0.0, 0.0, 0.0, 0.2))], &[shadow(100)]);
    let layer = d.layers[0].id;
    let group = Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]);
    let stamp = vectorcraft_doc::Effect { id: "sketch.stamp".into(), params: serde_json::json!({}), visible: true };
    Arc::make_mut(&mut group.children_mut().unwrap()[0]).appearance.effects.push(stamp);
    let [v, _, _, a] = pixel(&d, at, &on_plate("Black"));
    assert!(a == 255 && v < 128, "the darkened art stamps black: {v} at alpha {a}");
}

/// The display background is never part of a transparent Bitmap's ink-composition source.
#[test]
fn a_cmyk_bitmap_cutoff_is_independent_of_the_display_background() {
    use vectorcraft_color::cms::lab::srgb_to_lab;
    for gray in 110..=145u8 {
        let lab = srgb_to_lab([f32::from(gray) / 255.0; 3]);
        let top = Color::Lab { l: lab.l, a: lab.a, b: lab.b };
        let mut d = doc(ColorMode::Cmyk, Some(Color::WHITE), top, Blend::Normal, 1.0);
        let layer = d.layers[0].id;
        Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[1]).appearance.effects.push(transparent_bitmap());
        let render = |background| {
            let opts = RenderOptions { background, artboards: false, ..Default::default() };
            Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10)[0] < 128
        };
        // The drawing has its own opaque white backing, so the outer canvas color cannot
        // determine whether this lightness lies above or below the bitmap cutoff.
        assert_eq!(render(None), render(Some([gray, gray, gray, 255])), "gray {gray}");
    }
}

/// In an RGB document, the ink planes of a CMYK export hold ink where a transparent Bitmap effect
/// is black on the canvas and none where it is clear: the cutoff reads screen colors in both.
#[test]
fn rgb_transparent_bitmap_inks_follow_canvas_alpha() {
    let black = Color::gray(1.0);
    let white = Color::gray(0.0);
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    // White in Difference clears on screen. At 48% opacity in Screen, it stays below the
    // screen-color cutoff, while the corresponding 52% black ink displays as a light gray.
    for (blend, opacity, expected_alpha) in [(Blend::Difference, 1.0, 0), (Blend::Screen, 0.48, 255)] {
        let mut d = doc(ColorMode::Rgb, Some(black), white, blend, opacity);
        let layer = d.layers[0].id;
        let members = std::mem::take(d.children_mut(Some(layer)).unwrap());
        let mut group = Node::group(d.alloc_id(), members);
        group.appearance.effects.push(transparent_bitmap());
        add(&mut d, group);

        let mut r = Renderer::new();
        let canvas = r.render(&d, 20, 20, Affine::IDENTITY, &opts);
        let canvas_alpha = canvas.pixel(10, 10)[3];
        assert_eq!(canvas_alpha, expected_alpha, "white over black in {blend:?} at {opacity}: unexpected canvas alpha");
        let inks = r.render_region_inks(&d, d.artboards[0].rect, 1.0, &opts);
        let center_inks = inks.as_chunks::<4>().0[10 * 20 + 10];
        let has_ink = center_inks.iter().any(|&ink| ink > 0);
        assert_eq!(has_ink, canvas_alpha > 0, "{blend:?} at {opacity}: inks {center_inks:?} disagree with canvas alpha {canvas_alpha}");
    }
}

/// A renderer that has drawn an effect around a transparent Bitmap effect in one color mode draws
/// the document in the other mode as a new renderer does.
#[test]
fn effects_around_a_transparent_bitmap_refresh_when_document_color_mode_changes() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    for (id, params) in [
        ("blur.gaussian", serde_json::json!({"radius": 1.0})),
        ("stylize.dropShadow", serde_json::json!({"x": 4.0, "y": 4.0, "blur": 0.5, "opacity": 100.0})),
    ] {
        let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Rgb);
        let bitmap = difference_bitmap(&mut d);
        let mut outer = Node::group(d.alloc_id(), vec![Arc::new(bitmap)]);
        outer.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        add(&mut d, outer);

        let draw = |r: &mut Renderer, d: &Document| r.render_region_inks(d, d.artboards[0].rect, 1.0, &opts);
        let rgb = draw(&mut Renderer::new(), &d);
        d.color_mode = ColorMode::Cmyk;
        let cmyk = draw(&mut Renderer::new(), &d);
        assert!(rgb != cmyk, "{id}: the two modes produce different ink amounts");
        for (first, next, expected) in [(ColorMode::Rgb, ColorMode::Cmyk, &cmyk), (ColorMode::Cmyk, ColorMode::Rgb, &rgb)] {
            let mut r = Renderer::new();
            d.color_mode = first;
            draw(&mut r, &d);
            d.color_mode = next;
            assert!(&draw(&mut r, &d) == expected, "{id}: {first:?} to {next:?} matches a fresh renderer");
        }
    }
}

fn difference_bitmap(d: &mut Document) -> Node {
    // White in Difference over black makes white on screen and keeps black in the ink planes.
    let area = Rect::new(5.0, 5.0, 12.0, 12.0);
    let black = rect(d, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut white = rect(d, area, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    white.blend = Blend::Difference;
    let mut bitmap = Node::group(d.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
    bitmap.appearance.effects.push(transparent_bitmap());
    bitmap
}

/// A kept pattern tile that holds a transparent Bitmap effect is drawn again in the document's
/// other color mode.
#[test]
fn pattern_with_a_transparent_bitmap_refreshes_when_document_color_mode_changes() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    let pattern_doc = |mode| {
        let area = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(20.0, 20.0);
        d.color_mode = mode;
        let bitmap = difference_bitmap(&mut d);
        let mut pattern = PatternDef::new("Bitmap tile", vec![Arc::new(bitmap)]);
        pattern.tile = area;
        d.patterns.push(pattern);
        let fill = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(pattern_paint("Bitmap tile"), Paint::None, 0.0));
        add(&mut d, fill);
        d
    };
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let draw = |r: &mut Renderer, d: &Document| r.render_region_inks(d, d.artboards[0].rect, 1.0, &opts);
    // Each reference has its own pattern art, so the thread-local cache draws a new tile.
    let rgb = draw(&mut Renderer::new(), &pattern_doc(ColorMode::Rgb));
    let cmyk = draw(&mut Renderer::new(), &pattern_doc(ColorMode::Cmyk));
    assert_ne!(rgb, cmyk, "the two modes produce different ink amounts");

    for (first, next, before, after) in [(ColorMode::Rgb, ColorMode::Cmyk, &rgb, &cmyk), (ColorMode::Cmyk, ColorMode::Rgb, &cmyk, &rgb)] {
        let mut d = pattern_doc(first);
        let mut r = Renderer::new();
        assert_eq!(&draw(&mut r, &d), before, "the initial {first:?} draw matches its reference");
        d.color_mode = next;
        assert_eq!(&draw(&mut r, &d), after, "{first:?} to {next:?} matches a fresh tile");
    }
}

/// A group with a transparent Bitmap effect reads its content blended in inks when it is the
/// outermost one and in screen colors inside another, so a renderer that has drawn it one way
/// draws the other as a new renderer does: for the group's own image, for a blur before it, and
/// for a blurred or shadowed group that holds it.
#[test]
fn a_transparent_bitmap_drawn_alone_and_nested_keeps_separate_images() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let blur = || effect("blur.gaussian", serde_json::json!({"radius": 0.1}));
    let shadow = || {
        let params = serde_json::json!({"x": 4.0, "y": 4.0, "blur": 0.5, "opacity": 100.0});
        effect("stylize.dropShadow", params)
    };
    for (what, before, around) in [
        ("rasterize", None, None),
        ("blur, rasterize", Some(blur()), None),
        ("a blurred group", None, Some(blur())),
        ("a shadowed group", None, Some(shadow())),
    ] {
        let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), CYAN);
        add(&mut d, below);
        // CMYK white in Difference keeps black ink black, and makes black on screen white.
        let black = rect(&mut d, Rect::new(5.0, 5.0, 12.0, 12.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mut white = rect(&mut d, Rect::new(5.0, 5.0, 12.0, 12.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
        white.blend = Blend::Difference;
        let mut inner = Node::group(d.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
        inner.appearance.effects.extend(before);
        inner.appearance.effects.push(transparent_bitmap());
        let mut inner = Arc::new(inner);
        if let Some(fx) = around {
            let mut group = Node::group(d.alloc_id(), vec![inner]);
            group.appearance.effects.push(fx);
            inner = Arc::new(group);
        }
        let l = d.layers[0].id;
        let mut nested = d.clone();
        let mut outer = Node::group(nested.alloc_id(), vec![inner.clone()]);
        outer.appearance.effects.push(transparent_bitmap());
        nested.children_mut(Some(l)).unwrap().push(Arc::new(outer));
        let mut alone = d;
        alone.children_mut(Some(l)).unwrap().push(inner);
        let draw = |r: &mut Renderer, d: &Document| r.render(d, 20, 20, Affine::IDENTITY, &RenderOptions::default()).pixels;
        let fresh = |d: &Document| draw(&mut Renderer::new(), d);
        assert!(fresh(&alone) != fresh(&nested), "{what}: the two ways differ");
        for (first, then, order) in [(&nested, &alone, "nested, then alone"), (&alone, &nested, "alone, then nested")] {
            let mut r = Renderer::new();
            draw(&mut r, first);
            assert!(draw(&mut r, then) == fresh(then), "{what}: {order}");
        }
    }
}

/// Both ink passes of a transparent Bitmap effect draw the symbol instances in it, also the last
/// one the frame's allowance holds.
#[test]
fn a_transparent_bitmap_gives_both_ink_passes_the_same_symbol_allowance() {
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let art = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Black".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Black".into(), xf: Affine::IDENTITY });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    group.appearance.effects.push(transparent_bitmap());
    add(&mut d, group);
    crate::renderer::SYMBOL_START.set(vectorcraft_doc::MAX_SYMBOL_NODES - 1);
    let got = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
    crate::renderer::SYMBOL_START.set(0);
    assert_eq!(got.pixel(10, 10)[3], 255, "the instance's black ink reaches the cutoff");
}

/// The cutoff of a transparent Bitmap effect reads the document's colors, not those of a soft proof
/// that keeps the inks' numbers: a gray that only the proof shows darker than the cutoff is clear.
#[test]
fn a_transparent_bitmap_cutoff_ignores_the_soft_proof() {
    use vectorcraft_color::cms::{DEVICE_CMYK, ProofSetup, ProofTarget, active};
    let proof = ProofSetup { target: ProofTarget::Cmyk(DEVICE_CMYK.into()), preserve_numbers: true, ..Default::default() };
    let luma = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let gray = (30..80)
        .map(|k| Color::cmyk(0.0, 0.0, 0.0, k as f32 / 100.0))
        .find(|c| luma(c.to_rgb()) > 0.52 && luma(active().proof_color(c, &proof)) < 0.48)
        .expect("a gray the proof shows darker than the cutoff");
    let mut d = doc(ColorMode::Cmyk, None, gray, Blend::Normal, 1.0);
    let l = d.layers[0].id;
    Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.effects.push(transparent_bitmap());
    for proof in [None, Some(proof)] {
        let opts = RenderOptions { background: None, artboards: false, proof, ..Default::default() };
        let got = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &opts);
        assert_eq!(got.pixel(10, 10)[3], 0, "{gray:?}, {:?}", opts.proof);
    }
}

#[test]
fn transparent_bitmap_cutoff_is_independent_of_visible_separations() {
    use vectorcraft_color::cms::ProofSetup;

    let luma = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let light_cyan = (60..=100)
        .map(|c| Color::cmyk(c as f32 / 100.0, 0.0, 0.0, 0.0))
        .find(|c| luma(c.to_rgb()) > 0.55)
        .expect("the cyan plate makes some light source colors dark in grayscale");
    let dark_red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let neutral = RenderOptions { background: None, artboards: false, ..Default::default() };
    let image = craft_image_codecs::Image::from_raw(
        10,
        10,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [0, 0, 0, 255].repeat(100),
    )
    .unwrap();
    let png = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut frozen = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    frozen.images.insert("bitmap".into(), ImageBlob::new("image/png", png));
    let n = Node::new(
        frozen.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "bitmap".into(),
            width: 10,
            height: 10,
            xf: Affine::translate((5.0, 5.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    add(&mut frozen, n);
    for (source, alpha) in [(light_cyan, 0), (dark_red, 255), (Color::gray(1.0), 255)] {
        for placement in ["object", "fill", "group", "symbol", "nested group"] {
            let mut document = doc(ColorMode::Cmyk, None, source, Blend::Normal, 1.0);
            let layer = document.layers[0].id;
            match placement {
                "fill" => {
                    Arc::make_mut(&mut document.children_mut(Some(layer)).unwrap()[0]).appearance.items[0].effects_mut().push(transparent_bitmap())
                }
                "group" => {
                    let members = std::mem::take(document.children_mut(Some(layer)).unwrap());
                    let mut group = Node::group(document.alloc_id(), members);
                    group.appearance.effects.push(transparent_bitmap());
                    add(&mut document, group);
                }
                "nested group" => {
                    let mut art = document.children_mut(Some(layer)).unwrap().pop().unwrap();
                    Arc::make_mut(&mut art).appearance.effects.push(transparent_bitmap());
                    let mut group = Node::group(document.alloc_id(), vec![art]);
                    group.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "blur.gaussian".into(),
                        visible: true,
                        params: serde_json::json!({"radius": 0.1}),
                    });
                    add(&mut document, group);
                }
                "symbol" => {
                    let art = document.children_mut(Some(layer)).unwrap().pop().unwrap();
                    document.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bitmap source".into(), art });
                    let mut instance =
                        Node::new(document.alloc_id(), NodeKind::SymbolInstance { symbol: "Bitmap source".into(), xf: Affine::IDENTITY });
                    instance.appearance.effects.push(transparent_bitmap());
                    add(&mut document, instance);
                }
                _ => Arc::make_mut(&mut document.children_mut(Some(layer)).unwrap()[0]).appearance.effects.push(transparent_bitmap()),
            }
            let mut renderer = Renderer::new();
            let draw = |renderer: &mut Renderer, options: &RenderOptions| renderer.render(&document, 20, 20, Affine::IDENTITY, options).pixel(10, 10);
            assert_eq!(draw(&mut renderer, &neutral)[3], alpha, "{placement}: {source:?}");
            for plate in ["Cyan", "Magenta", "Yellow", "Black"] {
                for colored in [false, true, false] {
                    let options = RenderOptions {
                        proof: Some(ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() }),
                        color_single_plate: colored,
                        ..neutral.clone()
                    };
                    let pixel = draw(&mut renderer, &options);
                    assert_eq!(pixel[3], alpha, "{placement}: {source:?}, {plate}, colored={colored}: {pixel:?}");
                    if alpha == 255 {
                        let expected = Renderer::new().render(&frozen, 20, 20, Affine::IDENTITY, &options).pixel(10, 10);
                        assert!(near(pixel, expected, 2), "{placement}: {plate}, colored={colored}: {pixel:?} vs {expected:?}");
                    }
                    assert_eq!(draw(&mut renderer, &neutral)[3], alpha, "switching the proof must not leave a stale raster");
                }
            }
        }
    }
}

#[test]
fn overprinting_bitmap_fill_keeps_prepared_darkening_in_separations() {
    use vectorcraft_color::cms::ProofSetup;
    use vectorcraft_doc::AppearanceItem;

    let mut document = doc(ColorMode::Cmyk, Some(CYAN), Color::cmyk(0.0, 0.0, 0.0, 1.0), Blend::Normal, 1.0);
    let layer = document.layers[0].id;
    let top = Arc::make_mut(&mut document.children_mut(Some(layer)).unwrap()[1]);
    let AppearanceItem::Fill(fill) = &mut top.appearance.items[0] else { panic!("the rectangle has a fill") };
    fill.overprint = true;
    fill.effects.push(transparent_bitmap());
    let opts = RenderOptions {
        background: None,
        artboards: false,
        proof: Some(ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() }),
        ..Default::default()
    };
    let prepared = crate::proof::prepare(&document, &opts, &mut None);
    let original = &document.children(Some(layer)).unwrap()[1].appearance.items[0];
    let item = &prepared.children(Some(layer)).unwrap()[1].appearance.items[0];
    assert_eq!(item.paint(), original.paint(), "the Bitmap source paint is preserved");
    assert_eq!(item.blend(), Blend::Darken, "the Bitmap retains the blend prepared for its overprint");
    drop(prepared);
    let draw = |d: &Document| Renderer::new().render(d, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    let actual = draw(&document);
    let top = Arc::make_mut(&mut document.children_mut(Some(layer)).unwrap()[1]);
    let AppearanceItem::Fill(fill) = &mut top.appearance.items[0] else { panic!("the rectangle has a fill") };
    fill.overprint = false;
    fill.blend = Blend::Darken;
    let darkened = draw(&document);
    assert!(near(actual, darkened, 2), "the overprinting Bitmap must keep Darken: {actual:?} vs {darkened:?}");
}

#[test]
fn nested_bitmap_subtree_uses_overprinting_source_colors_before_the_cutoff() {
    use vectorcraft_color::cms::ProofSetup;

    for discard_white in [false, true] {
        let mut document = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        document.setup.discard_white_overprint = discard_white;
        let black = rect(&mut document, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mut white = rect(&mut document, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
        *white.appearance.items[0].overprint_mut() = true;
        let mut inner = Node::group(document.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
        inner.appearance.effects.push(transparent_bitmap());
        let mut outer = Node::group(document.alloc_id(), vec![Arc::new(inner)]);
        outer.appearance.effects.push(vectorcraft_doc::Effect {
            id: "blur.gaussian".into(),
            visible: true,
            params: serde_json::json!({"radius": 0.1}),
        });
        add(&mut document, outer);
        let opts = RenderOptions { background: None, artboards: false, overprint_preview: true, ..Default::default() };
        let draw = |opts: &RenderOptions| Renderer::new().render(&document, 20, 20, Affine::IDENTITY, opts).pixel(10, 10);
        let expected = if discard_white { 0 } else { 255 };
        assert_eq!(draw(&opts)[3], expected, "normal overprint preview, discard white={discard_white}");
        let separated = RenderOptions { proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }), ..opts };
        assert_eq!(draw(&separated)[3], expected, "Black separation, discard white={discard_white}");
    }
}

#[test]
fn transparent_bitmap_uses_overprinting_symbol_definitions_in_source_colors() {
    use vectorcraft_color::cms::ProofSetup;

    for discard_white in [false, true] {
        for nested in [false, true] {
            let mut document = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
            document.setup.discard_white_overprint = discard_white;
            let black = rect(&mut document, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
            let mut white = rect(&mut document, Rect::new(5.0, 5.0, 15.0, 15.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
            *white.appearance.items[0].overprint_mut() = true;
            let art = Arc::new(Node::group(document.alloc_id(), vec![Arc::new(black), Arc::new(white)]));
            document.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Overprint source".into(), art });
            let instance = Node::new(document.alloc_id(), NodeKind::SymbolInstance { symbol: "Overprint source".into(), xf: Affine::IDENTITY });
            let mut bitmap = if nested { Node::group(document.alloc_id(), vec![Arc::new(instance)]) } else { instance };
            bitmap.appearance.effects.push(transparent_bitmap());
            if nested {
                let mut outer = Node::group(document.alloc_id(), vec![Arc::new(bitmap)]);
                outer.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "blur.gaussian".into(),
                    visible: true,
                    params: serde_json::json!({"radius": 0.1}),
                });
                add(&mut document, outer);
            } else {
                add(&mut document, bitmap);
            }
            let opts = RenderOptions { background: None, artboards: false, overprint_preview: true, ..Default::default() };
            let draw = |opts: &RenderOptions| Renderer::new().render(&document, 20, 20, Affine::IDENTITY, opts).pixel(10, 10);
            let expected = if discard_white { 0 } else { 255 };
            assert_eq!(draw(&opts)[3], expected, "normal overprint, nested={nested}, discard white={discard_white}");
            let separated = RenderOptions { proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }), ..opts };
            assert_eq!(draw(&separated)[3], expected, "Black separation, nested={nested}, discard white={discard_white}");
        }
    }
}

#[test]
fn transparent_bitmap_preserves_white_character_overprints_in_source_colors() {
    use vectorcraft_color::cms::ProofSetup;
    use vectorcraft_doc::{CharStyle, TextObject};

    let draw = |discard_white: bool, separated: bool| {
        let mut document = Document::new_with_mode(100.0, 80.0, ColorMode::Cmyk);
        document.setup.discard_white_overprint = discard_white;
        let black = rect(&mut document, Rect::new(5.0, 5.0, 95.0, 75.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let text = TextObject::point(
            craft_geom::Point::new(20.0, 60.0),
            "H",
            CharStyle { size: 50.0, fill: Paint::solid(Color::WHITE), overprint_fill: true, ..Default::default() },
        );
        let white = Node::new(document.alloc_id(), NodeKind::Text(Box::new(text)));
        let mut group = Node::group(document.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
        group.appearance.effects.push(transparent_bitmap());
        add(&mut document, group);
        let opts = RenderOptions {
            background: None,
            artboards: false,
            overprint_preview: true,
            proof: separated.then(|| ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }),
            ..Default::default()
        };
        let raster = Renderer::new().render(&document, 100, 80, Affine::IDENTITY, &opts);
        (10..70).flat_map(|y| (10..90).map(move |x| (x, y))).filter(|&(x, y)| raster.pixel(x, y)[3] == 0).count()
    };
    let overprinting = draw(false, false);
    let knocked_out = draw(true, false);
    assert_eq!(overprinting, 0, "white overprinting characters leave the black Bitmap intact");
    assert!(knocked_out > 100, "the white characters cut out the Bitmap when their overprint is discarded");
    assert_eq!(draw(false, true), overprinting, "Black separation keeps overprinting characters' source coverage");
    assert_eq!(draw(true, true), knocked_out, "Black separation also keeps the knockout control");
}

/// Characters that overprint in see-through art leave the ink below as solid as it is, in Overprint
/// Preview and on the plate of that ink. With the previews off, and for characters that knock out,
/// the ink below them gets lighter. The same renderer draws each view in turn.
#[test]
fn overprinting_characters_in_see_through_art_keep_the_ink_below() {
    use vectorcraft_color::cms::ProofSetup;
    use vectorcraft_doc::{CharStyle, NodeId, Symbol, TextObject};

    let document = |holder: &str, stroke: bool, overprint: bool| {
        let mut d = Document::new_with_mode(100.0, 80.0, ColorMode::Cmyk);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 80.0), CYAN);
        add(&mut d, below);
        let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let style = if stroke {
            CharStyle { size: 50.0, fill: Paint::None, stroke: yellow, stroke_width: 4.0, overprint_stroke: overprint, ..Default::default() }
        } else {
            CharStyle { size: 50.0, fill: yellow, overprint_fill: overprint, ..Default::default() }
        };
        let text = TextObject::point(craft_geom::Point::new(20.0, 60.0), "H", style);
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        if holder == "a symbol" {
            n.id = NodeId(0);
            d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(n) });
            n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
        }
        let groups = match holder {
            "a group" => 1,
            "a nested group" => 2,
            _ => 0,
        };
        for _ in 0..groups {
            n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        }
        n.opacity = 0.5;
        add(&mut d, n);
        d
    };
    let plain = RenderOptions { background: Some([255; 4]), artboards: false, ..Default::default() };
    let overprint = RenderOptions { overprint_preview: true, ..plain.clone() };
    let cyan = ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let separated = RenderOptions { proof: Some(cyan), ..overprint.clone() };
    for holder in ["the type", "a group", "a nested group", "a symbol"] {
        for stroke in [false, true] {
            let lighter = |renderer: &mut Renderer, d: &Document, opts: &RenderOptions| {
                let image = renderer.render(d, 100, 80, Affine::IDENTITY, opts);
                let solid = u16::from(image.pixel(2, 2)[0]);
                (0..80).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| u16::from(image.pixel(x, y)[0]) > solid + 40).count()
            };
            let (over, out) = (document(holder, stroke, true), document(holder, stroke, false));
            let mut renderer = Renderer::new();
            for (view, opts) in [("Overprint Preview", &overprint), ("the cyan plate", &separated)] {
                let case = format!("{holder}, stroke {stroke}, {view}");
                assert!(lighter(&mut renderer, &over, &plain) > 100, "{case}: the preview is off");
                assert_eq!(lighter(&mut renderer, &over, opts), 0, "{case}: the cyan stays solid");
                assert!(lighter(&mut renderer, &out, opts) > 100, "{case}: characters that knock out");
            }
        }
    }
}

#[test]
fn darkness_shadow_uses_the_finished_transparent_bitmap_coverage() {
    let options = RenderOptions { background: None, artboards: false, ..Default::default() };
    let (light, dark) = (Color::rgb(0.75, 0.75, 0.75), Color::rgb(0.25, 0.25, 0.25));
    // Also with a Transform effect between the two that moves the finished Bitmap by 5 pt.
    for (source, alpha, moved) in [(light, 0, false), (dark, 255, false), (light, 0, true), (dark, 255, true)] {
        let mut document = Document::new_with_mode(100.0, 50.0, ColorMode::Rgb);
        let mut art = rect(&mut document, Rect::new(10.0, 10.0, 30.0, 30.0), source);
        art.appearance.effects.push(transparent_bitmap());
        if moved {
            art.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                visible: true,
                params: serde_json::json!({"moveH": 5}),
            });
        }
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            visible: true,
            params: serde_json::json!({"shade":"darkness", "darkness":60, "x":40, "y":0, "blur":0, "opacity":100, "mode":"normal"}),
        });
        add(&mut document, art);
        let raster = Renderer::new().render(&document, 100, 50, Affine::IDENTITY, &options);
        assert_eq!(raster.pixel(20, 20)[3], alpha, "Bitmap coverage for {source:?}, moved: {moved}");
        assert_eq!(raster.pixel(60, 20)[3], alpha, "Darkness must use the finished Bitmap alpha for {source:?}, moved: {moved}");
    }
}

/// A midpoint moved between two amounts of black draws as a stop of half the black there does.
#[test]
fn a_moved_midpoint_between_blacks_draws_black_ink_alone() {
    let k = |k| Color::cmyk(0.0, 0.0, 0.0, k);
    let draw = |kind, dither, stops: Vec<GradientStop>| {
        let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        let mut g = Gradient::new(kind, stops);
        g.dither = dither;
        let mut n = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::WHITE);
        n.appearance = vectorcraft_doc::Shared::new(Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0));
        add(&mut d, n);
        Renderer::new().render_region(&d, d.artboards[0].rect, 1.0, true).pixels
    };
    for (kind, dither) in [(GradientKind::Linear, false), (GradientKind::Linear, true), (GradientKind::Diamond, false)] {
        for (a, b) in [(k(0.0), k(1.0)), (Color::gray(0.0), Color::gray(1.0))] {
            let ends = |midpoint| [GradientStop { midpoint, ..GradientStop::new(0.0, a) }, GradientStop::new(1.0, b)];
            let [first, last] = ends(0.5);
            let want = draw(kind, dither, vec![first, GradientStop::new(0.25, k(0.5)), last]);
            assert!(draw(kind, dither, ends(0.25).to_vec()) == want, "{kind:?}, dither {dither}, {a:?} to {b:?}");
        }
    }
}

#[test]
fn opacity_mixes_inks() {
    let got = centre(&doc(ColorMode::Cmyk, None, CYAN, Blend::Normal, 0.5));
    assert!(near(got, shown([0.5, 0.0, 0.0, 0.0]), 2), "{got:?}");
}

#[test]
fn black_blends_on_its_own_plane() {
    let k = |k| Color::cmyk(0.0, 0.0, 0.0, k);
    // Multiply adds black ink: K50 over K50 leaves 25% of the paper.
    let got = centre(&doc(ColorMode::Cmyk, Some(k(0.5)), k(0.5), Blend::Multiply, 1.0));
    assert!(near(got, shown([0.0, 0.0, 0.0, 0.75]), 2), "{got:?}");
    // Luminosity takes the source's black, Color keeps the backdrop's.
    let got = centre(&doc(ColorMode::Cmyk, Some(CYAN), k(0.6), Blend::Luminosity, 1.0));
    assert!(near(got, shown([0.0, 0.0, 0.0, 0.6]), 3), "{got:?}");
    // (Over a backdrop of black ink alone the C, M, Y plane is paper: its luminance takes the
    // source's colour out.)
    let got = centre(&doc(ColorMode::Cmyk, Some(k(0.5)), CYAN, Blend::Color, 1.0));
    assert!(near(got, shown([0.0, 0.0, 0.0, 0.5]), 2), "{got:?}");
}

#[test]
fn rgb_documents_keep_screen_colours() {
    let rgb = |c: &Color| {
        let [r, g, b] = c.to_rgb();
        Color::rgb(r, g, b)
    };
    // RGB documents multiply screen colours.
    let got = centre(&doc(ColorMode::Rgb, Some(rgb(&MAGENTA)), rgb(&CYAN), Blend::Multiply, 1.0));
    let (c, m) = (CYAN.to_rgb(), MAGENTA.to_rgb());
    let want = [0, 1, 2].map(|i| (c[i] * m[i] * 255.0).round() as u8);
    assert!(near(got, [want[0], want[1], want[2], 255], 1), "{got:?} ≠ {want:?}");
    assert!(!Renderer::blends_in_cmyk(&doc(ColorMode::Rgb, None, CYAN, Blend::Normal, 0.5), &RenderOptions::default()));
}

/// A CMYK document is drawn by ink planes with or without transparency (#1503, #1978): a Gray
/// fill, an RGB fill and a gradient show the same pixels whether a translucent object elsewhere
/// on the page, or a translucent symbol placed nowhere, is there or not.
#[test]
fn unrelated_transparency_leaves_cmyk_colours_as_they_are() {
    let mut d = Document::new_with_mode(40.0, 10.0, ColorMode::Cmyk);
    let grey = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::gray(0.9));
    add(&mut d, grey);
    let red = rect(&mut d, Rect::new(10.0, 0.0, 20.0, 10.0), Color::rgb(1.0, 0.0, 0.0));
    add(&mut d, red);
    let stops = vec![GradientStop::new(0.0, Color::rgb(0.0, 0.8, 0.2)), GradientStop::new(1.0, Color::gray(0.6))];
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::basic(ramp, Paint::None, 0.0));
    add(&mut d, n);
    assert!(Renderer::blends_in_cmyk(&d, &RenderOptions::default()), "an opaque CMYK document is drawn by ink planes");
    let pixels = |d: &Document| {
        let r = Renderer::new().render_region(d, d.artboards[0].rect, 1.0, true);
        [(5, 5), (15, 5), (25, 5)].map(|(x, y)| r.pixel(x, y))
    };
    let opaque = pixels(&d);
    // The Gray fill shows as its black ink.
    assert!(near(opaque[0], shown([0.0, 0.0, 0.0, 0.9]), 2), "{:?}", opaque[0]);
    let mut veiled = d.clone();
    let mut veil = rect(&mut veiled, Rect::new(32.0, 2.0, 38.0, 8.0), CYAN);
    veil.opacity = 0.5;
    add(&mut veiled, veil);
    assert_eq!(pixels(&veiled), opaque, "a translucent object beside them");
    let mut symbol = d.clone();
    let mut art = rect(&mut symbol, Rect::new(0.0, 0.0, 5.0, 5.0), CYAN);
    art.blend = Blend::Multiply;
    symbol.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    assert_eq!(pixels(&symbol), opaque, "a symbol with a blend mode, placed nowhere");
    // Outline view and Separations Preview still paint without the ink planes.
    let outline = RenderOptions { outline: true, ..Default::default() };
    assert!(!Renderer::blends_in_cmyk(&d, &outline));
}

/// A node's thumbnail (Layers, Links, Symbols) shows a CMYK document's colors as the page does,
/// through the ink planes: a Gray fill and an RGB fill, in bytes and in words. In Outline view
/// neither draws through the planes.
#[test]
fn thumbnails_show_colors_as_the_page_does() {
    let mut d = Document::new_with_mode(20.0, 10.0, ColorMode::Cmyk);
    let grey = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::gray(0.9));
    add(&mut d, grey);
    let red = rect(&mut d, Rect::new(10.0, 0.0, 20.0, 10.0), Color::rgb(1.0, 0.0, 0.0));
    add(&mut d, red);
    let page = Renderer::new().render_region(&d, d.artboards[0].rect, 1.0, true);
    let thumbnail = |n: &Node, opts: &RenderOptions| {
        let mut r = Renderer::new();
        let bytes = r.render_node_thumbnail_with(&d, n, 20, None, opts).unwrap();
        let words = r.render_node_thumbnail_words_with(&d, n, 20, None, opts).unwrap();
        assert!(bytemuck::cast_slice::<u32, u8>(&words.pixels) == bytes.pixels.as_slice(), "both pixel layouts draw the same");
        bytes.pixel(10, 10)
    };
    let nodes = d.layers[0].children().unwrap().to_vec();
    for (n, at) in nodes.iter().zip([(5, 5), (15, 5)]) {
        let got = thumbnail(n, &RenderOptions::default());
        assert!(near(got, page.pixel(at.0, at.1), 1), "{got:?} vs the page's {:?}", page.pixel(at.0, at.1));
        // A node render through the page's view draws the same pixel.
        let drawn = Renderer::new().render_node(&d, n, 20, 10, Affine::IDENTITY).unwrap().pixel(at.0, at.1);
        assert!(near(drawn, page.pixel(at.0, at.1), 1), "{drawn:?} vs the page's {:?}", page.pixel(at.0, at.1));
    }
    // Screen colors draw the Gray fill darker than its black ink shows; Outline view draws no fill.
    assert!(!near(page.pixel(5, 5), Color::gray(0.9).to_rgba8(1.0), 2));
    let outline = RenderOptions { outline: true, ..Default::default() };
    assert_eq!(thumbnail(&nodes[0], &outline)[3], 0, "an outline thumbnail leaves the fill's inside empty");
}

/// A translucent node's thumbnail on white paper takes the paper on its ink planes, as the page
/// does, so its color matches the page, supersampled too; the margin keeps the paper's exact color.
#[test]
fn a_translucent_thumbnail_takes_its_paper_as_the_page_does() {
    let d = doc(ColorMode::Cmyk, None, Color::gray(0.9), Blend::Normal, 0.5);
    let top = d.layers[0].children().unwrap()[0].clone();
    let page = centre(&d);
    let supersampled = RenderOptions { supersample: true, ..Default::default() };
    for opts in [RenderOptions::default(), supersampled] {
        let mut r = Renderer::new();
        let thumb = r.render_node_thumbnail_with(&d, &top, 20, Some([255; 4]), &opts).unwrap();
        assert!(near(thumb.pixel(10, 10), page, 1), "{:?} vs the page's {page:?}", thumb.pixel(10, 10));
        assert_eq!(thumb.pixel(0, 0), [255; 4], "the margin shows the paper's exact color");
        let words = r.render_node_thumbnail_words_with(&d, &top, 20, Some([255; 4]), &opts).unwrap();
        assert!(bytemuck::cast_slice::<u32, u8>(&words.pixels) == thumb.pixels.as_slice(), "both pixel layouts draw the same");
    }
}

/// A 200 × 150 pt CMYK page drawn by ink planes: a Gray background, translucent ellipses in each
/// blend mode, an object with an opacity mask, one with a drop shadow, a gradient with a
/// translucent stop, an overprinting fill and objects across the page's edges.
fn busy_page() -> Document {
    let mut d = Document::new_with_mode(200.0, 150.0, ColorMode::Cmyk);
    let back = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 150.0), Color::gray(0.3));
    add(&mut d, back);
    for i in 0..240 {
        let (x, y) = ((i * 37 % 200) as f64, (i * 53 % 150) as f64);
        let c = Color::cmyk((i % 5) as f32 / 4.0, (i % 7) as f32 / 6.0, (i % 3) as f32 / 2.0, (i % 4) as f32 / 8.0);
        let mut n = Node::path(
            d.alloc_id(),
            shapes::ellipse(Rect::new(x - 9.0, y - 6.0, x + 9.0, y + 6.0)),
            Appearance::basic(Paint::solid(c), Paint::solid(MAGENTA), 0.6),
        );
        (n.blend, n.opacity) = (Blend::ALL[i % Blend::ALL.len()], 0.4 + (i % 6) as f32 / 10.0);
        add(&mut d, n);
    }
    let mut masked = rect(&mut d, Rect::new(20.0, 20.0, 90.0, 70.0), CYAN);
    let mask = Node::path(
        d.alloc_id(),
        shapes::ellipse(Rect::new(30.0, 25.0, 80.0, 65.0)),
        Appearance::basic(Paint::solid(Color::gray(0.4)), Paint::None, 0.0),
    );
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    add(&mut d, masked);
    let mut shadowed = rect(&mut d, Rect::new(110.0, 20.0, 170.0, 60.0), Color::cmyk(0.0, 0.2, 0.9, 0.0));
    let shadow = serde_json::json!({"x": 6.0, "y": 6.0, "blur": 4.0, "opacity": 75.0, "mode": "multiply"});
    shadowed.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
    add(&mut d, shadowed);
    let stops = vec![GradientStop::new(0.0, CYAN), GradientStop { opacity: 0.3, ..GradientStop::new(1.0, MAGENTA) }];
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 90.0, 120.0, 130.0)), Appearance::basic(ramp, Paint::None, 0.0));
    add(&mut d, n);
    let mut over = rect(&mut d, Rect::new(100.0, 80.0, 160.0, 120.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
    if let Some(AppearanceItem::Fill(f)) = over.appearance.items.first_mut() {
        f.overprint = true;
    }
    add(&mut d, over);
    for r in [Rect::new(-15.0, -10.0, 25.0, 20.0), Rect::new(180.0, 130.0, 230.0, 170.0), Rect::new(-30.0, 60.0, 260.0, 75.0)] {
        let mut n = rect(&mut d, r, Color::cmyk(0.7, 0.0, 0.3, 0.1));
        n.opacity = 0.7;
        add(&mut d, n);
    }
    d
}

/// The renderer's threads each compose a band of a frame's two ink planes, and the frame has the
/// pixels that one thread composes, with and without a background.
#[test]
fn ink_planes_compose_on_the_renderer_threads() {
    let d = busy_page();
    let canvas = RenderOptions { background: Some([224, 224, 224, 255]), artboards: true, overprint_preview: true, ..Default::default() };
    for opts in [RenderOptions::default(), canvas] {
        let frame = |threads: u16| {
            let mut r = Renderer::new();
            r.threads = threads;
            let pixels = r.render(&d, 1200, 900, Affine::scale(6.0), &opts).pixels;
            (pixels, r.stats.ink_threads)
        };
        let (one, threads) = frame(0);
        assert_eq!(threads, 1);
        for n in [3, 8] {
            let (pixels, threads) = frame(n);
            assert_eq!(threads, usize::from(n), "composed on {threads} threads, not {n}");
            assert!(pixels == one, "{n} threads changed pixels");
        }
        // A renderer for pictures composes a small frame on the calling thread.
        for (w, h, scale, threads) in [(800, 600, 4.0, (0, 1)), (1200, 900, 6.0, (3, 3))] {
            let mut r = Renderer::for_pictures();
            r.threads = 3;
            r.render(&d, w, h, Affine::scale(scale), &opts);
            assert_eq!((r.stats.threads, r.stats.ink_threads), threads, "{w} × {h}");
        }
    }
}

#[test]
fn opacity_masks_take_screen_luminance() {
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let mut n = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), CYAN);
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    add(&mut d, n);
    let [r, g, b] = CYAN.to_rgb();
    let cover = MASK_LUM[0] * r + MASK_LUM[1] * g + MASK_LUM[2] * b;
    let got = centre(&d);
    assert!(near(got, shown([0.0, 0.0, 0.0, cover]), 3), "{got:?} ≠ K{cover}");
}

#[test]
fn placed_images_are_separated_not_blackened() {
    let mut d = doc(ColorMode::Cmyk, None, CYAN, Blend::Normal, 0.5);
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let n = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "red".into(),
            width: 4,
            height: 4,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    add(&mut d, n);
    let got = Renderer::new().render_region(&d, d.artboards[0].rect, 1.0, true).pixel(1, 1);
    let cms = vectorcraft_color::cms::active();
    let [r, g, b] = cms.cmyk_to_srgb(cms.srgb_to_cmyk([1.0, 0.0, 0.0], cms.settings().intent), false).map(|v| (v * 255.0).round() as u8);
    assert!(near(got, [r, g, b, 255], 4), "{got:?} ≠ {:?}", [r, g, b]);
}

/// Appearance of Black's Rich Black (`rich_black`, #394): pure CMYK black (black ink alone at
/// 100%) shows as RGB black, painted with Normal and with Multiply; a rich black, a black tint and placed images show as they do without it.
#[test]
fn rich_black_shows_black_ink_alone_as_rgb_black() {
    let k = |k| Color::cmyk(0.0, 0.0, 0.0, k);
    let centre_with = |d: &Document, rich_black| {
        let opts = RenderOptions { background: Some([255; 4]), skip_templates: true, rich_black, ..Default::default() };
        Renderer::new().render_region_with(d, d.artboards[0].rect, 1.0, &opts).pixel(10, 10)
    };
    for blend in [Blend::Normal, Blend::Multiply] {
        let black = doc(ColorMode::Cmyk, None, k(1.0), blend, 1.0);
        let accurate = centre_with(&black, false);
        assert!(near(accurate, shown([0.0, 0.0, 0.0, 1.0]), 1) && accurate[0] > 10, "{blend:?}: accurate {accurate:?}");
        assert_eq!(centre_with(&black, true), [0, 0, 0, 255], "{blend:?}: rich");
        for c in [Color::cmyk(0.6, 0.4, 0.4, 1.0), k(0.5)] {
            let d = doc(ColorMode::Cmyk, None, c, blend, 1.0);
            assert_eq!(centre_with(&d, true), centre_with(&d, false), "{blend:?}: {c:?}");
        }
    }
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let img = image::RgbaImage::from_pixel(20, 20, image::Rgba([255, 0, 0, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let im = ImageObject { key: "red".into(), width: 20, height: 20, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    add(&mut d, n);
    assert_eq!(centre_with(&d, true), centre_with(&d, false), "an image shows as it is");
}

/// An overprinting stroke in the colour of the fill under it shows no darker band in Overprint
/// Preview: the same ink printed over itself is that ink (#2415). Multiply would square the colour.
#[test]
fn overprint_of_the_same_colour_shows_no_darker_band() {
    for (mode, c) in [(ColorMode::Rgb, Color::rgb(0.0, 0.55, 0.29)), (ColorMode::Cmyk, Color::cmyk(0.85, 0.0, 1.0, 0.0))] {
        let mut d = Document::new_with_mode(40.0, 40.0, mode);
        let mut n =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::basic(Paint::solid(c), Paint::solid(c), 8.0));
        for it in &mut n.appearance.items {
            *it.overprint_mut() = true;
        }
        add(&mut d, n);
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), overprint_preview: true, ..Default::default() };
        let r = Renderer::new().render_region_with(&d, d.artboards[0].rect, 1.0, &opts);
        // (20, 20) is fill only; (12, 20) lies in the stroke's inner half, over the fill.
        assert!(near(r.pixel(12, 20), r.pixel(20, 20), 2), "{mode:?}: {:?} vs {:?}", r.pixel(12, 20), r.pixel(20, 20));
    }
}

/// Translucent overprinting white text must darken the actual backdrop, whether its ink is
/// in the characters' fill or stroke. The same paint without overprint lightens the backdrop.
#[test]
fn translucent_character_paints_overprint_the_backdrop() {
    use vectorcraft_doc::{CharStyle, TextObject};
    for stroke in [false, true] {
        let mut d = Document::new_with_mode(100.0, 80.0, ColorMode::Cmyk);
        d.setup.discard_white_overprint = false;
        let black = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 80.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        add(&mut d, black);
        let opts = RenderOptions { background: None, artboards: false, overprint_preview: true, ..Default::default() };
        let render = |doc: &Document| Renderer::new().render(doc, 100, 80, Affine::IDENTITY, &opts);
        let before = render(&d);
        let white = Paint::solid(Color::WHITE);
        let style = if stroke {
            CharStyle {
                size: 50.0,
                fill: Paint::None,
                stroke: white,
                stroke_width: 4.0,
                stroke_opacity: 0.5,
                overprint_stroke: true,
                ..Default::default()
            }
        } else {
            CharStyle { size: 50.0, fill: white, fill_opacity: 0.5, overprint_fill: true, ..Default::default() }
        };
        let text = TextObject::point(craft_geom::Point::new(20.0, 60.0), "H", style);
        let id = d.alloc_id();
        add(&mut d, Node::new(id, NodeKind::Text(Box::new(text))));
        let printed = render(&d);
        let lightened = |image: &crate::Rendered| {
            (10..70)
                .flat_map(|y| (10..90).map(move |x| (x, y)))
                .filter(|&(x, y)| image.pixel(x, y)[0] > before.pixel(x, y)[0].saturating_add(10))
                .count()
        };
        assert_eq!(lightened(&printed), 0, "overprinting white must not lighten black");
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
        t.runs[0].style.overprint_fill = false;
        t.runs[0].style.overprint_stroke = false;
        assert!(lightened(&render(&d)) > 20, "knockout text must lighten black");
    }
}

/// Every pass must expand the same symbols, including the last instance that fits and the
/// first that does not. Start near the production limit without allocating millions of nodes.
#[test]
fn ink_passes_give_symbols_independent_budgets() {
    for rich_black in [false, true] {
        let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        let art = rect(&mut d, Rect::new(0.0, 0.0, 8.0, 8.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Black".into(), art: Arc::new(art) });
        for x in [0.0, 10.0] {
            let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Black".into(), xf: Affine::translate((x, 0.0)) });
            add(&mut d, n);
        }
        crate::renderer::SYMBOL_START.set(vectorcraft_doc::MAX_SYMBOL_NODES - 1);
        let got = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &RenderOptions { rich_black, ..Default::default() });
        crate::renderer::SYMBOL_START.set(0);
        let want = if rich_black { [0, 0, 0, 255] } else { shown([0.0, 0.0, 0.0, 1.0]) };
        assert!(near(got.pixel(4, 4), want, 1), "last fitting instance: {:?} vs {want:?}", got.pixel(4, 4));
        assert_eq!(got.pixel(14, 4), [0; 4], "over-budget instance is skipped on every plane");
    }
}

fn black_image(d: &mut Document) -> Node {
    let inks = vectorcraft_doc::cmyk::Inks::new(20, 20, [0, 0, 0, 255].repeat(400)).unwrap();
    d.images.insert("black".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "black".into(),
            width: 20,
            height: 20,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    )
}

/// Opaque bitmap black hides vector black eligibility; cleared white leaves it visible.
#[test]
fn rich_black_uses_transparent_bitmap_alpha_for_vector_coverage() {
    let mut d = Document::new_with_mode(40.0, 20.0, ColorMode::Cmyk);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    add(&mut d, below);
    let dark = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(1.0, 1.0, 0.0, 0.0));
    let white = rect(&mut d, Rect::new(20.0, 0.0, 40.0, 20.0), Color::WHITE);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(dark), Arc::new(white)]);
    group.appearance.effects.push(vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap"}),
        visible: true,
    });
    add(&mut d, group);
    let opts = RenderOptions { rich_black: true, image_mips: true, ..Default::default() };
    let off = RenderOptions { rich_black: false, ..opts.clone() };
    let mut r = Renderer::new();
    let accurate = r.render(&d, 40, 20, Affine::IDENTITY, &off);
    let rich = r.render(&d, 40, 20, Affine::IDENTITY, &opts);
    assert!(accurate.pixel(10, 10)[..3].iter().any(|c| *c > 0), "bitmap black has a profile color");
    assert_eq!(rich.pixel(10, 10), accurate.pixel(10, 10), "bitmap black hides vector eligibility");
    assert_eq!(rich.pixel(30, 10), [0, 0, 0, 255], "cleared white leaves the underlying vector black eligible");
}

/// Black vector ink that the bitmap cutoff clears does not count as vector black over the image
/// below it.
#[test]
fn rich_black_ignores_vector_black_a_transparent_bitmap_clears() {
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let below = black_image(&mut d);
    add(&mut d, below);
    // 48% white over black ink: a light gray, with more vector black in it than white.
    let black = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut white = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
    white.opacity = 0.48;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
    group.appearance.effects.push(transparent_bitmap());
    add(&mut d, group);
    let opts = RenderOptions { rich_black: true, image_mips: true, ..Default::default() };
    let off = RenderOptions { rich_black: false, ..opts.clone() };
    let accurate = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &off).pixel(10, 10);
    assert!(near(accurate, shown([0.0, 0.0, 0.0, 1.0]), 1) && accurate[0] > 0, "the bitmap is clear over the image: {accurate:?}");
    assert_eq!(Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10), accurate, "the image's black keeps its profile color");
}

#[test]
fn rich_black_preserves_native_image_black_and_visible_vector_coverage() {
    for (image_on_top, opacity, clipped, blend) in [
        (true, 1.0, false, Blend::Normal),
        (false, 1.0, false, Blend::Normal),
        (true, 0.5, false, Blend::Normal),
        (true, 1.0, true, Blend::Normal),
        (false, 1.0, false, Blend::Multiply),
        (false, 1.0, false, Blend::Screen),
    ] {
        let mut d = Document::new_with_mode(40.0, 20.0, ColorMode::Cmyk);
        let mut image = black_image(&mut d);
        image.opacity = opacity;
        if clipped {
            let clip = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 20.0), Color::WHITE);
            image = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true });
        }
        let mut vector = rect(&mut d, Rect::new(10.0, 0.0, 30.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        vector.blend = blend;
        let nodes = if image_on_top { [vector, image] } else { [image, vector] };
        for n in nodes {
            add(&mut d, n);
        }
        let opts = RenderOptions { rich_black: true, image_mips: true, ..Default::default() };
        let off = RenderOptions { rich_black: false, ..opts.clone() };
        let mut r = Renderer::new();
        let accurate = r.render(&d, 40, 20, Affine::IDENTITY, &off);
        let rich = r.render(&d, 40, 20, Affine::IDENTITY, &opts);
        assert_eq!(rich.pixel(5, 10), accurate.pixel(5, 10), "image alone");
        assert_eq!(rich.pixel(25, 10), [0, 0, 0, 255], "vector alone");
        let weight = if clipped {
            0.0
        } else if image_on_top {
            opacity
        } else if blend == Blend::Screen {
            1.0
        } else {
            0.0
        };
        let mut want = accurate.pixel(15, 10);
        for c in &mut want[..3] {
            *c = (f32::from(*c) * weight).round() as u8;
        }
        assert!(near(rich.pixel(15, 10), want, 2), "{image_on_top} {opacity} {clipped} {blend:?}: {:?} vs {want:?}", rich.pixel(15, 10));
        // Reusing image and geometry caches after a fractional pan must match a fresh frame.
        let view = Affine::translate((0.25, 0.5));
        let panned = r.render(&d, 40, 20, view, &opts);
        let fresh = Renderer::new().render(&d, 40, 20, view, &opts);
        assert_eq!(panned.pixels, fresh.pixels, "cached pan");
        assert_eq!(r.render(&d, 40, 20, Affine::IDENTITY, &off).pixels, accurate.pixels, "toggle off");
    }
}

#[test]
fn final_node_previews_show_the_same_inks_as_the_canvas() {
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        for (color, rich_black) in [(Color::gray(0.9), false), (Color::gray(1.0), true), (Color::cmyk(0.0, 0.0, 0.0, 1.0), true)] {
            let mut d = Document::new_with_mode(20.0, 20.0, mode);
            let n = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), color);
            let id = n.id;
            add(&mut d, n);
            let opts = RenderOptions { rich_black, ..Default::default() };
            let mut r = Renderer::new();
            let canvas = r.render(&d, 20, 20, Affine::IDENTITY, &opts);
            if rich_black {
                assert_eq!(canvas.pixel(10, 10), [0, 0, 0, 255], "pure black vector ink");
            }
            let thumbnail = r.render_thumbnail_with(&d, id, 20, &opts).unwrap();
            assert_eq!(thumbnail.pixel(10, 10), canvas.pixel(10, 10), "{mode:?} {color:?}");
            let n = d.node(id).unwrap();
            let node = r.render_node_with(&d, &Arc::new(n.clone()), 20, 20, Affine::IDENTITY, &opts).unwrap();
            assert_eq!(node.pixels, canvas.pixels, "node preview");
            let background = RenderOptions { background: Some([20, 40, 80, 255]), ..opts.clone() };
            assert_eq!(
                r.render_node_with(&d, &Arc::new(n.clone()), 20, 20, Affine::IDENTITY, &background).unwrap().pixels,
                node.pixels,
                "node previews ignore canvas backgrounds"
            );
            let words = r.render_node_thumbnail_words_with(&d, n, 20, None, &opts).unwrap();
            assert_eq!(bytemuck::cast_slice::<u32, u8>(&words.pixels), thumbnail.pixels);
            assert!(r.render_thumbnail(&d, NodeId(u64::MAX), 20).is_none(), "missing node");
            let empty = Node::new(d.alloc_id(), NodeKind::Group { children: vec![], clip: false });
            assert!(r.render_node_thumbnail(&d, &empty, 20, None).is_none(), "no artwork bounds");
        }
    }
}

#[test]
fn rich_black_coverage_stays_with_its_pixels_across_composition_bands() {
    let mut d = Document::new_with_mode(40.0, 20.0, ColorMode::Cmyk);
    let image = black_image(&mut d);
    add(&mut d, image);
    let vector = rect(&mut d, Rect::new(20.0, 0.0, 40.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    add(&mut d, vector);
    let opts = RenderOptions { rich_black: true, ..Default::default() };
    let render = |threads| {
        let mut r = Renderer::new();
        r.threads = threads;
        let image = r.render(&d, 1200, 600, Affine::scale(30.0), &opts);
        (image, r.stats.ink_threads)
    };
    let (single, _) = render(0);
    let (parallel, used) = render(3);
    assert!(used > 1, "the coverage spans multiple composition bands");
    assert!(parallel.pixels == single.pixels, "band offsets preserve source coverage");
    assert_eq!(parallel.pixel(900, 500), [0, 0, 0, 255]);
    assert!(parallel.pixel(300, 500)[0] > 0, "image black is profile-colored in later bands too");
}

#[test]
fn rich_black_keeps_raw_inks_and_preserved_proof_numbers() {
    let d = doc(ColorMode::Cmyk, None, Color::cmyk(0.0, 0.0, 0.0, 1.0), Blend::Normal, 1.0);
    let rich = RenderOptions { rich_black: true, ..Default::default() };
    let off = RenderOptions { rich_black: false, ..rich.clone() };
    let mut r = Renderer::new();
    assert_eq!(r.render_region_inks(&d, d.artboards[0].rect, 1.0, &rich), r.render_region_inks(&d, d.artboards[0].rect, 1.0, &off));
    let proof = vectorcraft_color::cms::ProofSetup {
        target: vectorcraft_color::cms::ProofTarget::WorkingCmyk,
        preserve_numbers: true,
        simulate_black: true,
        ..Default::default()
    };
    let rich = RenderOptions { proof: Some(proof), ..rich };
    let off = RenderOptions { rich_black: false, ..rich.clone() };
    assert_eq!(r.render(&d, 20, 20, Affine::IDENTITY, &rich).pixels, r.render(&d, 20, 20, Affine::IDENTITY, &off).pixels);
}

/// Rich black draws the coverage pass only for a frame with a pixel of black ink alone at 100%,
/// opaque or translucent. A frame without one is drawn as with the setting off.
#[test]
fn rich_black_draws_no_coverage_pass_without_pure_black() {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    for (color, opacity, passes) in
        [(black, 1.0, 3), (black, 0.5, 3), (Color::cmyk(0.0, 0.0, 0.0, 0.9), 1.0, 2), (Color::cmyk(0.6, 0.4, 0.4, 1.0), 1.0, 2)]
    {
        let d = doc(ColorMode::Cmyk, None, color, Blend::Normal, opacity);
        let opts = RenderOptions { rich_black: true, background: None, artboards: false, ..Default::default() };
        let before = crate::renderer::frame_draws();
        let rich = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &opts);
        assert_eq!(crate::renderer::frame_draws() - before, passes, "{color:?} at {opacity}");
        let accurate = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &RenderOptions { rich_black: false, ..opts });
        assert_eq!(rich.pixels == accurate.pixels, passes == 2, "{color:?} at {opacity}");
        if passes == 3 {
            assert_eq!(rich.pixel(10, 10)[..3], [0, 0, 0], "{color:?} at {opacity}");
        }
        // On white paper, a thumbnail shows the art as the page does.
        let art = d.layers[0].children().unwrap()[0].clone();
        let opts = RenderOptions { rich_black: true, background: Some([255; 4]), ..Default::default() };
        let page = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10);
        let thumbnail = Renderer::new().render_node_thumbnail_with(&d, &art, 20, Some([255; 4]), &opts).unwrap().pixel(10, 10);
        assert!(near(thumbnail, page, 1), "{color:?} at {opacity}: {thumbnail:?}, the page's {page:?}");
    }
}

#[test]
fn native_black_image_thumbnails_keep_their_profile_black() {
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let n = black_image(&mut d);
    let id = n.id;
    add(&mut d, n);
    let opts = RenderOptions { rich_black: true, ..Default::default() };
    let mut r = Renderer::new();
    let canvas = r.render(&d, 20, 20, Affine::IDENTITY, &opts);
    let thumbnail = r.render_thumbnail_with(&d, id, 20, &opts).unwrap();
    assert_eq!(thumbnail.pixel(10, 10), canvas.pixel(10, 10));
    assert!(thumbnail.pixel(10, 10)[0] > 0);
}

#[test]
fn masked_group_opacity_preserves_visible_vector_black_coverage() {
    for isolated in [false, true] {
        let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        let vector = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        add(&mut d, vector);
        let image = black_image(&mut d);
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(image)], clip: false });
        group.opacity = 0.5;
        group.isolate = isolated;
        let mask = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::gray(0.5));
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        add(&mut d, group);
        let mut r = Renderer::new();
        let off = r.render(&d, 20, 20, Affine::IDENTITY, &RenderOptions::default());
        let on = r.render(&d, 20, 20, Affine::IDENTITY, &RenderOptions { rich_black: true, ..Default::default() });
        let mut want = off.pixel(10, 10);
        for channel in &mut want[..3] {
            *channel = (f32::from(*channel) * 0.25).round() as u8;
        }
        assert!(near(on.pixel(10, 10), want, 2), "isolated={isolated}: {:?} vs {want:?}", on.pixel(10, 10));
    }
}

#[test]
fn pattern_caches_keep_vector_and_image_black_coverage_separate() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    for image in [false, true] {
        let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        let tile = if image { black_image(&mut d) } else { rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)) };
        let mut pattern = PatternDef::new("Black tile", vec![Arc::new(tile)]);
        pattern.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(pattern);
        let fill = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Appearance::basic(pattern_paint("Black tile"), Paint::None, 0.0),
        );
        add(&mut d, fill);
        let mut r = Renderer::new();
        let off = r.render(&d, 20, 20, Affine::IDENTITY, &RenderOptions::default());
        let opts = RenderOptions { rich_black: true, ..Default::default() };
        let cold = r.render(&d, 20, 20, Affine::IDENTITY, &opts);
        let warm = r.render(&d, 20, 20, Affine::IDENTITY, &opts);
        assert_eq!(cold.pixels, warm.pixels, "cached coverage keeps its source");
        if image {
            assert_eq!(warm.pixel(10, 10), off.pixel(10, 10), "image tile stays profile-colored");
        } else {
            assert_eq!(warm.pixel(10, 10), [0, 0, 0, 255], "vector tile uses rich black");
            assert_ne!(warm.pixel(10, 10), off.pixel(10, 10));
        }
        d.patterns.clear();
        let missing = r.render(&d, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10);
        let fallback = Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10);
        assert_eq!(missing, fallback, "a missing resource uses its fallback after a cached frame");
        assert_ne!(missing, warm.pixel(10, 10), "a missing pattern cannot reuse the cached tile");
    }
}

/// Ink-plane thumbnails keep both effect rasters between draws and retire art no longer drawn.
/// Includes the first ink render's display conversion table setup.
#[test]
fn thumbnail_ink_passes_share_the_effect_cache_lifetime() {
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut d = doc(mode, None, Color::gray(0.9), Blend::Normal, 0.5);
        let mut child = (**d.layers[0].children().unwrap().first().unwrap()).clone();
        child.appearance.effects.push(vectorcraft_doc::Effect {
            id: "blur.gaussian".into(),
            params: serde_json::json!({"radius": 1}),
            visible: true,
        });
        let group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
        let mut r = Renderer::new();
        let draw = |r: &mut Renderer| r.render_node_thumbnail(&d, &group, 32, Some([255; 4])).unwrap().pixels;
        let cold = draw(&mut r);
        let images: Vec<_> = r.pixel_fx.values().map(|e| e.image.clone()).collect();
        assert!(!images.is_empty(), "the child has a cached effect");
        let before = crate::fx::RASTERIZED.get();
        assert_eq!(draw(&mut r), cold, "a warm thumbnail keeps its appearance");
        assert_eq!(crate::fx::RASTERIZED.get(), before, "neither plane rebuilds the child's effect");
        assert!(images.iter().all(|image| r.pixel_fx.values().any(|e| Arc::ptr_eq(image, &e.image))));
        let empty = Node::group(d.alloc_id(), Vec::new());
        let blank = r.render_node(&d, &Arc::new(empty), 32, 32, Affine::IDENTITY).unwrap();
        assert!(!blank.pixels.is_empty(), "an empty scene still returns its pixel buffer");
        assert!(blank.pixels.iter().all(|b| *b == 0), "missing art cannot reuse cached pixels");
        assert!(r.pixel_fx.is_empty(), "unused planes leave together");
    }
}

/// Empty margins preserve the requested paper in premultiplied screen bytes, at every alpha.
/// Includes the first ink render's display conversion table setup.
#[test]
fn thumbnail_margins_preserve_translucent_paper() {
    let d = doc(ColorMode::Cmyk, None, Color::gray(0.9), Blend::Normal, 0.5);
    let n = &d.layers[0].children().unwrap()[0];
    for alpha in [0, 128, 255] {
        let bg = [255, 17, 31, alpha];
        let mut expected = [0; 4];
        crate::renderer::over_background(&mut expected, bg);
        for supersample in [false, true] {
            let opts = RenderOptions { supersample, ..Default::default() };
            let mut r = Renderer::new();
            let thumb = r.render_node_thumbnail_with(&d, n, 32, Some(bg), &opts).unwrap();
            let pixels = thumb.pixels.as_chunks::<4>().0;
            assert_eq!(pixels[0], expected, "alpha={alpha}, supersample={supersample}");
            assert_ne!(pixels[16 * thumb.width as usize + 16], expected, "art still paints over the paper");
            let words = r.render_node_thumbnail_words_with(&d, n, 32, Some(bg), &opts).unwrap();
            assert_eq!(bytemuck::cast_slice::<u32, u8>(&words.pixels), thumb.pixels);
        }
    }
}

/// Retained contexts keep the profiles they resolved, even after the same registry name is replaced.
#[test]
fn retained_profile_contexts_have_distinct_render_keys() {
    if !super::in_own_process("tests::cmykblend::retained_profile_contexts_have_distinct_render_keys") {
        return;
    }
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    for (rgb, first, second, sample) in [
        (true, cms::DISPLAY_P3, cms::SRGB, Color::rgb(0.2, 0.7, 0.4)),
        (false, cms::GENERIC_CMYK, cms::FOGRA51_CMYK, Color::cmyk(0.2, 0.7, 0.1, 0.1)),
    ] {
        let name = format!("Retained render profile {rgb}");
        cms::register_icc(&cms::icc_bytes(first).unwrap(), Some(name.clone())).unwrap();
        let mut settings = ColorSettings::default();
        if rgb {
            settings.rgb = name.clone();
        } else {
            settings.cmyk = name.clone();
        }
        let old = Cms::new(&settings).unwrap();
        cms::register_icc(&cms::icc_bytes(second).unwrap(), Some(name.clone())).unwrap();
        let new = Cms::new(&settings).unwrap();
        let same = Cms::new(&settings).unwrap();
        assert_eq!(old.settings(), new.settings(), "the contexts have the same registered names and options");
        assert_ne!(old.display_rgb(&sample), new.display_rgb(&sample), "the retained profile still converts with its original data");
        assert_ne!(crate::color_settings_key(&old), crate::color_settings_key(&new), "different resolved profiles cannot share a picture");
        assert_eq!(crate::color_settings_key(&new), crate::color_settings_key(&same), "equivalent contexts reuse a key");
        assert!(cms::unregister_icc(&name));
    }
}

/// Region coverage distinguishes vector black from image inks and stays empty when the screen
/// does not use the rich-black pass, including a mask view and a non-CMYK document.
#[test]
fn region_black_coverage_follows_the_screen_pass() {
    let mut d = Document::new_with_mode(40.0, 20.0, ColorMode::Cmyk);
    let image = black_image(&mut d);
    add(&mut d, image);
    let mut vector = rect(&mut d, Rect::new(20.0, 0.0, 40.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mask = rect(&mut d, Rect::new(20.0, 0.0, 40.0, 20.0), Color::WHITE);
    vector.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let id = vector.id;
    add(&mut d, vector);
    let region = d.artboards[0].rect;
    let on = RenderOptions { rich_black: true, ..Default::default() };
    let mut r = Renderer::new();
    let coverage = r.render_region_black_coverage(&d, region, 1.0, &on);
    assert_eq!(coverage.len(), 40 * 20);
    assert_eq!(coverage[10 * 40 + 10], 0, "native image inks have no vector eligibility");
    assert!(coverage[10 * 40 + 30] > 0, "vector black has coverage");
    for opts in [RenderOptions::default(), RenderOptions { mask_view: Some(id), ..on.clone() }] {
        let before = crate::renderer::frame_draws();
        let skipped = r.render_region_black_coverage(&d, region, 1.0, &opts);
        if !opts.rich_black {
            assert_eq!(crate::renderer::frame_draws(), before, "disabled coverage needs no scene draws");
        }
        assert!(!skipped.is_empty());
        assert_eq!(skipped.len(), coverage.len());
        assert!(skipped.iter().all(|v| *v == 0), "a skipped pass has no coverage");
    }
    d.color_mode = ColorMode::Rgb;
    let rgb = r.render_region_black_coverage(&d, region, 1.0, &on);
    assert!(!rgb.is_empty());
    assert_eq!(rgb.len(), coverage.len());
    assert!(rgb.iter().all(|v| *v == 0), "RGB does not use an ink coverage pass");
}

/// A bundled sample retains exactly the existing display, ink and eligibility results, including
/// supersampling, transparent art, and views in which ink or coverage passes are skipped.
#[test]
fn region_sample_reuses_planes_without_changing_outputs() {
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut d = doc(mode, None, Color::cmyk(0.0, 0.0, 0.0, 1.0), Blend::Normal, 0.5);
        let image = black_image(&mut d);
        add(&mut d, image);
        let mut vector = rect(&mut d, Rect::new(10.0, 0.0, 20.0, 20.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mask = rect(&mut d, Rect::new(10.0, 0.0, 20.0, 20.0), Color::WHITE);
        vector.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let id = vector.id;
        add(&mut d, vector);
        let region = d.artboards[0].rect;
        for opts in [
            RenderOptions::default(),
            RenderOptions { rich_black: true, ..Default::default() },
            RenderOptions { supersample: true, ..Default::default() },
            RenderOptions { rich_black: true, supersample: true, ..Default::default() },
            RenderOptions { rich_black: true, mask_view: Some(id), ..Default::default() },
            RenderOptions { outline: true, ..Default::default() },
        ] {
            let mut r = Renderer::new();
            let before = crate::renderer::frame_draws();
            let sample = r.render_region_sample(&d, region, 1.0, &opts);
            let bundled = crate::renderer::frame_draws() - before;
            let before = crate::renderer::frame_draws();
            let display = r.render_region_with(&d, region, 1.0, &opts);
            let display_draws = crate::renderer::frame_draws() - before;
            assert_eq!(bundled, display_draws, "sampling must add no scene draws");
            assert_eq!(sample.display.pixels, display.pixels);
            if mode == ColorMode::Cmyk && !opts.outline && opts.mask_view.is_none() {
                assert_eq!(sample.inks.unwrap(), r.render_region_inks(&d, region, 1.0, &opts));
            } else {
                assert!(sample.inks.is_none());
            }
            if mode == ColorMode::Cmyk && opts.rich_black && !opts.outline && opts.mask_view.is_none() {
                assert_eq!(sample.black_coverage.unwrap(), r.render_region_black_coverage(&d, region, 1.0, &opts));
                let separate = crate::renderer::frame_draws() - before;
                assert!(bundled < separate, "bundled={bundled}, separate={separate}");
            } else {
                assert!(sample.black_coverage.is_none());
            }
        }
        let opts = RenderOptions { hidden: d.layers.iter().map(|l| l.id).collect(), rich_black: true, ..Default::default() };
        let empty = Renderer::new().render_region_sample(&d, region, 1.0, &opts);
        assert!(!empty.display.pixels.is_empty());
        assert!(empty.display.pixels.iter().all(|v| *v == 0));
        if let Some(inks) = empty.inks {
            assert_eq!(inks.len(), empty.display.pixels.len());
            assert!(inks.iter().all(|v| *v == 0));
        }
        if let Some(coverage) = empty.black_coverage {
            assert_eq!(coverage.len() * 4, empty.display.pixels.len());
            assert!(coverage.iter().all(|v| *v == 0));
        }
    }
}

/// The public ink conversion agrees byte for byte with a rendered solid ink at off-grid values.
#[test]
fn display_inks_matches_canvas_between_table_nodes() {
    let values = (0..=255).map(|k| [0.0, 0.0, 0.0, k as f32]).chain([[37.0, 123.0, 9.0, 71.0]]);
    for values in values {
        let inks = values.map(|v| v / 255.0);
        let d = doc(ColorMode::Cmyk, Some(Color::cmyk(inks[0], inks[1], inks[2], inks[3])), Color::WHITE, Blend::Normal, 0.0);
        let expected = display_inks(inks).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        assert_eq!(&centre(&d)[..3], &expected);
    }
}

#[test]
fn transparent_bitmap_pattern_source_preserves_white_overprint() {
    use vectorcraft_color::cms::ProofSetup;
    use vectorcraft_doc::AppearanceItem;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    for discard_white in [false, true] {
        let mut document = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
        document.setup.discard_white_overprint = discard_white;
        let area = Rect::new(0.0, 0.0, 20.0, 20.0);
        let black = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let mut white = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 0.0));
        *white.appearance.items[0].overprint_mut() = true;
        let mut pattern = PatternDef::new("Overprint tile", vec![Arc::new(black), Arc::new(white)]);
        pattern.tile = area;
        document.patterns.push(pattern);
        let mut owner =
            Node::path(document.alloc_id(), shapes::rectangle(area), Appearance::basic(pattern_paint("Overprint tile"), Paint::None, 0.0));
        let AppearanceItem::Fill(fill) = &mut owner.appearance.items[0] else { panic!("pattern fill") };
        fill.effects.push(transparent_bitmap());
        add(&mut document, owner);
        let opts = RenderOptions {
            background: None,
            artboards: false,
            overprint_preview: true,
            proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }),
            ..Default::default()
        };
        let mut renderer = Renderer::new();
        let ordinary = RenderOptions { proof: None, ..opts.clone() };
        for options in [&ordinary, &opts, &ordinary] {
            let actual = renderer.render(&document, 20, 20, Affine::IDENTITY, options).pixel(10, 10);
            assert_eq!(actual[3], if discard_white { 0 } else { 255 }, "pattern Bitmap, discard white={discard_white}");
        }
    }
}

#[test]
fn separation_masks_keep_original_overprinting_symbol_luminance() {
    use vectorcraft_color::cms::ProofSetup;

    let mut document = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    document.setup.discard_white_overprint = false;
    let area = Rect::new(0.0, 0.0, 20.0, 20.0);
    let black = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut white = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    *white.appearance.items[0].overprint_mut() = true;
    let art = Arc::new(Node::group(document.alloc_id(), vec![Arc::new(black), Arc::new(white)]));
    document.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mask source".into(), art });
    let mask = Node::new(document.alloc_id(), NodeKind::SymbolInstance { symbol: "Mask source".into(), xf: Affine::IDENTITY });
    let mut owner = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    owner.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    add(&mut document, owner);
    let opts = RenderOptions { artboards: false, background: None, ..Default::default() };
    let mut renderer = Renderer::new();
    let expected = renderer.render(&document, 20, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    assert_eq!(expected[3], 255, "white mask makes its owner opaque");
    let separated = RenderOptions { proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }), ..opts };
    assert_eq!(renderer.render(&document, 20, 20, Affine::IDENTITY, &separated).pixel(10, 10)[3], expected[3]);
}

#[test]
fn separation_keeps_original_mask_luminance_inside_a_bitmap() {
    use vectorcraft_color::cms::ProofSetup;
    let mut document = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    document.setup.discard_white_overprint = false;
    let area = Rect::new(0.0, 0.0, 20.0, 20.0);
    let black = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let mut white = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    *white.appearance.items[0].overprint_mut() = true;
    let art = Arc::new(Node::group(document.alloc_id(), vec![Arc::new(black), Arc::new(white)]));
    document.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bitmap mask".into(), art });
    let mask = Node::new(document.alloc_id(), NodeKind::SymbolInstance { symbol: "Bitmap mask".into(), xf: Affine::IDENTITY });
    let mut owner = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    owner.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let group = Node::group(document.alloc_id(), vec![Arc::new(owner)]);
    let group_id = group.id;
    add(&mut document, group);
    let options = RenderOptions {
        background: None,
        artboards: false,
        proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }),
        ..Default::default()
    };
    let mut renderer = Renderer::new();
    let before = renderer.render(&document, 20, 20, Affine::IDENTITY, &options).pixel(10, 10);
    assert_eq!(before[3], 255, "the original white mask is opaque");
    document.node_mut(group_id).unwrap().appearance.effects.push(transparent_bitmap());
    let bitmap = renderer.render(&document, 20, 20, Affine::IDENTITY, &options).pixel(10, 10);
    assert_eq!(bitmap[3], before[3], "the white mask remains opaque inside the Bitmap");
}

#[test]
fn pattern_text_overprint_cache_follows_discard_white_setting() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{CharStyle, TextObject};
    let mut document = Document::new_with_mode(100.0, 80.0, ColorMode::Cmyk);
    let area = Rect::new(0.0, 0.0, 100.0, 80.0);
    let black = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let text = TextObject::point(
        craft_geom::Point::new(20.0, 60.0),
        "H",
        CharStyle { size: 50.0, fill: Paint::solid(Color::WHITE), overprint_fill: true, ..Default::default() },
    );
    let white = Node::new(document.alloc_id(), NodeKind::Text(Box::new(text)));
    let mut pattern = PatternDef::new("Overprinting type", vec![Arc::new(black), Arc::new(white)]);
    pattern.tile = area;
    document.patterns.push(pattern);
    let owner = Node::path(document.alloc_id(), shapes::rectangle(area), Appearance::basic(pattern_paint("Overprinting type"), Paint::None, 0.0));
    add(&mut document, owner);
    let options = RenderOptions { background: None, artboards: false, overprint_preview: true, ..Default::default() };
    let mut renderer = Renderer::new();
    let light = |renderer: &mut Renderer, document: &Document| {
        let image = renderer.render(document, 100, 80, Affine::IDENTITY, &options);
        (10..70).flat_map(|y| (10..90).map(move |x| (x, y))).filter(|&(x, y)| image.pixel(x, y)[0] > 180).count()
    };
    document.setup.discard_white_overprint = false;
    let honored = light(&mut renderer, &document);
    assert_eq!(honored, 0, "white overprinting type leaves the black tile visible");
    document.setup.discard_white_overprint = true;
    assert!(light(&mut renderer, &document) > 100, "the cached tile must redraw with white knockout type");
    document.setup.discard_white_overprint = false;
    assert_eq!(light(&mut renderer, &document), honored);
}

#[test]
fn pattern_inline_mask_cache_matches_each_proof_mode() {
    use vectorcraft_color::cms::ProofSetup;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{CharStyle, TextObject};
    let mut document = Document::new_with_mode(100.0, 80.0, ColorMode::Cmyk);
    document.setup.discard_white_overprint = false;
    let area = Rect::new(0.0, 0.0, 100.0, 80.0);
    let black = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let text = TextObject::point(
        craft_geom::Point::new(20.0, 60.0),
        "H",
        CharStyle { size: 50.0, fill: Paint::solid(Color::WHITE), overprint_fill: true, ..Default::default() },
    );
    let white = Node::new(document.alloc_id(), NodeKind::Text(Box::new(text)));
    let mask = Node::group(document.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
    let mut art = rect(&mut document, area, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let mut pattern = PatternDef::new("Masked type", vec![Arc::new(art)]);
    pattern.tile = area;
    document.patterns.push(pattern);
    let mut owner = Node::path(document.alloc_id(), shapes::rectangle(area), Appearance::basic(pattern_paint("Masked type"), Paint::None, 0.0));
    let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut owner.appearance.items[0] else { panic!("pattern fill") };
    fill.effects.push(transparent_bitmap());
    add(&mut document, owner);
    let overprint = RenderOptions { background: None, artboards: false, overprint_preview: true, ..Default::default() };
    let separate = RenderOptions {
        background: None,
        artboards: false,
        overprint_preview: true,
        proof: Some(ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() }),
        ..Default::default()
    };
    let draw = |renderer: &mut Renderer, options: &RenderOptions| renderer.render(&document, 100, 80, Affine::IDENTITY, options).pixels;
    // Tile caches are thread local and survive creating a new Renderer.
    // Isolate the reference renders and each switch order on separate threads.
    let fresh = |options| std::thread::scope(|scope| scope.spawn(|| draw(&mut Renderer::new(), options)).join().unwrap());
    let expected_overprint = fresh(&overprint);
    let expected_separate = fresh(&separate);
    assert!(expected_overprint != expected_separate, "the mask coverage differs between proof modes");
    for (first, expected_first, second, expected_second) in
        [(&overprint, &expected_overprint, &separate, &expected_separate), (&separate, &expected_separate, &overprint, &expected_overprint)]
    {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let mut renderer = Renderer::new();
                    assert!(draw(&mut renderer, first) == *expected_first, "fresh mode");
                    assert!(draw(&mut renderer, second) == *expected_second, "switched mode must use its own tile");
                })
                .join()
                .unwrap()
        });
    }
}
