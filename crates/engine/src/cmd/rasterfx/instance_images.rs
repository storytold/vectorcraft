//! The images of raster effects that equal placements of a symbol share. The art of a symbol instance
//! with raster effects is prepared for that instance alone ([`super::placed_symbol`]). It is prepared
//! near the origin, at the same part of a pixel of the document's raster grid as the instance, and
//! then moved to its place, so equal instances whole pixels apart are drawn from the same numbers and
//! have the same pixels. Art whose pixels can depend on more than that is prepared where it is, for
//! every instance.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeExtras, NodeId, NodeKind};

use super::report::FlattenReport;
use super::{LeftOut, RasterFx, effects};

/// The most raster effects whose images are kept.
const MAX_ENTRIES: usize = 256;

/// The places near the origin are whole numbers of these, in points: more than the rounding of an
/// instance's place within [`MAX_COORD`], and far less than a pixel.
const STEP: f64 = 1.0 / (1u64 << 30) as f64;

/// Instances farther from the origin than this, in points, are prepared where they are.
const MAX_COORD: f64 = 1_048_576.0;

/// What the images of an instance are made from.
struct Key {
    /// The instance near the origin, without its id and its name.
    look: Node,
    context: Context,
    cms: Arc<Cms>,
}

/// What the report says of the place of the instance that changes how its art is prepared.
#[derive(Clone, Copy, PartialEq)]
struct Context {
    knocked_out: bool,
    keeps_live: bool,
    separates: bool,
}

impl Key {
    fn matches(&self, other: &Self) -> bool {
        self.context == other.context && Arc::ptr_eq(&self.cms, &other.cms) && self.look == other.look
    }
}

/// The instance whose art is being prepared near the origin.
struct Placement {
    key: Arc<Key>,
    /// How far its art moves from there to its place.
    shift: Vec2,
    /// How many of its raster effects have had their images looked up. Equal instances make theirs in
    /// the same order.
    asked: usize,
}

/// One of the raster effects of an instance.
struct Slot {
    key: Arc<Key>,
    index: usize,
}

/// The images made last for symbol instances.
#[derive(Default)]
pub(super) struct InstanceImages {
    current: Option<Placement>,
    saved: VecDeque<(Slot, Vec<Node>)>,
    /// Whether the art of each symbol looked at draws the same wherever it is placed on the grid.
    symbols: HashMap<String, bool>,
}

impl InstanceImages {
    /// `None` for an instance whose images are made for it alone.
    fn placement(&mut self, d: &Document, n: &Node, context: Context) -> Option<Placement> {
        // A limit on what is rendered or copied counts every instance.
        if effects::render_allowance::is_active() || vectorcraft_doc::live::copy_room_limited() {
            return None;
        }
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let at = xf.translation();
        let near = [at.x, at.y].iter().all(|v| v.abs() <= MAX_COORD);
        if !near || !instance_moves_whole(n) || !self.symbol_moves_whole(d, symbol) {
            return None;
        }
        let pixel = 72.0 / d.raster_effects_ppi;
        let home = Vec2::new(part_of_pixel(at.x, pixel)?, part_of_pixel(at.y, pixel)?);
        let mut look = n.clone();
        (look.id, look.name) = (NodeId(0), None);
        look.kind = NodeKind::SymbolInstance { symbol: symbol.clone(), xf: xf.with_translation(home) };
        let key = Key { look, context, cms: cms::active() };
        let known = self.saved.iter().rev().map(|(slot, _)| &slot.key).find(|known| known.matches(&key));
        let key = known.cloned().unwrap_or_else(|| Arc::new(key));
        Some(Placement { key, shift: at - home, asked: 0 })
    }

    fn symbol_moves_whole(&mut self, d: &Document, name: &str) -> bool {
        if let Some(known) = self.symbols.get(name) {
            return *known;
        }
        // A symbol that shows itself finds this.
        self.symbols.insert(name.to_owned(), false);
        let art = d.symbols.iter().find(|s| s.name == name).map(|s| &s.art);
        let moves = d.symbol_nine_slice(name).is_none() && art.is_some_and(|art| self.art_moves_whole(d, art));
        self.symbols.insert(name.to_owned(), moves);
        moves
    }

    /// Does `n`, in the art of a symbol, draw the same pixels at any whole number of pixels from its
    /// place? Only for paths in one color each, alone or in groups and other symbols, with the raster
    /// effects of [`effects_move_whole`]. Type, images, brushes, gradients, patterns and opacity masks
    /// can read a file, the page or another resource.
    fn art_moves_whole(&mut self, d: &Document, n: &Node) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => instance_moves_whole(n) && self.symbol_moves_whole(d, symbol),
            NodeKind::Path { .. } => looks_move_whole(n),
            NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } => {
                looks_move_whole(n) && children.iter().all(|child| self.art_moves_whole(d, child))
            }
            _ => false,
        }
    }

    /// The next raster effect of the instance being prepared, when equal instances share its images.
    fn next_slot(&mut self) -> Option<Slot> {
        let current = self.current.as_mut()?;
        let index = current.asked;
        current.asked += 1;
        Some(Slot { key: current.key.clone(), index })
    }

    fn get(&self, slot: &Slot) -> Option<&[Node]> {
        let same = |kept: &Slot| kept.index == slot.index && Arc::ptr_eq(&kept.key, &slot.key);
        self.saved.iter().rev().find(|(kept, _)| same(kept)).map(|(_, images)| &images[..])
    }

    /// Keep `images` in place of the oldest ones past [`MAX_ENTRIES`].
    fn keep(&mut self, slot: Slot, images: Vec<Node>) {
        if self.saved.len() >= MAX_ENTRIES {
            self.saved.pop_front();
        }
        self.saved.push_back((slot, images));
    }
}

/// How far `v` is past a line of a grid whose lines are `pixel` apart, in whole [`STEP`]s. A place
/// that rounding puts just before a line is on it.
fn part_of_pixel(v: f64, pixel: f64) -> Option<f64> {
    if !(pixel.is_finite() && pixel > 0.0) {
        return None;
    }
    let part = v - (v / pixel).floor() * pixel;
    Some(if pixel - part <= STEP { 0.0 } else { (part / STEP).round() * STEP })
}

/// Symbol instance `n` as the group [`super::placed_symbol`] makes of it, with its raster effects as
/// images that equal instances can share. `None` for other objects.
pub(super) fn prepared(d: &mut Document, n: &Node, report: &mut FlattenReport) -> Option<Node> {
    let context = Context { knocked_out: report.knocked_out, keeps_live: report.keeps_live, separates: !report.spot_plates.is_empty() };
    let placement = report.instance_images.placement(d, n, context);
    let near_origin = placement.as_ref().map(|placement| Node { kind: placement.key.look.kind.clone(), ..n.clone() });
    let shift = placement.as_ref().map_or(Vec2::ZERO, |placement| placement.shift);
    let g = super::placed_symbol(d, near_origin.as_ref().unwrap_or(n), report.clips)?;
    let around = std::mem::replace(&mut report.instance_images.current, placement);
    let mut made = report.in_instance(n.id, |report| super::walk(d, &g, report)).unwrap_or(g);
    report.instance_images.current = around;
    if shift != Vec2::ZERO {
        made.transform(Affine::translate(shift), false);
    }
    Some(made)
}

/// The images that `make` gives of a raster effect, or copies with ids of their own of those kept of
/// an equal instance. Images that a warning counts are not kept.
pub(super) fn shared(
    d: &mut Document,
    report: &mut FlattenReport,
    make: impl FnOnce(&mut Document, &mut FlattenReport) -> Option<Vec<Node>>,
) -> Option<Vec<Node>> {
    let Some(slot) = report.instance_images.next_slot() else { return make(d, report) };
    if let Some(images) = report.instance_images.get(&slot) {
        return Some(images.iter().map(|image| d.reid(image)).collect());
    }
    let warnings = || {
        let drawn = (vectorcraft_render::decode_failures(), vectorcraft_render::rasterize_band_fallbacks(), super::uncut_strokes());
        (drawn, super::contour_counts(), LeftOut::so_far())
    };
    let before = warnings();
    let (images, lobes) = effects::stroke::with_lobe_fallback(|| make(d, report));
    let images = images?;
    let settled = !lobes && before == warnings() && !vectorcraft_doc::cancel::is_cancelled() && Arc::ptr_eq(&slot.key.cms, &cms::active());
    if settled {
        report.instance_images.keep(slot, images.clone());
    }
    Some(images)
}

/// Do the appearance and the rarely set parts of instance `n` draw the same pixels at any whole number
/// of pixels from its place?
fn instance_moves_whole(n: &Node) -> bool {
    let e = n.extras();
    let overrides = e.symbol_overrides.iter().flat_map(|o| [&o.fill, &o.stroke]).flatten();
    let stains = [&e.repeater_color, &e.plate_repeater_color, &e.plate_stain].into_iter().flatten().map(|paint| &**paint);
    let plates = [&e.plate_override_strokes, &e.plate_override_fills].into_iter().flatten().flat_map(|paints| paints.iter().flatten());
    if !overrides.chain(stains).chain(plates).all(one_color) || !appearance_moves_whole(n) {
        return false;
    }
    // Those were looked at above, and the numbers beside them hold no place.
    let mut rest = e.clone();
    rest.symbol_overrides.clear();
    (rest.repeater_color, rest.plate_repeater_color, rest.plate_stain) = (None, None, None);
    (rest.plate_override_strokes, rest.plate_override_fills) = (None, None);
    (rest.art_stroke_scale, rest.image_marks) = (None, None);
    rest == NodeExtras::default()
}

fn looks_move_whole(n: &Node) -> bool {
    n.extras() == &NodeExtras::default() && appearance_moves_whole(n)
}

fn appearance_moves_whole(n: &Node) -> bool {
    let plain = |item: &AppearanceItem| match item {
        AppearanceItem::Fill(fill) => fill.plate_source.as_deref().is_none_or(one_color) && fill.mesh_inks.is_none() && fill.mesh_source.is_none(),
        AppearanceItem::Stroke(stroke) => {
            stroke.plate_source.as_deref().is_none_or(one_color) && stroke.brush.is_none() && stroke.brush_placement.is_none()
        }
    };
    let items = &n.appearance.items;
    effects_move_whole(&n.appearance.effects) && items.iter().all(|item| one_color(item.paint()) && plain(item) && effects_move_whole(item.effects()))
}

fn one_color(paint: &Paint) -> bool {
    matches!(paint, Paint::None | Paint::Solid { .. })
}

/// Are the visible ones of `effects` shadows, glows, feathers, Gaussian Blurs and Rasterize? Geometry
/// effects can take random numbers from the id of their object, and other pixel effects can lay their
/// texture on the page.
fn effects_move_whole(effects: &[Effect]) -> bool {
    effects.iter().filter(|effect| effect.visible).all(|effect| {
        matches!(
            &effects::raster_effects(std::slice::from_ref(effect))[..],
            [RasterFx::DropShadow { .. }
                | RasterFx::OuterGlow { .. }
                | RasterFx::InnerGlow { .. }
                | RasterFx::Feather { .. }
                | RasterFx::GaussianBlur { .. }
                | RasterFx::Rasterize(_)]
        )
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use craft_geom::{Rect, shapes};
    use serde_json::{Value, json};
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{Appearance, ColorMode, Symbol, SymbolOverride};

    use super::super::{below_only, flatten_raster_effects, image_keys, placed_symbol, raster_image};
    use super::*;

    const BLUR: &str = "blur.gaussian";
    const SHADOW: &str = "stylize.dropShadow";

    fn effect(id: &str, params: Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    fn red() -> Paint {
        Paint::solid(Color::rgb(1.0, 0.0, 0.0))
    }

    /// A document of `mode` with the symbol "S", a 12 pt square in `paint` with `member` as its effect.
    fn doc(mode: ColorMode, paint: Paint, member: Option<Effect>) -> Document {
        let mut d = Document::new(300.0, 200.0);
        d.color_mode = mode;
        let mut square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 12.0)), Appearance::basic(paint, Paint::None, 0.0));
        square.appearance.effects.extend(member);
        let art = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        d.symbols.push(Symbol { dynamic: true, name: "S".into(), art: Arc::new(art) });
        d
    }

    fn instance(d: &mut Document, xf: Affine, own: &Effect) -> Node {
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        n.appearance.effects.push(own.clone());
        n
    }

    fn put(d: &mut Document, instances: Vec<Node>) {
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = instances.into_iter().map(Arc::new).collect();
    }

    /// The images that `art` shows in `d`: their pixels and places.
    fn images(d: &Document, art: &Node) -> Vec<(Vec<u8>, [f64; 6])> {
        let mut found = vec![];
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                found.push((d.image_blob(im).unwrap().bytes.to_vec(), im.xf.as_coeffs()));
            }
        });
        found
    }

    fn member(d: &Document, at: usize) -> &Node {
        &d.layers[0].children().unwrap()[at]
    }

    /// Whether two images hold the same pixels at the same place.
    fn same((pixels, place): &(Vec<u8>, [f64; 6]), (other, other_place): &(Vec<u8>, [f64; 6])) -> bool {
        let off = place.iter().zip(other_place).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        pixels == other && off < 1e-9
    }

    /// Two equal instances a whole number of pixels apart show the same images. They have the pixels and
    /// the places of the image that is rendered of each instance where it is.
    #[test]
    fn equal_instances_share_the_images_rendered_where_they_are() {
        let blur = || effect(BLUR, json!({"radius": 3}));
        let shadow = || effect(SHADOW, json!({"mode": "multiply", "x": 2, "y": 3, "blur": 2, "opacity": 75}));
        let rasterize = || effect(effects::RASTERIZE, json!({"useDocumentResolution": false, "resolution": 144}));
        // An instance's shadow over a blurred member has an image of each.
        let cases = [
            (shadow(), Some(blur()), 2),
            (blur(), None, 1),
            (rasterize(), Some(shadow()), 1),
            (effect("stylize.outerGlow", json!({"blur": 4})), None, 1),
            (effect("stylize.feather", json!({"radius": 2})), None, 1),
        ];
        for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
            for (own, inner, made) in cases.clone() {
                let what = format!("{mode:?} {}", own.id);
                let mut d = doc(mode, red(), inner);
                let placed = [(20.0, 30.0), (95.0, 70.0)].map(|at| instance(&mut d, Affine::translate(at), &own));
                put(&mut d, placed.to_vec());
                let flat = flatten_raster_effects(&d).unwrap();
                let [first, second] = [0, 1].map(|at| image_keys(member(&flat, at)));
                assert!(first.len() >= made && first == second, "{what}: {first:?} {second:?}");
                for (at, n) in placed.iter().enumerate() {
                    let shared = images(&flat, member(&flat, at));
                    let whole = placed_symbol(&d, n, true).unwrap();
                    let mut out = d.clone();
                    let alone = raster_image(&mut out, &whole, below_only(&whole), false).unwrap();
                    let alone = images(&out, &alone);
                    let found = alone.iter().filter(|image| shared.iter().any(|kept| same(kept, image))).count();
                    assert!(found > 0 && found == alone.len(), "{what} {at}: {found} of {}", alone.len());
                }
            }
        }
    }

    /// Places that rounding moves off the raster grid, or that lie between its lines, share images when
    /// they are whole pixels apart, and an instance gets the same pixels without the other one.
    #[test]
    fn rounded_places_whole_pixels_apart_share_images() {
        let shadow = effect(SHADOW, json!({"x": 2, "y": 3, "blur": 2}));
        let blur = effect(BLUR, json!({"radius": 3}));
        for (ppi, places) in [(72.0, [(20.1, 30.3), (95.1, 70.3)]), (300.0, [(20.0, 30.0), (92.0, 66.0)]), (300.0, [(0.24, 0.72), (30.0, 60.0)])] {
            let mut d = doc(ColorMode::Rgb, red(), Some(blur.clone()));
            d.raster_effects_ppi = ppi;
            let placed = places.map(|at| instance(&mut d, Affine::translate(at), &shadow));
            put(&mut d, placed.to_vec());
            let flat = flatten_raster_effects(&d).unwrap();
            let [first, second] = [0, 1].map(|at| image_keys(member(&flat, at)));
            assert!(first.len() == 2 && first == second, "{ppi} {places:?}: {first:?} {second:?}");
            let shared = images(&flat, member(&flat, 1));
            put(&mut d, vec![placed[1].clone()]);
            let flat = flatten_raster_effects(&d).unwrap();
            let alone = images(&flat, member(&flat, 0));
            let equal = shared.iter().zip(&alone).filter(|(kept, image)| same(kept, image)).count();
            assert_eq!((equal, shared.len(), alone.len()), (2, 2, 2), "{ppi} {places:?}");
        }
    }

    /// An instance that differs in anything its pixels can show gets images of its own.
    #[test]
    fn instances_that_differ_have_images_of_their_own() {
        type Change = fn(&mut Node);
        let shadow = effect(SHADOW, json!({"x": 2, "y": 3, "blur": 2}));
        let blur = effect(BLUR, json!({"radius": 3}));
        let changes: [(&str, f64, Change); _] = [
            ("part of a pixel", 72.0, |n| n.kind = NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((95.5, 70.0)) }),
            ("part of a pixel at 100 ppi", 100.0, |_| {}),
            ("a reflection", 72.0, |n| {
                let xf = Affine::translate((95.0, 70.0)) * Affine::FLIP_X;
                n.kind = NodeKind::SymbolInstance { symbol: "S".into(), xf };
            }),
            ("a stain", 72.0, |n| n.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).items),
            ("an override", 72.0, |n| {
                let fill = Some(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
                n.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], fill, ..Default::default() });
            }),
            ("an effect option", 72.0, |n| n.appearance.effects[0].params = json!({"x": 2, "y": 3, "blur": 4})),
            ("a blend mode of the shadow", 72.0, |n| n.appearance.effects[0].params["mode"] = json!("screen")),
        ];
        for (what, ppi, change) in changes {
            let mut d = doc(ColorMode::Rgb, red(), Some(blur.clone()));
            d.raster_effects_ppi = ppi;
            let first = instance(&mut d, Affine::translate((20.0, 30.0)), &shadow);
            let mut second = instance(&mut d, Affine::translate((95.0, 70.0)), &shadow);
            change(&mut second);
            put(&mut d, vec![first, second]);
            let flat = flatten_raster_effects(&d).unwrap();
            let [first, second]: [BTreeSet<String>; 2] = [0, 1].map(|at| image_keys(member(&flat, at)));
            assert!(first.len() == 2 && !second.is_empty(), "{what}: {first:?} {second:?}");
            assert!(first.is_disjoint(&second), "{what}: {first:?} {second:?}");
        }
    }

    /// Art whose pixels can depend on the page, on a file or on ids is rendered for each instance.
    #[test]
    fn art_that_can_differ_by_place_is_rendered_again() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let feather = effect("stylize.feather", json!({"radius": 2}));
        let cases = [
            ("one color", red(), Some(feather), true),
            ("gradient", gradient, None, false),
            ("pattern", pattern, None, false),
            ("random geometry", red(), Some(effect("distort.roughen", json!({}))), false),
            ("texture", red(), Some(effect("texture.grain", json!({}))), false),
        ];
        for (what, paint, inner, shares) in cases {
            let d = doc(ColorMode::Rgb, paint, inner);
            assert_eq!(InstanceImages::default().symbol_moves_whole(&d, "S"), shares, "{what}");
        }
        let mut d = doc(ColorMode::Rgb, red(), None);
        let own = effect(SHADOW, json!({}));
        let nested = instance(&mut d, Affine::IDENTITY, &own);
        d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(nested) });
        assert!(InstanceImages::default().symbol_moves_whole(&d, "Outer"));
        let mut itself = instance(&mut d, Affine::IDENTITY, &own);
        itself.kind = NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::IDENTITY };
        d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(itself) });
        assert!(!InstanceImages::default().symbol_moves_whole(&d, "Loop"));
        assert!(!InstanceImages::default().symbol_moves_whole(&d, "Missing"));
    }

    /// Images past the limit on their number take the place of the oldest ones.
    #[test]
    fn the_oldest_images_go_past_the_limit() {
        let mut d = doc(ColorMode::Rgb, red(), None);
        let n = instance(&mut d, Affine::translate((20.0, 30.0)), &effect(SHADOW, json!({})));
        let mut kept = InstanceImages::default();
        let context = Context { knocked_out: false, keeps_live: false, separates: false };
        kept.current = kept.placement(&d, &n, context);
        for id in 0..=MAX_ENTRIES {
            let slot = kept.next_slot().unwrap();
            kept.keep(slot, vec![Node::group(NodeId(id as u64), vec![])]);
        }
        assert_eq!(kept.saved.len(), MAX_ENTRIES);
        // An equal instance looks its images up from the first one on.
        kept.current = kept.placement(&d, &n, context);
        let [first, second] = [(); 2].map(|()| kept.next_slot().unwrap());
        assert!(kept.get(&first).is_none());
        assert_eq!(kept.get(&second).unwrap()[0].id, NodeId(1));
    }
}
