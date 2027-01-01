//! The art that keeps its fade in a flattened image with Anti-alias off: raster effects, images with
//! partly transparent pixels and images with an image as their opacity mask, also in the tiles of
//! patterns.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, PatternDef};

use super::apply::{MAX_STEP_NODES, any_drawn_member, masked_by_image, stored_items};
use super::{AppearanceItem, Arc, Document, Effect, Node, NodeKind, Paint, effects};

/// Looks for art that fades, and keeps what it found in the tiles of each pattern.
pub(super) struct Fades {
    /// Whether flattening is for print.
    inks: bool,
    /// Whether the tiles of the patterns looked at hold such art, by the names of the patterns.
    patterns: RefCell<HashMap<String, bool>>,
}

impl Fades {
    /// Look for fades in raster effects and image opacity masks. With `inks`, skip images' own partial alpha.
    pub(super) fn new(inks: bool) -> Self {
        Self { inks, patterns: RefCell::default() }
    }

    /// Whether `n`, art of `d`, draws art that fades, itself or inside, or in the tiles of its patterns.
    /// `knockout` tells that `n` is in a knockout group.
    pub(super) fn drawn_by(&self, d: &Document, n: &Node, knockout: bool) -> bool {
        self.in_art(d, n, knockout) || paints_pattern_where(d, n, knockout, &|p| self.in_tiles(d, p))
    }

    /// Whether the art in the tiles of `p` fades, without the patterns that art is painted with.
    fn in_tiles(&self, d: &Document, p: &PatternDef) -> bool {
        let look = || p.art.iter().any(|a| self.in_art(d, a, false));
        *self.patterns.borrow_mut().entry(p.name.clone()).or_insert_with(look)
    }

    /// Whether `n`, art of `d`, draws art that fades, itself or inside.
    fn in_art(&self, d: &Document, n: &Node, knockout: bool) -> bool {
        let left = Cell::new(MAX_STEP_NODES);
        let fades = |n: &Node, clear: Clear| {
            has_raster_effect(n, clear)
                || (masked_by_image(n) && any_drawn(n, clear, &|a, _| matches!(a.kind, NodeKind::Image(_)), &left))
                || (!self.inks && is_faded_image(d, n))
        };
        any_drawn(n, Clear::in_knockout(knockout), &fades, &left)
    }
}

/// What art at 0% opacity does where it is.
#[derive(Clone, Copy, PartialEq)]
enum Clear {
    /// It draws nothing.
    Unseen,
    /// It knocks out the art below it in a knockout group.
    KnocksOut,
    /// It is in a blend, whose steps can show it.
    Blended,
}

impl Clear {
    fn in_knockout(knockout: bool) -> Self {
        if knockout { Self::KnocksOut } else { Self::Unseen }
    }

    /// For the members of `n`, which is itself where `self` says.
    fn inside(self, n: &Node) -> Self {
        if self == Self::Blended || matches!(n.kind, NodeKind::Blend { .. }) {
            Self::Blended
        } else {
            Self::in_knockout(n.knocks_out(self == Self::KnocksOut))
        }
    }

    /// Whether art at `opacity` counts there.
    fn counts(self, opacity: f32) -> bool {
        opacity > 0.0 || self != Self::Unseen
    }
}

/// Whether `n` has a raster effect that is still live, as Flatten Transparency and EPS export flatten it.
/// Those of fills and strokes need drawn paint or must paint without input. A symbol instance's rows can
/// take their input from the symbol's art.
fn has_raster_effect(n: &Node, clear: Clear) -> bool {
    let raster = |fx: &[Effect]| fx.iter().any(|e| e.visible && effects::is_raster(&e.id));
    let draws = |i: &AppearanceItem| {
        effects::draws_effects(n, i)
            && ((clear.counts(i.opacity()) && (effects::paints(i) || matches!(n.kind, NodeKind::SymbolInstance { .. })))
                || effects::item_paints_without_input(i))
    };
    raster(&n.appearance.effects) || stored_items(n).any(|i| draws(i) && raster(i.effects()))
}

/// Whether `n` is an image of `d` with partly transparent pixels. Clear pixels beside opaque ones, as
/// around a cut-out, have a hard edge of their own.
fn is_faded_image(d: &Document, n: &Node) -> bool {
    let NodeKind::Image(im) = &n.kind else { return false };
    // With a Color Mask, the pixels that it leaves.
    let shown = d.shown_image(n, im);
    d.image_blob(&shown).is_some_and(|b| b.mime != "image/jpeg" && b.has_partial_transparency())
}

/// Whether `counts` holds for `n` or an object that it draws, given what art at 0% opacity does there:
/// `clear` for `n`. The members of a compound path only shape it. True too when the steps of blends hold
/// more than `left` objects ([`any_drawn_member`]).
fn any_drawn(n: &Node, clear: Clear, counts: &dyn Fn(&Node, Clear) -> bool, left: &Cell<usize>) -> bool {
    if !n.visible || n.is_guide() || n.is_template() || !clear.counts(n.opacity) {
        return false;
    }
    let inside = clear.inside(n);
    counts(n, clear) || (!matches!(n.kind, NodeKind::Compound { .. }) && any_drawn_member(n, |c| any_drawn(c, inside, counts, left), left))
}

/// Whether `tile` holds for a pattern of `d` that `n` paints with, itself or inside, or for one that the
/// tiles of such a pattern paint with, as many patterns deep as are drawn. The art of opacity masks does
/// not count. True too when the steps of blends hold too many objects to look at ([`any_drawn`]).
fn paints_pattern_where(d: &Document, n: &Node, knockout: bool, tile: &dyn Fn(&PatternDef) -> bool) -> bool {
    if d.patterns.is_empty() {
        return false;
    }
    let (names, left) = (RefCell::new(Vec::<String>::new()), Cell::new(MAX_STEP_NODES));
    let note = |n: &Node, clear: Clear| {
        note_patterns(n, clear, &mut names.borrow_mut());
        false
    };
    if any_drawn(n, Clear::in_knockout(knockout), &note, &left) {
        return true;
    }
    let mut seen = HashSet::new();
    for _ in 0..MAX_TILE_DEPTH {
        for name in names.take() {
            if seen.contains(&name) {
                continue;
            }
            if let Some(def) = d.pattern(&name)
                && (tile(def) || def.art.iter().any(|a: &Arc<Node>| any_drawn(a, Clear::Unseen, &note, &left)))
            {
                return true;
            }
            seen.insert(name);
        }
    }
    false
}

/// Add the patterns that `n` itself paints with to `names`, those of fills and strokes at 0% opacity as
/// `clear` says.
fn note_patterns(n: &Node, clear: Clear, names: &mut Vec<String>) {
    let mut note = |p: &Paint| {
        if let Paint::Pattern { pattern, xf } = p
            && xf.inverse().is_finite()
        {
            names.push(pattern.clone());
        }
    };
    stored_items(n).filter(|i| effects::paints(i) && clear.counts(i.opacity())).for_each(|i| note(i.paint()));
    if let NodeKind::Text(t) = &n.kind {
        for style in t.runs.iter().map(|r| &r.style) {
            if clear.counts(style.fill_opacity) {
                note(&style.fill);
            }
            if style.stroke_width > 0.0 && clear.counts(style.stroke_opacity) {
                note(&style.stroke);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::Point;
    use serde_json::json;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, CharStyle, LayerColor, TextObject};

    use super::*;
    use crate::{Affine, Appearance, Color, FillLayer, FlattenOptions, ImageBlob, ImageObject, Knockout, NodeId, Rect, shapes};

    /// How much of each pixel the art covers in the image that flattening object `id` of `d` makes with
    /// Anti-alias off.
    fn coverage(d: &Document, id: NodeId, o: &FlattenOptions) -> Vec<u8> {
        let p = crate::apply::plan(d, &[id], o, true, None).unwrap();
        let (.., pixels) = p.flat[0].images[0].raster.as_ref().unwrap().blob.rgba().unwrap();
        pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect()
    }

    fn fades(covers: &[u8], what: &str) -> bool {
        assert!(covers.iter().any(|k| *k >= 250) && covers.iter().any(|k| *k <= 5), "{what}: art and paper");
        covers.iter().any(|k| (30..=225).contains(k))
    }

    fn page() -> Rect {
        Rect::new(0.0, 0.0, 60.0, 50.0)
    }

    fn filled(d: &mut Document, r: Rect, paint: Paint) -> Node {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
    }

    /// Add pattern `name`, whose tile is as large as the page and holds `art`. → a page painted with it.
    fn tiled(d: &mut Document, name: &str, art: Node) -> Node {
        let mut def = PatternDef::new(name, vec![Arc::new(art)]);
        def.tile = page();
        d.patterns.push(def);
        filled(d, page(), Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY })
    }

    /// Put `art` on the page of `d`, with an opacity mask that shows all of it. That makes an image of the
    /// art, whatever else it holds.
    fn masked(d: &mut Document, mut art: Node) -> NodeId {
        let mask = filled(d, page(), Paint::solid(Color::rgb(1.0, 1.0, 1.0)));
        art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, art).unwrap()
    }

    fn feather(visible: bool) -> Effect {
        Effect { id: "stylize.feather".into(), params: json!({"radius": 4}), visible }
    }

    /// A Feather smooths the edges of the image that draws it. A separate image keeps hard edges.
    #[test]
    fn a_feather_keeps_its_fade_only_in_its_own_image() {
        check_feather_images(false);
    }

    /// A clipping path keeps a feather from smoothing the edges of an image beyond it.
    #[test]
    fn a_clipped_feather_keeps_its_fade_only_in_its_own_image() {
        check_feather_images(true);
    }

    fn check_feather_images(clipped: bool) {
        let mut d = Document::new(180.0, 60.0);
        let mut children = vec![];
        for (x, soft) in [(10.3, true), (110.3, false)] {
            let right = if soft && clipped { 160.7 } else { x + 40.4 };
            let bounds = Rect::new(x, 10.3, right, 40.7);
            let mut art = filled(&mut d, bounds, Paint::solid(Color::BLACK));
            if soft {
                art.appearance.effects.push(feather(true));
            }
            let mask = filled(&mut d, bounds.inflate(10.0, 10.0), Paint::solid(Color::WHITE));
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            if soft && clipped {
                let clip = filled(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Paint::None);
                let members = vec![Arc::new(clip), Arc::new(art)];
                art = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
            }
            children.push(Arc::new(art));
        }
        let group = Node::group(d.alloc_id(), children);
        let layer = d.layers[0].id;
        let id = d.insert(Some(layer), 0, group).unwrap();
        let o = FlattenOptions { anti_alias: false, line_art_ppi: 72.0, gradient_ppi: 72.0, ..Default::default() };

        let planned = crate::apply::plan(&d, &[id], &o, true, None).unwrap();

        let [flat] = planned.flat.as_slice() else { panic!("expected one flat group") };
        assert_eq!(flat.images.len(), 2);
        let mut edges = flat
            .images
            .iter()
            .map(|image| {
                let bounds = image.area.outline().bounds().unwrap();
                let (.., pixels) = image.raster.as_ref().unwrap().blob.rgba().unwrap();
                let covers: Vec<_> = pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
                assert!(covers.contains(&0) && covers.contains(&255), "image at {bounds:?}");
                (bounds.center().x, covers.iter().any(|a| (1..255).contains(a)))
            })
            .collect::<Vec<_>>();
        edges.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(edges[0].0 < 90.0 && edges[1].0 > 90.0);
        assert!(edges[0].1, "the feathered image has partial alpha");
        assert!(!edges[1].1, "the other image has hard edges");
    }

    /// Place four pixels in a row as an image of `d`.
    fn placed_image(d: &mut Document, key: &str, pixels: [[u8; 4]; 4], xf: Affine) -> Node {
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_raw(4, 1, pixels.into_iter().flatten().collect()).unwrap().write_to(&mut png, image::ImageFormat::Png).unwrap();
        d.images.insert(key.into(), ImageBlob::png(png.into_inner()));
        let object = ImageObject { key: key.into(), width: 4, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        Node::new(d.alloc_id(), NodeKind::Image(Box::new(object)))
    }

    /// The art of a pattern tile keeps a fade as other art does: a feathered edge, live on the art or on its
    /// fill, and an image with partly transparent pixels or a soft image mask, also in the tile of a pattern
    /// that the tile is painted with. A hidden Feather, one on art at 0% opacity, a cut-out image and an
    /// image with its mask disabled leave hard edges.
    #[test]
    fn the_fades_in_a_pattern_tile_stay_without_anti_aliasing() {
        for (art, nested, soft) in [
            ("feathered object", false, true),
            ("feathered fill", false, true),
            ("feathered object", true, true),
            ("hidden feather", false, false),
            ("hidden feather", true, false),
            ("feathered object at 0%", false, false),
            ("feathered fill at 0%", false, false),
            ("soft image", false, true),
            ("cut-out image", false, false),
            ("enabled image mask", false, true),
            ("disabled image mask", false, false),
        ] {
            let what = format!("{art}, nested {nested}");
            let mut d = Document::new(60.0, 50.0);
            let mut tile = filled(&mut d, Rect::new(10.3, 5.0, 50.3, 45.0), Paint::solid(Color::BLACK));
            match art {
                "feathered object" => tile.appearance.effects.push(feather(true)),
                "feathered fill" => tile.appearance.items[0].effects_mut().push(feather(true)),
                "hidden feather" => tile.appearance.effects.push(feather(false)),
                "feathered fill at 0%" => {
                    let mut clear = FillLayer::new(Paint::solid(Color::BLACK));
                    clear.opacity = 0.0;
                    clear.effects.push(feather(true));
                    tile.appearance.items.push(AppearanceItem::Fill(clear));
                }
                "feathered object at 0%" => {
                    let mut clear = tile.clone();
                    clear.id = d.alloc_id();
                    clear.opacity = 0.0;
                    clear.appearance.effects.push(feather(true));
                    tile = Node::group(d.alloc_id(), vec![Arc::new(tile), Arc::new(clear)]);
                }
                "enabled image mask" | "disabled image mask" => {
                    // Keep some paper around the opaque image when its mask is disabled.
                    let xf = Affine::scale_non_uniform(10.0, 30.0);
                    tile = placed_image(&mut d, "art", [[40, 40, 40, 255]; 4], xf);
                    let mask = placed_image(&mut d, "mask", [255, 170, 85, 0].map(|g| [g, g, g, 255]), xf);
                    let mut mask = vectorcraft_doc::OpacityMask::new(mask, true);
                    mask.disabled = art == "disabled image mask";
                    tile.extras_mut().mask = Some(Box::new(mask));
                }
                _ => {
                    let alpha = if art == "soft image" { [255, 170, 85, 0] } else { [255, 255, 0, 0] };
                    tile = placed_image(&mut d, "art", alpha.map(|a| [40, 40, 40, a]), Affine::scale_non_uniform(15.0, 50.0));
                }
            }
            let mut n = tiled(&mut d, "Tile", tile);
            if nested {
                n = tiled(&mut d, "Outer tile", n);
            }
            let id = masked(&mut d, n);
            let o = FlattenOptions { anti_alias: false, ..Default::default() };
            assert_eq!(fades(&coverage(&d, id, &o), &what), soft, "{what}");
        }
    }

    /// A Feather needs a stroke with weight and opacity where clear paint draws nothing.
    #[test]
    fn a_feather_needs_stroke_paint() {
        let d = Document::new(60.0, 50.0);
        for (width, opacity, knockout, soft) in [(0.0, 1.0, false, false), (0.0, 1.0, true, false), (1.0, 0.0, false, false), (1.0, 1.0, false, true)]
        {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
            let stroke = look.stroke_mut().unwrap();
            stroke.opacity = opacity;
            stroke.effects.push(feather(true));
            let path = Node::path(NodeId(9001), shapes::rectangle(page()), look);
            assert_eq!(Fades::new(false).drawn_by(&d, &path, knockout), soft, "width {width}, opacity {opacity}, knockout {knockout}");
        }
    }

    #[test]
    fn a_white_rasterize_on_a_weightless_stroke_counts() {
        let d = Document::new(60.0, 50.0);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        look.stroke_mut().unwrap().effects.push(Effect { id: effects::RASTERIZE.into(), params: json!({"background": "white"}), visible: true });
        let path = Node::path(NodeId(9001), shapes::rectangle(page()), look);
        assert!(Fades::new(false).drawn_by(&d, &path, false));
    }

    /// An image at 0% opacity in masked art counts where it knocks out.
    #[test]
    fn image_masks_follow_the_opacity_of_the_masked_art() {
        let mut d = Document::new(60.0, 50.0);
        let mut image = placed_image(&mut d, "art", [[40, 40, 40, 255]; 4], Affine::IDENTITY);
        image.opacity = 0.0;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(image)]);
        let mask = placed_image(&mut d, "mask", [[255; 4]; 4], Affine::IDENTITY);
        group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        for (knockout, soft) in [(Knockout::Off, false), (Knockout::On, true)] {
            group.knockout = knockout;
            assert_eq!(Fades::new(true).drawn_by(&d, &group, false), soft, "{knockout:?}");
        }
    }

    /// An image at 0% opacity with an image mask leaves the other art's edges hard in print.
    #[test]
    fn a_clear_image_with_an_image_mask_leaves_hard_edges_in_print() {
        let mut d = Document::new(60.0, 50.0);
        let xf = Affine::scale_non_uniform(15.0, 50.0);
        let mut image = placed_image(&mut d, "art", [[40, 40, 40, 255]; 4], xf);
        let mask = placed_image(&mut d, "mask", [255, 170, 85, 0].map(|g| [g, g, g, 255]), xf);
        image.opacity = 0.0;
        image.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let path = filled(&mut d, Rect::new(10.3, 5.0, 50.3, 45.0), Paint::solid(Color::BLACK));
        let group = Node::group(d.alloc_id(), vec![Arc::new(path), Arc::new(image)]);
        let id = masked(&mut d, group);
        let o = FlattenOptions { ink_images: true, anti_alias: false, ..Default::default() };
        assert!(!fades(&coverage(&d, id, &o), "a clear image in print"));
    }

    /// The fill of the clipping path around the art goes into the image under it with Preserve Alpha off, and
    /// the tiles of that fill keep their fades there. Otherwise the art has the hard edges of its own.
    #[test]
    fn the_fades_in_a_clipping_path_s_pattern_stay_where_its_fill_is_drawn() {
        for (feathered, preserve_alpha, soft) in [(true, false, true), (false, false, false), (true, true, false)] {
            let what = format!("feathered {feathered}, Preserve Alpha {preserve_alpha}");
            let mut d = Document::new(60.0, 50.0);
            let mut tile = filled(&mut d, Rect::new(10.3, 5.0, 50.3, 45.0), Paint::solid(Color::BLACK));
            tile.appearance.effects.push(feather(feathered));
            let mut clip = tiled(&mut d, "Tile", tile);
            clip.set_clipping_path(true);
            // Two corners of the page: the art reaches over all of the page and covers little of it.
            let mut corners = shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0));
            corners.subpaths.extend(shapes::rectangle(Rect::new(58.0, 48.0, 60.0, 50.0)).subpaths);
            let art = Node::path(d.alloc_id(), corners, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let id = masked(&mut d, art);
            let layer = Arc::make_mut(&mut d.layers[0]);
            let members = layer.children_mut().unwrap();
            let art = members.remove(0);
            members.push(Arc::new(Node::new(NodeId(9000), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true })));
            let o = FlattenOptions { anti_alias: false, preserve_alpha, ..Default::default() };
            assert_eq!(fades(&coverage(&d, id, &o), &what), soft, "{what}");
        }
    }

    /// The patterns that count are those that drawn paint shows, in groups, in blend steps and in other
    /// tiles as deep as the canvas draws them. Tiles that paint with each other's patterns end the search.
    #[test]
    fn only_drawn_patterns_are_looked_at() {
        let mut d = Document::new(60.0, 50.0);
        let paint = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        // Each tile paints with the next pattern, and the last with the first.
        let names = ["1", "2", "3", "4", "5"];
        for (name, next) in names.into_iter().zip(names.into_iter().cycle().skip(1)) {
            let art = filled(&mut d, page(), paint(next));
            d.patterns.push(PatternDef::new(name, vec![Arc::new(art)]));
        }
        let path = filled(&mut d, page(), paint("1"));
        let shows = |n: &Node, name: &str| paints_pattern_where(&d, n, false, &|p| p.name == name);
        assert_eq!(names.map(|name| shows(&path, name)), [true, true, true, true, false], "four patterns deep");

        let stroked = |width: f64| Node::path(NodeId(9001), shapes::rectangle(page()), Appearance::basic(Paint::None, paint("1"), width));
        let placed =
            |xf| Node::path(NodeId(9008), shapes::rectangle(page()), Appearance::basic(Paint::Pattern { pattern: "1".into(), xf }, Paint::None, 0.0));
        let mut hidden = path.clone();
        hidden.visible = false;
        let mut clear = path.clone();
        clear.opacity = 0.0;
        let clear_in = |knockout: Knockout| {
            let mut group = Node::group(NodeId(9002), vec![Arc::new(clear.clone())]);
            group.knockout = knockout;
            group
        };
        // A group and a clip group don't pair, so each step copies the nearer one.
        let mut key = Node::group(NodeId(9003), vec![Arc::new(path.clone())]);
        key.visible = false;
        let other = Node::path(NodeId(9004), shapes::rectangle(page()), Appearance::default_art());
        let other = Node::new(NodeId(9005), NodeKind::Group { children: vec![Arc::new(other)], clip: true });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() });
        let blend =
            |key: Node| Node::new(NodeId(9006), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(other.clone())], spec: spec.clone() });
        let hidden_key = blend(key.clone());
        let exhausted = |left| any_drawn(&hidden_key, Clear::Unseen, &|_, _| false, &Cell::new(left));
        assert!(exhausted(0));
        assert!(!exhausted(MAX_STEP_NODES));
        let layer = |template: bool| {
            let mut layer = Node::layer(NodeId(9009), "Art", LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(path.clone()));
            if let NodeKind::Layer { template: on, .. } = &mut layer.kind {
                *on = template;
            }
            layer
        };
        let typed = |style: CharStyle, type_path: Option<Appearance>| {
            let mut text = TextObject::point(Point::ZERO, "A", style);
            text.type_path_paint = type_path.map(Box::new);
            Node::new(NodeId(9010), NodeKind::Text(Box::new(text)))
        };
        let characters = |stroke_width: f64| CharStyle { fill: Paint::None, stroke: paint("1"), stroke_width, ..Default::default() };
        for (what, n, found) in [
            ("a layer", layer(false), true),
            ("a template layer", layer(true), false),
            ("a character fill", typed(CharStyle { fill: paint("1"), ..Default::default() }, None), true),
            ("a character stroke", typed(characters(1.0), None), true),
            ("a character stroke without weight", typed(characters(0.0), None), false),
            ("a type path's fill", typed(CharStyle::default(), Some(Appearance::basic(paint("1"), Paint::None, 0.0))), true),
            ("a fill in a group", Node::group(NodeId(9007), vec![Arc::new(path)]), true),
            ("a stroke", stroked(1.0), true),
            ("a stroke without weight", stroked(0.0), false),
            ("a singular placement", placed(Affine::scale_non_uniform(0.0, 1.0)), false),
            ("a non-finite placement", placed(Affine::translate((f64::INFINITY, 0.0))), false),
            ("a hidden path", hidden, false),
            ("a path at 0% opacity", clear_in(Knockout::Off), false),
            ("a path at 0% opacity in a knockout group", clear_in(Knockout::On), true),
            ("a blend's step from a hidden key", blend(key), true),
            ("a path at 0% opacity in a blend's key", blend(clear_in(Knockout::Off)), true),
        ] {
            assert_eq!(shows(&n, "1"), found, "{what}");
        }
    }

    /// A missing pattern leaves other references reachable, and a cycle visits each tile once.
    #[test]
    fn pattern_search_skips_missing_tiles_and_stops_at_cycles() {
        let mut d = Document::new(60.0, 50.0);
        let paint = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let a = filled(&mut d, page(), paint("A"));
        let b = tiled(&mut d, "B", a);
        let a = tiled(&mut d, "A", b);
        let missing = filled(&mut d, page(), paint("Missing"));
        let both = Node::group(d.alloc_id(), vec![Arc::new(missing), Arc::new(a)]);
        assert!(paints_pattern_where(&d, &both, false, &|p| p.name == "B"));

        let visits = RefCell::new(Vec::new());
        assert!(!paints_pattern_where(&d, &both, false, &|p| {
            visits.borrow_mut().push(p.name.clone());
            false
        }));
        assert_eq!(visits.into_inner(), ["A", "B"]);
    }
}
