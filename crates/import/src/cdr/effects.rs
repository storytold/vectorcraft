//! Live drop shadows as the Drop Shadow effect of the object that casts them, and transparency that
//! a picture grades as an opacity mask.

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::model::{self as cd, Object, OpacityPicture, Pixels, Raster};
use kurbo::{Affine, Point, Rect, Vec2};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color};
use vectorcraft_doc::appearance::{Appearance, AppearanceItem, FillLayer};
use vectorcraft_doc::geom::{FillRule, PathData};
use vectorcraft_doc::{Effect, Node, NodeKind};

use super::room::Room;
use super::shapes::{Builder, affine, blend};
use super::tiles::lays_tiles;

/// The shadow choice for each caster, by its address in the drawing.
pub(super) type Shadows = HashMap<*const Object, ShadowChoice>;

/// The first drawable shadow and whether any shadows were dropped.
#[derive(Default)]
pub(super) struct ShadowChoice {
    kept: Option<cd::DropShadow>,
    dropped: bool,
}

/// The gray pictures made for opacity masks, by the address of the drawing's picture and the bits of
/// the opacities at its black and its white.
pub(super) type OpacityPictures = HashMap<(usize, [u32; 2]), Arc<Raster>>;

/// One tenth of a millimeter in points, the unit of a shadow's feather.
const FEATHER_UNIT: f64 = 72.0 / 254.0;
/// The farthest a Drop Shadow effect moves its shadow along each axis, in points.
const MAX_OFFSET: f64 = 10_000.0;
/// The most a Drop Shadow effect blurs, in points.
const MAX_BLUR: f64 = 1000.0;

/// Pick the first drawable shadow for each caster.
pub(super) fn shadows(d: &cd::Drawing, shadows: &[cd::DropShadow]) -> Shadows {
    let mut out = Shadows::new();
    for shadow in shadows {
        if let Some(caster) = shadow.caster(d) {
            let choice = out.entry(std::ptr::from_ref(caster)).or_default();
            if choice.kept.is_none() && drawable_shadow(shadow) {
                choice.kept = Some(shadow.clone());
            } else {
                choice.dropped = true;
            }
        }
    }
    out
}

impl Builder {
    /// Add the first supported shadow of `o` and warn about skipped shadows. For a masked caster
    /// or one with a non-Normal blend mode, put the effect on a neutral group. The child keeps its
    /// mask and blend mode, and the shadow keeps its own blend mode. A shadow whose group the
    /// document has no room for is left out.
    pub(super) fn cast_shadows(&mut self, o: &Object, mut node: Arc<Node>, to_doc: Affine) -> Arc<Node> {
        let Some(choice) = self.shadows.get(&std::ptr::from_ref(o)) else { return node };
        self.shadows_left_out |= choice.dropped;
        let Some(shadow) = &choice.kept else { return node };
        let inks_lost = matches!(&shadow.color, cd::Color::Registration | cd::Color::Spot { .. });
        let effect = shadow_effect(shadow, to_doc);
        let grouped = node.extras().mask.is_some() || node.blend != BlendMode::Normal;
        if grouped && !self.take_room(0, 1) {
            self.shadows_left_out = true;
            return node;
        }
        self.shadow_inks_lost |= inks_lost;
        if grouped {
            let (visible, locked) = (node.visible, node.locked);
            // The group is the object in the Layers panel, so it alone is hidden or locked.
            let caster = Arc::make_mut(&mut node);
            (caster.visible, caster.locked) = (true, false);
            let mut group = Node::new(self.doc.alloc_id(), NodeKind::Group { children: vec![node], clip: false });
            (group.visible, group.locked) = (visible, locked);
            node = Arc::new(group);
        }
        Arc::make_mut(&mut node).appearance.effects.push(effect);
        node
    }

    /// The art of an opacity mask over `mask_path` that shows `picture` in the opacities it gives,
    /// repeated from its first place, which `m` maps from the shape's own space. `None` when the
    /// picture is no gray one or is past a limit.
    pub(super) fn opacity_picture_art(&mut self, picture: &OpacityPicture, mask_path: &PathData, m: Affine) -> Option<Node> {
        let xf = m * affine(&picture.matrix);
        let area: Rect = mask_path.control_bounds()?;
        // Before the pixels are made: a mask left out for its tiles takes none of their limit.
        if !lays_tiles(xf, f64::from(picture.raster.width), f64::from(picture.raster.height), area) {
            return None;
        }
        let room = Room { anchors: mask_path.anchor_count(), objects: 1 };
        if !self.take_room(room.anchors, room.objects) {
            return None;
        }
        let paint = self.graded_picture(picture, xf).and_then(|raster| self.pattern_fill(&raster, None, xf, area));
        let Some(paint) = paint else {
            self.give_back(room);
            return None;
        };
        let kind = NodeKind::Path { path: mask_path.clone(), rule: FillRule::EvenOdd, live: None, clipping: false, guide: false };
        let mut art = Node::new(self.doc.alloc_id(), kind);
        art.appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Appearance::default() }.into();
        Some(art)
    }

    /// Convert `picture` to opacity pixels once per pair of opacities, if its tile at `xf` fits.
    fn graded_picture(&mut self, picture: &OpacityPicture, xf: Affine) -> Option<Arc<Raster>> {
        let r = &picture.raster;
        let key = (Arc::as_ptr(r) as usize, [picture.black, picture.white].map(f32::to_bits));
        let made = self.opacity_pictures.get(&key);
        if !self.gray_pattern_has_room(made, xf) {
            return None;
        }
        if let Some(made) = made {
            return Some(Arc::clone(made));
        }
        let Pixels::Gray(grays) = &r.pixels else { return None };
        if !picture.black.is_finite() || !picture.white.is_finite() {
            return None;
        }
        // The pattern shows the pixels in an image. Without room for that object they are not made.
        let image = Room { anchors: 0, objects: 1 };
        if !self.take_room(image.anchors, image.objects) {
            return None;
        }
        self.give_back(image);
        self.recolored_left = self.recolored_left.checked_sub(u64::from(r.width) * u64::from(r.height))?;
        let levels: Vec<u8> = (0..=255u8).map(|gray| level(picture, gray)).collect();
        let pixels = grays.iter().filter_map(|&gray| levels.get(usize::from(gray)).copied()).collect();
        let made = Arc::new(Raster { width: r.width, height: r.height, pixels: Pixels::Gray(pixels), alpha: r.alpha.clone() });
        self.opacity_pictures.insert(key, Arc::clone(&made));
        Some(made)
    }
}

/// The opacity that `picture` gives a pixel of `gray`, as a gray from 0 clear to 255 opaque.
fn level(picture: &OpacityPicture, gray: u8) -> u8 {
    let share = f32::from(gray) / 255.0;
    let opacity = picture.black + (picture.white - picture.black) * share;
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Whether the effect can draw `s`. Page placement only translates or flips the art.
fn drawable_shadow(s: &cd::DropShadow) -> bool {
    s.perspective.is_none()
        && [s.offset.x, s.offset.y].into_iter().all(|v| v.is_finite() && v.abs() <= MAX_OFFSET)
        && f64::from(s.feather) * FEATHER_UNIT <= MAX_BLUR
        && s.opacity.is_finite()
}

/// The Drop Shadow effect of `s` on an object placed by `to_doc`.
fn shadow_effect(s: &cd::DropShadow, to_doc: Affine) -> Effect {
    let offset = to_doc.with_translation(Vec2::ZERO) * Point::new(s.offset.x, s.offset.y);
    let blur = f64::from(s.feather) * FEATHER_UNIT;
    let rounded = |v: f64| (v * 1000.0).round() / 1000.0;
    let params = json!({
        "mode": mode_name(s.blend),
        "opacity": rounded(f64::from(s.opacity.clamp(0.0, 1.0)) * 100.0),
        "x": rounded(offset.x),
        "y": rounded(offset.y),
        "blur": rounded(blur),
        "color": color(&s.color),
    });
    Effect { id: "stylize.dropShadow".into(), params, visible: !s.flags.hidden }
}

/// The color of a shadow in its own inks. An effect has no swatch, so a spot color becomes its look at
/// its tint.
fn color(c: &cd::Color) -> Color {
    match c {
        cd::Color::Rgb([r, g, b]) => Color::rgb(*r, *g, *b),
        cd::Color::Cmyk([c, m, y, k]) => Color::cmyk(*c, *m, *y, *k),
        cd::Color::Gray(k) => Color::Gray { k: *k },
        cd::Color::Registration => Color::cmyk(1.0, 1.0, 1.0, 1.0),
        cd::Color::Spot { tint, look, .. } => look.map_or(Color::BLACK, |[r, g, b]| Color::rgb(r, g, b)).tinted(tint.clamp(0.0, 1.0)),
    }
}

/// The name the Drop Shadow effect stores for blend mode `b`, such as `multiply` or `colorBurn`.
fn mode_name(b: cd::Blend) -> String {
    let mut name = format!("{:?}", blend(b));
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_lowercase();
    }
    name
}

#[cfg(test)]
mod tests {
    use craft_cdr::Limits;
    use craft_cdr::synth::{self, Bitmap, Pen, ShadowSettings, Tile, V, chunk, list};
    use serde_json::Value;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Document, Knockout, PatternDef};

    use super::super::room::tests::reads_within;
    use super::super::tiles::MAX_PATTERNS;
    use super::super::{BLEND_SHADOWS, BLENDS_APPROXIMATED, LENSES, SHADOW_INKS, SHADOWS_LEFT_OUT, SPOT_LOOKS, UNSUPPORTED_OBJECTS, import};
    use super::*;

    const MASK_TILE_SIZE: [i32; 2] = [70_556, 35_278];

    /// A drawing with front-to-back objects, links, fills, and pictures.
    fn file<const N: usize>(version: u16, links: &[[u32; N]], fills: Vec<Vec<u8>>, pictures: Vec<synth::Node>, objects: Vec<synth::Node>) -> Vec<u8> {
        let v = V(version);
        let fills = std::iter::once(v.fill(1, &synth::color(5, [0, 0, 255, 0]))).chain(fills).map(|f| chunk(b"fild", f)).collect();
        let mut doc = vec![synth::mcfg(v, 612.0, 792.0), list(b"filt", fills), list(b"bmpt", pictures)];
        if !links.is_empty() {
            doc.push(synth::link_table(links));
        }
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", objects)]);
        synth::file_of(version, vec![list(b"doc ", doc), page])
    }

    /// A filled square of 20 points numbered `number`.
    fn square(v: V, number: u32) -> synth::Node {
        let args = [(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(20.0, 20.0, 0.0))];
        synth::numbered(synth::object(v, 1, &args, None), number)
    }

    /// The objects of the layer of `doc` that holds art, bottom to top.
    fn art(doc: &Document) -> &[Arc<Node>] {
        doc.layers.iter().find_map(|l| l.children().filter(|kids| !kids.is_empty())).unwrap()
    }

    /// A live shadow becomes the effect of the object it follows, moved down for an offset below the
    /// object, and no other object gets one. A hidden shadow is a hidden effect.
    #[test]
    fn a_live_shadow_opens_as_the_effect_of_its_object() {
        for (version, layout) in [(1300, 1300), (2300, 2200)] {
            let v = V(version);
            for hidden in [false, true] {
                let mut shadow = synth::drop_shadow(v, 7, ShadowSettings::flat(layout, [6.0, -3.0]).record());
                if hidden {
                    shadow = synth::flagged(shadow, [0, 1, 0, 0x18]);
                }
                let (doc, warnings) = import(&file::<3>(version, &[], vec![], vec![], vec![square(v, 1), square(v, 2), shadow])).unwrap();
                assert_eq!(warnings, Vec::<String>::new(), "{version}");
                let [caster, front] = art(&doc) else { panic!("{:?}", art(&doc)) };
                assert_eq!(front.appearance.effects, []);
                let [effect] = caster.appearance.effects.as_slice() else { panic!("{:?}", caster.appearance.effects) };
                assert_eq!((effect.id.as_str(), effect.visible), ("stylize.dropShadow", !hidden), "{version}");
                let get = |key: &str| effect.params.get(key).and_then(Value::as_f64).unwrap();
                for (key, expected) in [("opacity", 50.0), ("x", 6.0), ("y", 3.0), ("blur", 15.0 * 72.0 / 254.0)] {
                    assert!((get(key) - expected).abs() < 0.01, "{version} {key}: {}", get(key));
                }
                assert_eq!(effect.params.get("mode"), Some(&json!("multiply")));
                assert_eq!(effect.params.get("color"), Some(&json!(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
            }
        }
    }

    /// Registration and spot shadows use process colors and warn about the conversion.
    #[test]
    fn shadow_inks_are_converted_to_process_colors() {
        let v = V(1300);
        let flat = ShadowSettings::flat(1300, [6.0, 0.0]);
        for (ink, process, expected) in [
            (synth::color(20, [0; 4]), Color::cmyk(1.0, 1.0, 1.0, 1.0), vec![SHADOW_INKS]),
            (synth::color(25, [7, 0, 100, 0]), Color::BLACK.tinted(1.0), vec![SPOT_LOOKS, SHADOW_INKS]),
        ] {
            let shadow = synth::drop_shadow(v, 7, ShadowSettings { color: ink, ..flat }.record());
            let (doc, warnings) = import(&file::<3>(1300, &[], vec![], vec![], vec![square(v, 2), shadow])).unwrap();
            assert_eq!(warnings, expected);
            let [caster] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let [effect] = caster.appearance.effects.as_slice() else { panic!("{caster:?}") };
            assert_eq!(effect.params.get("color"), Some(&json!(process)));
        }
    }

    /// A shadow that falls away from its object, and one softer or farther off than the effect
    /// draws, are left out with a warning.
    #[test]
    fn a_shadow_the_effect_cannot_draw_is_named() {
        let v = V(2300);
        let flat = ShadowSettings::flat(2200, [6.0, -3.0]);
        for (settings, expected) in [
            // The reader names the fade of such a shadow, which it does not read.
            (ShadowSettings { kind: 4, falls: (1, 30.0, 0.5), ..flat }, vec![UNSUPPORTED_OBJECTS, SHADOWS_LEFT_OUT]),
            (ShadowSettings { feather: 4000, ..flat }, vec![SHADOWS_LEFT_OUT]),
            (ShadowSettings { offset: [20_000.0, 0.0], ..flat }, vec![SHADOWS_LEFT_OUT]),
        ] {
            let objects = vec![square(v, 2), synth::drop_shadow(v, 7, settings.record())];
            let (doc, warnings) = import(&file(2300, &[[0xe0, 7, 2]], vec![], vec![], objects)).unwrap();
            assert_eq!(warnings, expected, "{settings:?}");
            let [caster] = art(&doc) else { panic!("{:?}", art(&doc)) };
            assert_eq!(caster.appearance.effects, [], "{settings:?}");
        }
    }

    /// An object keeps the first supported shadow and warns about the other.
    #[test]
    fn a_second_shadow_of_one_object_is_named() {
        let v = V(2300);
        let flat = ShadowSettings::flat(2200, [6.0, 0.0]);
        let rejected = ShadowSettings { feather: 4000, color: synth::color(20, [0; 4]), ..flat };
        for (first, x) in [(flat, 6.0), (rejected, 9.0)] {
            let second = ShadowSettings { offset: [9.0, 0.0], ..flat };
            let objects = vec![square(v, 2), synth::drop_shadow(v, 7, first.record()), synth::drop_shadow(v, 8, second.record())];
            let (doc, warnings) = import(&file(2300, &[[0xe0, 7, 2], [0xe0, 8, 2]], vec![], vec![], objects)).unwrap();
            assert_eq!(warnings, [SHADOWS_LEFT_OUT]);
            let [caster] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let offsets: Vec<_> = caster.appearance.effects.iter().map(|e| e.params.get("x").and_then(Value::as_f64)).collect();
            assert_eq!(offsets, [Some(x)]);
        }
    }

    /// A blend warns about shadows on its keys and on objects inside them.
    #[test]
    fn a_shadow_on_an_object_of_a_blend_is_named() {
        let v = V(1600);
        for nested in [false, true] {
            let shadow = synth::drop_shadow(v, 7, ShadowSettings::flat(1300, [6.0, 0.0]).record());
            let steps = synth::blend(v, 8, &[(3000, synth::BlendSettings::even(4).record())]);
            let args = [(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(20.0, 20.0, 0.0)), synth::transparency(0.0, 28)];
            let caster = synth::numbered(synth::object(v, 1, &args, None), 2);
            let (back, objects) = if nested {
                let group = synth::numbered(list(b"grp ", vec![chunk(b"flgs", vec![0, 0, 0, 0x10]), caster, shadow]), 3);
                (3, vec![square(v, 1), steps, group])
            } else {
                (2, vec![square(v, 1), steps, caster, shadow])
            };
            let bytes = file(1600, &[[0xe0, 7, 2, 0], [0x10, 8, 1, back]], vec![], vec![], objects);
            let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
            assert_eq!((read.blends.len(), read.shadows.len()), (1, 1));
            let (doc, warnings) = import(&bytes).unwrap();
            assert!(warnings.contains(&BLEND_SHADOWS.to_string()), "{warnings:?}");
            let [blend] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let NodeKind::Blend { children, spec } = &blend.kind else { panic!("{blend:?}") };
            let [back, _] = children.as_slice() else { panic!("{children:?}") };
            let wrapper = if nested { &back.children().unwrap()[0] } else { back };
            let [caster] = wrapper.children().unwrap().as_slice() else { panic!("{wrapper:?}") };
            let [effect] = wrapper.appearance.effects.as_slice() else { panic!("{wrapper:?}") };
            assert_eq!((wrapper.blend, caster.blend), (BlendMode::Normal, BlendMode::Screen));
            assert_eq!(effect.params.get("mode"), Some(&json!("multiply")));
            assert!(caster.extras().mask.is_none() && caster.appearance.effects.is_empty());
            let front_start = spec.starts[1].unwrap();
            assert_eq!(spec.starts[0], if nested { None } else { Some(front_start) });
        }
    }

    /// A shadow wrapper changes how a bitmap blends even when the effect is hidden.
    #[test]
    fn a_shadow_wrapped_bitmap_key_warns_about_blend_approximation() {
        let v = V(1600);
        let bitmap = Bitmap { model: 5, bpp: 8, width: 2, height: 1, palette: vec![], rows: vec![vec![0, 255]] };
        for hidden in [false, true] {
            let front = synth::numbered(synth::bitmap_object(v, 1, (30.0, 20.0), (50.0, 0.0), None), 1);
            let back = synth::bitmap_object_with(v, 1, (0.0, 20.0), (20.0, 0.0), None, &[synth::transparency(0.0, 28)]);
            let steps = synth::blend(v, 8, &[(3000, synth::BlendSettings::even(4).record())]);
            let mut shadow = synth::drop_shadow(v, 7, ShadowSettings::flat(1300, [6.0, 0.0]).record());
            if hidden {
                shadow = synth::flagged(shadow, [0, 1, 0, 0x18]);
            }
            let objects = vec![front, steps, synth::numbered(back, 2), shadow];
            let bytes = file(1600, &[[0xe0, 7, 2, 0], [0x10, 8, 1, 2]], vec![], vec![synth::bmp(v, 1, &bitmap, None)], objects);
            let (doc, warnings) = import(&bytes).unwrap();
            assert!(warnings.iter().any(|w| w == BLENDS_APPROXIMATED), "{warnings:?}");
            assert_eq!(warnings.iter().any(|w| w == BLEND_SHADOWS), !hidden, "{warnings:?}");
            let [blend] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let NodeKind::Blend { children, .. } = &blend.kind else { panic!("{blend:?}") };
            let [back, front] = children.as_slice() else { panic!("{children:?}") };
            let NodeKind::Group { children, clip: false } = &back.kind else { panic!("{back:?}") };
            let [bitmap] = children.as_slice() else { panic!("{children:?}") };
            assert!(matches!(bitmap.kind, NodeKind::Image(_)) && matches!(front.kind, NodeKind::Image(_)));
        }
    }

    /// A masked caster's wrapper holds the shadow, visibility, and lock.
    #[test]
    fn the_shadow_of_a_masked_object_is_outside_its_mask() {
        let shadow = synth::drop_shadow(V(1300), 7, ShadowSettings::flat(1300, [60.0, 0.0]).record());
        let caster = synth::flagged(graded_rect(), [0x10, 1, 0, 0x18]);
        let (doc, warnings) = import(&graded_file(MASK_TILE_SIZE, vec![caster, shadow])).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        let [group] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let [shape] = group.children().unwrap().as_slice() else { panic!("{group:?}") };
        assert_eq!((group.extras().mask.is_some(), group.appearance.effects.len()), (false, 1));
        assert_eq!((shape.extras().mask.is_some(), shape.appearance.effects.len()), (true, 0));
        assert_eq!((group.visible, group.locked), (false, true));
        assert_eq!((shape.visible, shape.locked), (true, false));
    }

    /// A rectangle with a picture mask grading from clear to half opaque.
    fn graded_rect() -> synth::Node {
        let v = V(1300);
        let args = [(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(20.0, 10.0, 0.0)), synth::picture_transparency(50.0, 100.0, 9, 2)];
        synth::object(v, 1, &args, Some([0.5, 0.0, 0.0, 0.5, 100.0, 50.0]))
    }

    /// A drawing with a two-pixel mask tile of the given size.
    fn graded_file(size: [i32; 2], objects: Vec<synth::Node>) -> Vec<u8> {
        let v = V(1300);
        let tile = Tile { picture: 9, size, start: [0, 0], stagger: 0, flags: 0 };
        let picture = Bitmap { model: 99, bpp: 8, width: 2, height: 1, palette: vec![], rows: vec![vec![0, 255]] };
        file::<3>(1300, &[], vec![v.bitmap_fill(2, tile)], vec![synth::bmp(v, 9, &picture, None)], objects)
    }

    /// Transparency that a picture grades opens as an opacity mask whose tile covers the shape, in
    /// the grays of the opacities.
    #[test]
    fn a_picture_that_grades_a_shape_opens_as_an_opacity_mask() {
        let (doc, warnings) = import(&graded_file(MASK_TILE_SIZE, vec![graded_rect()])).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        let [shape] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let mask = shape.extras().mask.as_ref().unwrap();
        assert!(mask.clip && !mask.invert);
        let Some(Paint::Pattern { pattern, xf }) = mask.art.appearance.fill().map(|f| f.paint.clone()) else { panic!("{:?}", mask.art) };
        let def = doc.patterns.iter().find(|p| p.name == pattern).unwrap();
        let (tile, bounds) = (xf.transform_rect_bbox(def.tile), shape.geometric_bounds().unwrap());
        for (a, b) in [(tile.x0, bounds.x0), (tile.y0, bounds.y0), (tile.x1, bounds.x1), (tile.y1, bounds.y1)] {
            assert!((a - b).abs() < 0.01, "{tile:?} {bounds:?}");
        }
        let [NodeKind::Image(image)] = def.art.iter().map(|n| &n.kind).collect::<Vec<_>>()[..] else { panic!("{:?}", def.art) };
        let blob = doc.images.get(&image.key).unwrap();
        let grays = image::load_from_memory(&blob.bytes).unwrap().to_luma8().into_raw();
        assert_eq!(grays, [0, 128]);
    }

    /// Pictures over the pixel limit leave shapes opaque. Shared pictures need one conversion.
    #[test]
    fn a_picture_past_the_pixel_limit_is_named() {
        let bytes = graded_file(MASK_TILE_SIZE, vec![graded_rect(), graded_rect()]);
        let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
        for (left, masked) in [(1, false), (2, true)] {
            let mut b = Builder::new();
            b.recolored_left = left;
            let doc = b.document(&read.drawing);
            let [first, second] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let mode = if masked { BlendMode::Multiply } else { BlendMode::Normal };
            for shape in [first, second] {
                assert_eq!((shape.extras().mask.is_some(), shape.blend), (masked, mode), "{left}");
            }
            let notes: Vec<&str> = b.notes.iter().map(|w| super::super::note(*w)).collect();
            assert_eq!(notes, if masked { vec![] } else { vec![LENSES] }, "{left}");
            assert_eq!(b.recolored_left, if masked { 0 } else { left });
        }
    }

    /// The group of a shadow and the shape and picture of a mask count: the saved document reads back
    /// with what the import took. Without room for the mask the shape opens opaque with its shadow,
    /// and without room for the group the shadow is left out.
    #[test]
    fn a_shadow_and_a_mask_take_what_their_saved_document_is_read_with() {
        let shadow = synth::drop_shadow(V(1300), 7, ShadowSettings::flat(1300, [60.0, 0.0]).record());
        let bytes = graded_file(MASK_TILE_SIZE, vec![graded_rect(), shadow]);
        let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
        // The shape has four anchors, the shape of its mask four, and the mask's picture is an object.
        for (anchors, objects, masked, effects, dropped) in [(8, 4, true, 1, false), (8, 3, true, 0, true), (7, 4, false, 1, false)] {
            let mut b = Builder::new();
            b.room = Room { anchors, objects };
            b.shadows = shadows(&read.drawing, &read.shadows);
            let doc = b.document(&read.drawing);
            let [top] = art(&doc) else { panic!("{:?}", art(&doc)) };
            let shape = top.children().map_or(top, |kids| &kids[0]);
            assert_eq!((shape.extras().mask.is_some(), top.appearance.effects.len()), (masked, effects), "{anchors} {objects}");
            assert_eq!(b.shadows_left_out, dropped, "{anchors} {objects}");
            assert!(reads_within(&doc, anchors, objects + doc.layers.len()), "{anchors} {objects}");
            if masked && !dropped {
                assert_eq!(b.room, Room { anchors: 0, objects: 0 });
                assert!(!reads_within(&doc, anchors, objects + doc.layers.len() - 1));
            }
        }
    }

    /// A tiny tile leaves its shape opaque, warns, and uses no pixels.
    #[test]
    fn a_mask_tile_that_is_too_small_uses_no_pixels() {
        let bytes = graded_file([10, 5], vec![graded_rect()]);
        let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
        assert!(read.drawing.warnings.is_empty(), "{:?}", read.drawing.warnings);
        let mut b = Builder::new();
        b.recolored_left = 2;
        let doc = b.document(&read.drawing);
        let [shape] = art(&doc) else { panic!("{:?}", art(&doc)) };
        assert!(shape.extras().mask.is_none());
        assert_eq!((shape.opacity, shape.blend), (1.0, BlendMode::Normal));
        let notes: Vec<&str> = b.notes.iter().map(|w| super::super::note(*w)).collect();
        assert_eq!(notes, [LENSES]);
        assert_eq!(b.recolored_left, 2);
    }

    /// A full pattern table preserves the pixel budget and allows pattern reuse.
    #[test]
    fn a_mask_past_the_pattern_limit_uses_no_pixels() {
        let bytes = graded_file(MASK_TILE_SIZE, vec![graded_rect()]);
        let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
        let [object] = read.drawing.pages[0].layers[0].objects.as_slice() else { panic!("{:?}", read.drawing.pages) };
        let Object::Shape(shape) = object else { panic!("{object:?}") };
        let raster = &shape.opacity_picture.as_ref().unwrap().raster;
        let mut b = Builder::new();
        b.recolored_left = 2;
        b.patterns.extend((1..=MAX_PATTERNS).map(|at| ((at, [None, None], [0, 0]), (Arc::clone(raster), None))));
        assert!(b.object(object, Affine::IDENTITY, 1).unwrap().extras().mask.is_none());
        assert_eq!(b.recolored_left, 2);
        assert!(b.patterns.remove(&(MAX_PATTERNS, [None, None], [0, 0])).is_some());
        assert!(b.object(object, Affine::IDENTITY, 1).unwrap().extras().mask.is_some());
        assert_eq!(b.patterns.len(), MAX_PATTERNS);
        assert!(b.object(object, Affine::IDENTITY, 1).unwrap().extras().mask.is_some());
        assert_eq!(b.recolored_left, 0);
    }

    /// Swatches that other fills made count toward the pattern limit before a mask's pixels are made.
    #[test]
    fn a_mask_past_the_swatches_of_other_fills_uses_no_pixels() {
        let bytes = graded_file(MASK_TILE_SIZE, vec![graded_rect()]);
        let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
        let [object] = read.drawing.pages[0].layers[0].objects.as_slice() else { panic!("{:?}", read.drawing.pages) };
        for (made, masked, left) in [(MAX_PATTERNS, false, 2), (MAX_PATTERNS - 1, true, 0)] {
            let mut b = Builder::new();
            b.recolored_left = 2;
            b.doc.patterns.extend((0..made).map(|i| PatternDef::new(&format!("V{i}"), vec![])));
            assert_eq!(b.object(object, Affine::IDENTITY, 1).unwrap().extras().mask.is_some(), masked, "{made}");
            assert_eq!(b.recolored_left, left, "{made}");
        }
    }

    /// A mask whose image has no room left as an object is left out with the limits warning before its
    /// pixels are made. The shape, the mask's path and the image are an object each.
    #[test]
    fn a_mask_without_room_for_its_image_uses_no_pixels() {
        let bytes = graded_file(MASK_TILE_SIZE, vec![graded_rect()]);
        let read = craft_cdr::read_with_effects(&bytes, Limits::default()).unwrap();
        let [object] = read.drawing.pages[0].layers[0].objects.as_slice() else { panic!("{:?}", read.drawing.pages) };
        for (objects, masked, left) in [(2, false, 2), (3, true, 0)] {
            let mut b = Builder::new();
            b.recolored_left = 2;
            b.room.objects = objects;
            assert_eq!(b.object(object, Affine::IDENTITY, 1).unwrap().extras().mask.is_some(), masked, "{objects}");
            assert_eq!((b.recolored_left, b.opacity_pictures.len()), (left, usize::from(masked)), "{objects}");
            assert_eq!(b.notes.contains(&craft_cdr::Warning::TooDeep), !masked, "{objects}");
            // The path that did not get its mask is given back.
            assert_eq!(b.room.objects, usize::from(!masked), "{objects}");
        }
    }

    /// Dropping a clip's picture transparency leaves opaque paint and no knockout.
    #[test]
    fn a_clipping_container_with_picture_transparency_opens_opaque() {
        let v = V(1300);
        let tile = Tile { picture: 9, size: [70_556, 35_278], start: [0, 0], stagger: 0, flags: 4 };
        let picture = Bitmap { model: 99, bpp: 8, width: 2, height: 1, palette: vec![], rows: vec![vec![0, 255]] };
        let color = synth::color(5, [0, 0, 255, 0]);
        let pen = Pen { line_type: 0x12, width: 2.0, cap: 0, join: 0 };
        let resources = vec![
            synth::mcfg(v, 612.0, 792.0),
            list(b"filt", vec![chunk(b"fild", v.fill(1, &color)), chunk(b"fild", v.bitmap_fill(2, tile))]),
            list(b"otlt", vec![chunk(b"outl", v.outline(1, pen, &color, &[]))]),
            list(b"bmpt", vec![synth::bmp(v, 9, &picture, None)]),
            synth::clpt(vec![(7, vec![square(v, 2)])]),
        ];
        let args = [
            (10, 1u32.to_le_bytes().to_vec()),
            (20, 1u32.to_le_bytes().to_vec()),
            (30, v.rect(40.0, 40.0, 0.0)),
            synth::picture_transparency(50.0, 100.0, 9, 2),
            synth::container(7),
        ];
        let container = synth::object(v, 1, &args, None);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", vec![container])]);
        let (doc, warnings) = import(&synth::file_of(1300, vec![list(b"doc ", resources), page])).unwrap();
        assert_eq!(warnings, [LENSES]);
        let [pair] = art(&doc) else { panic!("{:?}", art(&doc)) };
        let [outline, group] = pair.children().unwrap().as_slice() else { panic!("{pair:?}") };
        let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{group:?}") };
        let [fill, _] = children.as_slice() else { panic!("{children:?}") };
        assert!(outline.appearance.stroke().is_some() && fill.appearance.fill().is_some());
        assert_eq!((pair.knockout, group.knockout), (Knockout::Neutral, Knockout::Neutral));
        for node in [outline, fill] {
            assert_eq!((node.opacity, node.blend), (1.0, BlendMode::Normal));
            assert!(node.extras().mask.is_none());
        }
    }
}
