//! Layers whose own effects make groups of them, and the appearances in the art of symbols, in a
//! legacy version 7 `.ai` file.

use craft_geom::shapes;
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_doc::{Appearance, Effect, LayerColor, OpacityMask, RepeatSpec, Symbol, SymbolOverride};

use super::super::super::effectcmd::RasterBudget;
use super::*;

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

fn paint([r, g, b]: [u8; 3]) -> Paint {
    Paint::solid(Color::rgb8(r, g, b))
}

/// A square of 10 pt at (`x`, `y`) with `appearance`.
fn square(d: &mut Document, x: f64, y: f64, appearance: Appearance) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 10.0, y + 10.0)), appearance)
}

fn filled(color: [u8; 3]) -> Appearance {
    Appearance::basic(paint(color), Paint::None, 0.0)
}

/// Two fills, `below` under `above`, which the format can't hold on one object.
fn two_fills(below: [u8; 3], above: [u8; 3]) -> Appearance {
    let mut both = filled(below);
    both.items.append(&mut filled(above).items);
    both
}

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn layer(d: &mut Document, name: &str, members: Vec<Node>) -> Node {
    let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
    *layer.children_mut().unwrap() = members.into_iter().map(Arc::new).collect();
    layer
}

fn symbol(d: &mut Document, name: &str, art: Node) {
    d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
}

fn instance(d: &mut Document, name: &str, xf: Affine) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf })
}

/// `d` written as a version 7 file and read back, with the save's warnings.
fn written(d: &Document) -> (Document, Vec<String>) {
    let f = super::super::format("ai").unwrap();
    let out = encode("document.export", f, d, &json!({"aiVersion": "7"}), LinkBase::default()).unwrap();
    (vectorcraft_eps::import(&out.files[0].1).unwrap().document, out.warnings)
}

/// The left and top edges, in whole points, of the shapes that `d` fills with `color`, sorted.
fn places(d: &Document, color: [u8; 3]) -> Vec<(i64, i64)> {
    let mut found = vec![];
    d.walk(|n| {
        if let (Some(path), Some(Paint::Solid { color: c, .. })) = (n.path_data(), n.appearance.fill().map(|f| &f.paint))
            && c.to_rgba8(1.0)[..3] == color
        {
            let bounds = path.bounds().unwrap();
            found.push((bounds.x0.round() as i64, bounds.y0.round() as i64));
        }
    });
    found.sort_unstable();
    found
}

fn count(d: &Document, is: impl Fn(&Node) -> bool) -> usize {
    let mut found = 0;
    d.walk(|n| found += usize::from(is(n)));
    found
}

fn is_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// A 100×100 pt page with layers "Art" (a red square) and "Notes" (a green one), both with Crop
/// Marks.
fn marked_layers() -> Document {
    let mut d = Document::new(100.0, 100.0);
    let squares = [square(&mut d, 30.0, 30.0, filled(RED)), square(&mut d, 60.0, 60.0, filled(GREEN))];
    let mut layers = vec![];
    for (name, art) in ["Art", "Notes"].into_iter().zip(squares) {
        let mut l = layer(&mut d, name, vec![art]);
        l.appearance.effects.push(effect("cropMarks", json!({})));
        layers.push(Arc::new(l));
    }
    d.layers = layers;
    d
}

/// Layers with Crop Marks are written as layers of their own names that hold their art and, above
/// it, a group of the marks.
#[test]
fn layers_with_crop_marks_are_written_with_their_art_and_marks() {
    let (read, warnings) = written(&marked_layers());
    let names: Vec<_> = read.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["Art", "Notes"]);
    assert_eq!((places(&read, RED), places(&read, GREEN)), (vec![(30, 30)], vec![(60, 60)]));
    for l in &read.layers {
        let [art, marks] = l.children().unwrap().as_slice() else { panic!("{:?}", l.kind) };
        assert!(matches!(art.kind, NodeKind::Path { .. }), "{:?}", art.kind);
        assert!(matches!(&marks.kind, NodeKind::Group { children, clip: false } if children.len() >= 8), "{:?}", marks.kind);
    }
    assert!(!warnings.iter().any(|w| w.contains("is written opaque")), "{warnings:?}");
}

/// A clip group taken apart keeps the strokes of its clipping pieces when the pieces overlap. Apart they
/// clip to nothing, and their strokes are left out.
#[test]
fn a_released_clip_group_leaves_out_the_strokes_of_pieces_apart() {
    for (second, overlap) in [(15.0, true), (40.0, false)] {
        let mut d = Document::new(100.0, 100.0);
        let parts = [10.0, second].map(|x| Arc::new(square(&mut d, x, 10.0, Appearance::basic(Paint::None, paint(BLUE), 1.0))));
        let mut clip = Node::group(d.alloc_id(), parts.to_vec());
        clip.extras_mut().clip_pieces = true;
        clip.extras_mut().clip_intersect = true;
        let art = square(&mut d, 15.0, 10.0, filled(RED));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        let id = group.id;
        d.layers = vec![Arc::new(layer(&mut d, "Art", vec![group]))];

        separate_changed_clip(&mut d, id, &HashSet::new());
        assert!(d.node(id).is_some_and(|n| !n.clips()));
        let strokes = count(&d, |n| n.appearance.stroke_paint() == paint(BLUE));
        assert_eq!(strokes, if overlap { 2 } else { 0 }, "second from {second}");
    }
}

/// The art of a clipping layer with Crop Marks stays clipped, and the marks are outside the clipping.
#[test]
fn the_crop_marks_of_a_clipping_layer_are_not_clipped() {
    let mut d = marked_layers();
    let clip = square(&mut d, 35.0, 35.0, Appearance::basic(Paint::None, Paint::None, 0.0));
    let l = Arc::make_mut(&mut d.layers[0]);
    l.children_mut().unwrap().insert(0, Arc::new(clip));
    l.set_clips(true);
    let (read, _) = written(&d);
    assert_eq!(read.layers[0].name.as_deref(), Some("Art"));
    let [art, marks] = read.layers[0].children().unwrap().as_slice() else { panic!("{:?}", read.layers[0].kind) };
    assert!(art.clips() && !marks.clips());
    assert_eq!(places(&read, RED), [(30, 30)]);
    assert!(marks.children().unwrap().len() >= 8);
}

/// The format has no layer opacity: a layer with opacity or a blending mode is written opaque, with
/// the warning that objects have, also when Crop Marks make a group of it.
#[test]
fn a_transparent_layer_is_written_opaque_with_a_warning() {
    for marked in [true, false] {
        let mut d = marked_layers();
        let l = Arc::make_mut(&mut d.layers[0]);
        (l.opacity, l.blend) = (0.5, BlendMode::Multiply);
        if !marked {
            l.appearance.effects.clear();
        }
        let (read, warnings) = written(&d);
        assert_eq!(places(&read, RED), [(30, 30)], "marked {marked}");
        assert!(warnings.iter().any(|w| w.contains("is written opaque")), "marked {marked}: {warnings:?}");
    }
}

/// The template layers in pattern tiles count as ordinary layers in the checks of a file's art, as those
/// in layers and symbols do.
#[test]
fn template_layers_in_tiles_count_as_ordinary_layers() {
    let mut d = Document::new(100.0, 100.0);
    let art = square(&mut d, 10.0, 10.0, filled(RED));
    let mut notes = layer(&mut d, "Template", vec![art]);
    if let NodeKind::Layer { template, .. } = &mut notes.kind {
        *template = true;
    }
    let group = Node::group(d.alloc_id(), vec![Arc::new(notes)]);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(group)]));
    let plain = with_plain_templates(d);
    let mut templates = vec![];
    plain.patterns[0].art[0].walk(&mut |n| {
        if n.is_layer() {
            templates.push(n.is_template());
        }
    });
    assert_eq!(templates, [false]);
}

/// The template sublayer of a layer with Crop Marks keeps its place in that layer, in its clipping
/// too, and its state, name and settings stay the layer's.
#[test]
fn a_layer_with_crop_marks_stays_a_layer_when_expanded() {
    for clipped in [false, true] {
        let mut d = marked_layers();
        let blue = square(&mut d, 34.0, 34.0, filled(BLUE));
        let blue_id = blue.id;
        let mut notes = layer(&mut d, "Template", vec![blue]);
        if let NodeKind::Layer { template, .. } = &mut notes.kind {
            *template = true;
        }
        let (id, notes_id) = (d.layers[0].id, notes.id);
        let clip = square(&mut d, 35.0, 35.0, Appearance::basic(Paint::None, Paint::None, 0.0));
        let l = Arc::make_mut(&mut d.layers[0]);
        l.children_mut().unwrap().push(Arc::new(notes));
        if clipped {
            l.children_mut().unwrap().insert(0, Arc::new(clip));
            l.set_clips(true);
        }
        (l.locked, l.visible, l.opacity) = (true, false, 0.5);
        if let NodeKind::Layer { printable, color, .. } = &mut l.kind {
            (*printable, *color) = (false, LayerColor::Preset(3));
        }
        expand_appearances(&mut d, HiddenObjects::Layer);

        let l = d.node(id).unwrap();
        assert!(matches!(l.kind, NodeKind::Layer { printable: false, clip: false, color: LayerColor::Preset(3), .. }), "{:?}", l.kind);
        assert_eq!((l.name.as_deref(), l.locked, l.visible, l.opacity), (Some("Art"), true, false, 0.5));
        let up = d.ancestry(blue_id).unwrap();
        assert_eq!((up.first(), up.get(up.len() - 2)), (Some(&id), Some(&notes_id)), "clipped {clipped}");
        assert_eq!(up.iter().filter(|id| d.node(**id).unwrap().clips()).count(), usize::from(clipped), "clipped {clipped}");
    }
}

/// Every layer in a group that stands for a layer is kept in that layer, and an object that is not
/// a plain group becomes the layer's one member.
#[test]
fn a_layer_that_became_another_object_holds_all_of_it() {
    let mut d = marked_layers();
    let was = Node::clone(&d.layers[0]);
    let sublayers = d.layers.clone();
    let ids: Vec<NodeId> = sublayers.iter().map(|l| l.id).collect();
    let mut group = Node::group(was.id, sublayers);
    Arc::make_mut(&mut group.children_mut().unwrap()[0]).id = NodeId(9_000);
    d.layers = vec![Arc::new(group)];
    keep_layer(&mut d, was.clone());
    let held: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert!(d.layers[0].is_layer());
    assert_eq!(held, [NodeId(9_000), ids[1]]);

    let mut dot = square(&mut d, 0.0, 0.0, filled(BLUE));
    (dot.id, dot.opacity) = (was.id, 0.5);
    d.layers = vec![Arc::new(dot)];
    d.drop_lookup_cache();
    keep_layer(&mut d, was);
    let l = &d.layers[0];
    let [only] = l.children().unwrap().as_slice() else { panic!("{:?}", l.kind) };
    assert!(l.is_layer() && only.id != l.id && matches!(only.kind, NodeKind::Path { .. }));
    assert_eq!((l.opacity, only.opacity), (0.5, 1.0));
}

/// A 200×100 pt page with a symbol "S" of a group with a red fill of its own around a square without
/// paint, and a blue square that its Transform effect moves by 5 pt.
fn dressed_symbol() -> Document {
    let mut d = Document::new(200.0, 100.0);
    let shape = square(&mut d, 0.0, 0.0, Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(shape)]);
    group.appearance.set_fill(paint(RED));
    let mut moved = square(&mut d, 20.0, 0.0, filled(BLUE));
    moved.appearance.effects.push(effect("distort.transform", json!({"moveH": 5})));
    let art = Node::group(d.alloc_id(), vec![Arc::new(group), Arc::new(moved)]);
    symbol(&mut d, "S", art);
    d
}

/// Two instances of a symbol each show the fill of a group in it and where a Transform effect puts
/// an object of it, with ids of their own, and the symbol keeps its art.
#[test]
fn the_art_of_symbols_keeps_its_fills_and_effects() {
    let mut d = dressed_symbol();
    let placed = [(10.0, 10.0), (50.0, 60.0)].map(|at| instance(&mut d, "S", Affine::translate(at)));
    let l = layer(&mut d, "Art", placed.into());
    d.layers = vec![Arc::new(l)];
    let (read, warnings) = written(&d);
    assert_eq!(places(&read, RED), [(10, 10), (50, 60)]);
    assert_eq!(places(&read, BLUE), [(35, 10), (75, 60)]);
    assert!(warnings.iter().any(|w| w == vectorcraft_eps::LEGACY_AI_LIVE), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w == SYMBOLS_LEFT), "{warnings:?}");

    let art = d.symbols[0].art.clone();
    expand_appearances(&mut d, HiddenObjects::Layer);
    assert!(Arc::ptr_eq(&d.symbols[0].art, &art));
    assert_eq!(count(&d, is_instance), 0);
    let mut ids = HashSet::new();
    let objects = count(&d, |_| true);
    d.walk(|n| {
        ids.insert(n.id);
    });
    assert_eq!(ids.len(), objects);
}

/// The Drop Shadow of an object in a symbol is an image for each instance.
#[test]
fn shadows_in_symbols_are_written() {
    let mut d = Document::new(200.0, 100.0);
    let mut art = square(&mut d, 0.0, 0.0, filled(RED));
    art.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0})));
    symbol(&mut d, "S", art);
    let placed = [(10.0, 10.0), (50.0, 60.0)].map(|at| instance(&mut d, "S", Affine::translate(at)));
    let l = layer(&mut d, "Art", placed.into());
    d.layers = vec![Arc::new(l)];
    let (read, _) = written(&d);
    assert_eq!(places(&read, RED), [(10, 10), (50, 60)]);
    assert_eq!(count(&read, |n| matches!(n.kind, NodeKind::Image(_))), 2);
}

/// A square whose Drop Shadow takes one image.
fn shadowed(d: &mut Document) -> Node {
    let mut shadow = square(d, 0.0, 0.0, filled(RED));
    shadow.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0})));
    shadow
}

/// The images that symbol expansions rendered for `raster`, when `limit` was the most.
fn rendered(raster: &RasterBudget, limit: u32) -> u32 {
    limit - raster.renders.unwrap().images
}

/// Expand the instances of `d` within `limits`.
fn place_within(d: &mut Document, limits: symbols::Limits) -> (RasterBudget, symbols::Placed) {
    let symbols = d.symbols.clone();
    let mut raster = RasterBudget::new();
    let placed = symbols::place(d, &symbols, HiddenObjects::Layer, &[], &mut raster, limits, None);
    (raster, placed)
}

#[test]
fn blurred_symbol_art_counts_toward_the_work_limit() {
    let mut d = Document::new(200.0, 100.0);
    let squares = [0.0, 10.0, 20.0].map(|x| Arc::new(square(&mut d, x, 0.0, filled(RED))));
    let mut art = Node::group(d.alloc_id(), squares.into());
    art.appearance.effects.push(effect("blur.gaussian", json!({"radius": 2})));
    let objects = art.count_with_masks();
    symbol(&mut d, "S", art);
    let instances = 3;
    let placed = (0..instances).map(|_| instance(&mut d, "S", Affine::IDENTITY)).collect();
    d.layers = vec![Arc::new(layer(&mut d, "Art", placed))];

    // Two art trees plus their temporary layers use all the work. Three image pages would fit.
    let expanded = 2;
    let limits = symbols::Limits { made: expanded * (objects + 1), ..symbols::Limits::FILE };
    let (_, symbols) = place_within(&mut d, limits);
    assert_eq!((symbols.any, symbols.left), (true, true));
    assert_eq!(count(&d, |n| matches!(n.kind, NodeKind::Image(_))), expanded);
    assert_eq!(count(&d, is_instance), instances - expanded);
}

/// A repeat or bare group mask is checked before expansion. A shadowed square's mask is
/// checked after its shadow takes one image per attempt, even when that image is discarded.
#[test]
fn a_refused_symbol_discards_its_shadow_images() {
    for (seeded, limit, images) in [("repeat", 10, 0), ("group mask", 10, 0), ("square mask", 10, 5), ("square mask", 2, 2)] {
        let mut d = Document::new(200.0, 100.0);
        d.images.insert("existing".into(), ImageBlob::new("image/png", vec![]));
        let mut shadow = shadowed(&mut d);
        let mut random = square(&mut d, 0.0, 0.0, filled(BLUE));
        random.appearance.effects.push(effect("distort.transform", json!({"moveH": 2, "random": true})));
        let (art, path) = match seeded {
            "repeat" => {
                let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(random)], 5.0, 5.0)));
                (Node::group(d.alloc_id(), vec![Arc::new(shadow), Arc::new(repeat)]), vec![0])
            }
            "group mask" => {
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(shadow)]);
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(random, false)));
                (group, vec![0])
            }
            _ => {
                shadow.extras_mut().mask = Some(Box::new(OpacityMask::new(random, false)));
                (shadow, vec![])
            }
        };
        symbol(&mut d, "S", art);
        let mut placed: Vec<_> = (0..5).map(|_| instance(&mut d, "S", Affine::IDENTITY)).collect();
        for changed in &mut placed[3..] {
            changed.extras_mut().symbol_overrides = vec![SymbolOverride { path: path.clone(), fill: Some(paint(GREEN)), ..Default::default() }];
        }
        let l = layer(&mut d, "Art", placed);
        d.layers = vec![Arc::new(l)];

        let mut limits = symbols::Limits::FILE;
        limits.renders.images = limit;
        let (raster, symbols) = place_within(&mut d, limits);
        assert_eq!((symbols.any, symbols.left), (false, true), "{seeded}, limit {limit}");
        assert_eq!(rendered(&raster, limit), images, "{seeded}, limit {limit}");
        assert_eq!(count(&d, is_instance), 5, "{seeded}, limit {limit}");
        assert_eq!(d.images.keys().map(String::as_str).collect::<Vec<_>>(), ["existing"], "{seeded}, limit {limit}");
    }
}

/// The images rendered for art that has no room in the file count toward the limit for all symbol
/// expansions, also for an instance inside another: past it, no more are rendered.
#[test]
fn images_of_discarded_symbol_art_count_toward_the_render_limit() {
    for nested in [false, true] {
        for (limit, images) in [(2, 2), (10, 3)] {
            let mut d = Document::new(200.0, 100.0);
            let shadow = shadowed(&mut d);
            let fills = square(&mut d, 0.0, 50.0, two_fills(GREEN, BLUE));
            let art = Node::group(d.alloc_id(), vec![Arc::new(shadow), Arc::new(fills)]);
            symbol(&mut d, "S", art);
            let inner = instance(&mut d, "S", Affine::IDENTITY);
            let art = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            symbol(&mut d, "Outer", art);
            let placed = (0..3).map(|_| instance(&mut d, if nested { "Outer" } else { "S" }, Affine::IDENTITY)).collect();
            let l = layer(&mut d, "Art", placed);
            d.layers = vec![Arc::new(l)];

            // Room for three objects in "S" before expansion and one more in "Outer" when nested. The
            // instance in "Outer" gives its own object back once it expands.
            let mut limits = symbols::Limits { placed: if nested { 4 } else { 3 }, ..symbols::Limits::FILE };
            limits.renders.images = limit;
            let (raster, symbols) = place_within(&mut d, limits);
            // Past the limit "S" stays an instance, which fits in the art of "Outer".
            assert_eq!((symbols.any, symbols.left), (nested && limit == 2, true), "nested {nested}, limit {limit}");
            assert_eq!(rendered(&raster, limit), images, "nested {nested}, limit {limit}");
            assert_eq!((count(&d, is_instance), d.images.len()), (3, 0), "nested {nested}, limit {limit}");
        }
    }
}

#[test]
fn an_effect_without_pixels_leaves_the_render_slot_for_visible_art() {
    let mut d = Document::new(200.0, 100.0);
    let mut empty = Node::group(d.alloc_id(), vec![]);
    empty.appearance.effects.push(effect("blur.gaussian", json!({"radius": 2})));
    symbol(&mut d, "Empty", empty);
    let shadow = shadowed(&mut d);
    symbol(&mut d, "Shadow", shadow);
    let placed = ["Empty", "Shadow"].map(|name| instance(&mut d, name, Affine::IDENTITY));
    let l = layer(&mut d, "Art", placed.into());
    d.layers = vec![Arc::new(l)];

    let mut limits = symbols::Limits::FILE;
    limits.renders.images = 1;
    let (_, symbols) = place_within(&mut d, limits);
    assert!(!symbols.left);
    assert_eq!(d.images.len(), 1);
}

/// Raster effects, Vector Halftone and recolored images count toward the render limits. The instances
/// past those stay instances.
#[test]
fn instances_past_the_render_limits_stay_instances() {
    for kind in ["shadow", "halftone", "recolored"] {
        // At 36 lines per inch, the 10 pt square plus 2 pt on each side makes a 28 × 28
        // sample at 2 px/pt. Clipping doubles its pixels and still takes one image.
        let clipped_sample = 2 * 28 * 28;
        let cases = if kind == "halftone" { [(2, 2 * clipped_sample, 2), (10, clipped_sample - 1, 0)] } else { [(2, 1_000_000, 2), (10, 0, 0)] };
        for (images, pixels, expanded) in cases {
            let mut d = Document::new(200.0, 100.0);
            let art = match kind {
                "shadow" => shadowed(&mut d),
                "halftone" => {
                    let mut dots = square(&mut d, 0.0, 0.0, filled(RED));
                    dots.appearance.effects.push(effect("addon.color.halftone", json!({"frequency": 36, "angle": 0})));
                    dots
                }
                _ => {
                    let mut picture = embedded_picture(&mut d, 200);
                    picture.appearance.effects.push(effect("adjust.brightnessContrast", json!({"brightness": 20})));
                    picture
                }
            };
            symbol(&mut d, "S", art);
            let placed = (0..3).map(|_| instance(&mut d, "S", Affine::IDENTITY)).collect();
            let l = layer(&mut d, "Art", placed);
            d.layers = vec![Arc::new(l)];

            let mut limits = symbols::Limits::FILE;
            (limits.renders.images, limits.renders.pixels) = (images, pixels);
            let (raster, symbols) = place_within(&mut d, limits);
            assert_eq!((symbols.any, symbols.left), (expanded > 0, true), "{kind}, {images} images");
            assert_eq!(rendered(&raster, images), expanded, "{kind}, {images} images");
            if kind == "halftone" {
                assert_eq!(raster.renders.unwrap().pixels, pixels - u64::from(expanded) * clipped_sample);
            }
            assert_eq!(count(&d, is_instance), 3 - expanded as usize, "{kind}, {images} images");
            assert_eq!(raster.left, 0, "{kind}, {images} images");
        }
    }
}

/// Telling whether a color adjustment recolors shaded 3D faces or the object under the dots samples it for the
/// dots, which counts too. An instance expands with exactly the images and pixels taken, and stays an instance
/// with fewer.
#[test]
fn the_sample_that_orders_an_adjustment_and_a_halftone_counts() {
    // As a session does.
    vectorcraft_render::effects::addons::halftone::set_art(vectorcraft_render::addons::halftone::art);
    let run = |adjusted: bool, (images, pixels): (u32, u64)| {
        let mut d = Document::new(200.0, 100.0);
        let mut art = square(&mut d, 20.0, 20.0, filled(RED));
        art.appearance.effects.push(effect("threeD.extrude", json!({"depth": 10.0, "render": {"mode": "shaded"}})));
        art.appearance.effects.push(effect("addon.color.halftone", json!({"frequency": 36, "angle": 0})));
        if adjusted {
            art.appearance.effects.push(effect("adjust.hueSaturation", json!({"hue": 120})));
        }
        symbol(&mut d, "S", art);
        let placed = vec![instance(&mut d, "S", Affine::IDENTITY)];
        let l = layer(&mut d, "Art", placed);
        d.layers = vec![Arc::new(l)];
        let mut limits = symbols::Limits::FILE;
        (limits.renders.images, limits.renders.pixels) = (images, pixels);
        let (raster, _) = place_within(&mut d, limits);
        let left = raster.renders.unwrap();
        (images - left.images, pixels - left.pixels, count(&d, is_instance) == 0)
    };
    const ROOM: (u32, u64) = (1_000, 100_000_000);
    let (plain, adjusted) = (run(false, ROOM), run(true, ROOM));
    assert!(plain.0 > 0 && plain.2 && adjusted.2, "{plain:?} {adjusted:?}");
    assert_eq!((adjusted.0, adjusted.1), (2 * plain.0, 2 * plain.1), "sampled to tell the order, and for the dots");
    assert_eq!(run(true, (adjusted.0, adjusted.1)), adjusted);
    assert!(!run(true, (adjusted.0 - 1, adjusted.1)).2 && !run(true, (adjusted.0, adjusted.1 - 1)).2, "one short");
    assert_eq!(run(true, (0, 0)), (0, 0, false), "nothing is sampled past the limit");
}

/// An embedded 4 × 4 pixel image with `red` in its color.
fn embedded_picture(d: &mut Document, red: u8) -> Node {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(4, 4, image::Rgba([red, 30, 40, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    d.images.insert("picture".into(), ImageBlob::new("image/png", png.into_inner()));
    let picture =
        ImageObject { key: "picture".into(), width: 4, height: 4, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(picture)))
}

/// The art of a symbol for `kind`: a group with an effect around an object that has one too in most
/// kinds. `red` is in the color of its picture.
fn layered_effects(d: &mut Document, kind: &str, red: u8) -> Node {
    let halftone = |mode: &str, clip: bool| effect("addon.color.halftone", json!({"frequency": 36, "angle": 0, "mode": mode, "clip": clip}));
    let blur = || effect("blur.gaussian", json!({"radius": 2}));
    let adjustment = || effect("adjust.brightnessContrast", json!({"brightness": 20}));
    let (inner, outer) = match kind {
        "halftones" => (Some(halftone("mono", false)), halftone("mono", false)),
        "blurred halftone" => (Some(halftone("mono", true)), blur()),
        "nested blur" => (Some(blur()), blur()),
        "mono halftone" | "picture halftone" => (None, halftone("mono", false)),
        "CMYK halftone" => (None, halftone("cmyk", false)),
        "halftone adjustment" => (Some(adjustment()), halftone("mono", false)),
        "adjustments" => (Some(adjustment()), adjustment()),
        "fill adjustment" => (None, adjustment()),
        _ => panic!("unknown kind {kind}"),
    };
    let picture = kind == "picture halftone" || kind.contains("adjustment");
    let mut child = if picture { embedded_picture(d, red) } else { square(d, 0.0, 0.0, filled(RED)) };
    child.appearance.effects.extend(inner);
    let mut art = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    if kind == "fill adjustment" {
        art.appearance = filled(BLUE).into();
        art.appearance.items[0].effects_mut().push(outer);
    } else {
        art.appearance.effects.push(outer);
    }
    art
}

/// What the instances of one symbol took from a render limit.
struct Took {
    images: u32,
    pixels: u64,
    /// The instances that became art.
    expanded: usize,
    /// The images in the document afterwards.
    held: usize,
}

/// Expand `instances` instances of [`layered_effects`] with `images` and `pixels` as the render limit.
fn take_within(kind: &str, red: u8, instances: usize, (images, pixels): (u32, u64)) -> Took {
    let mut d = Document::new(200.0, 100.0);
    let art = layered_effects(&mut d, kind, red);
    symbol(&mut d, "S", art);
    let placed = (0..instances).map(|_| instance(&mut d, "S", Affine::IDENTITY)).collect();
    let l = layer(&mut d, "Art", placed);
    d.layers = vec![Arc::new(l)];

    let mut limits = symbols::Limits::FILE;
    (limits.renders.images, limits.renders.pixels) = (images, pixels);
    let (raster, symbols) = place_within(&mut d, limits);
    let expanded = instances - count(&d, is_instance);
    assert_eq!((symbols.any, symbols.left), (expanded > 0, expanded < instances), "{kind}, {images} images, {pixels} pixels");
    let left = raster.renders.unwrap();
    Took { images: images - left.images, pixels: pixels - left.pixels, expanded, held: d.images.len() }
}

/// The images that nested effects render each count. An instance expands with exactly the images and
/// pixels it takes, and stays an instance with one image or one pixel less.
#[test]
fn nested_render_work_counts_at_each_image() {
    const ROOM: (u32, u64) = (1_000, 100_000_000);
    // The renderer keeps recolored images by their source pixels, so each run has a picture of its own.
    let mut red = 0;
    let mut run = |kind: &str, instances: usize, limit: (u32, u64)| {
        red += 1;
        take_within(kind, red, instances, limit)
    };
    for (kind, expected_images) in
        [("halftones", 2), ("blurred halftone", 2), ("nested blur", 2), ("CMYK halftone", 1), ("halftone adjustment", 2), ("adjustments", 2)]
    {
        let all = run(kind, 1, ROOM);
        assert_eq!(all.expanded, 1, "{kind}");
        assert_eq!(all.images, expected_images, "{kind}");
        assert!(all.pixels > 0, "{kind}: {} pixels", all.pixels);
        let exact = run(kind, 1, (all.images, all.pixels));
        assert_eq!((exact.expanded, exact.images, exact.pixels), (1, all.images, all.pixels), "{kind}");
        let [image_short, pixel_short] = [(all.images - 1, all.pixels), (all.images, all.pixels - 1)].map(|limit| {
            let short = run(kind, 1, limit);
            assert_eq!(short.expanded, 0, "{kind}, {limit:?} of {} images, {} pixels", all.images, all.pixels);
            assert_eq!(short.images, all.images - 1, "{kind}, {limit:?}");
            if kind.contains("blur") {
                assert_eq!((exact.held, short.held), (1, 0), "{kind}");
            }
            short
        });
        assert_eq!(image_short.pixels, pixel_short.pixels, "{kind}");
        assert!(image_short.pixels < all.pixels, "{kind}: the refused image takes nothing");

        if kind == "nested blur" {
            // The outer square renders at 1 px/pt. Its supersampled grid draws the 16 pt blurred child.
            let outer_pixels = image_short.pixels;
            let side = u32::try_from(outer_pixels.isqrt()).unwrap();
            assert_eq!(u64::from(side).pow(2), outer_pixels);
            let factor = u64::from(vectorcraft_render::supersample_factor(side, side).unwrap());
            assert!(all.pixels - outer_pixels >= (16 * factor).pow(2));
        }
    }

    // The second instance is refused at its last image, and what it rendered before stays counted.
    for kind in ["halftones", "adjustments"] {
        let one = run(kind, 1, ROOM);
        let most = 2 * one.images - 1;
        let two = run(kind, 2, (most, ROOM.1));
        assert_eq!((two.expanded, two.images), (1, most), "{kind}");
    }

    // CMYK dots sample a plane of the three colors and one of black, as one image.
    let [mono, cmyk] = ["mono halftone", "CMYK halftone"].map(|kind| run(kind, 1, ROOM));
    assert_eq!((mono.images, cmyk.images), (1, 1));
    assert_eq!(cmyk.pixels, 2 * mono.pixels);

    // A recolored copy takes the 4 × 4 pixels of its source, also when dots sample it.
    let recolors = run("adjustments", 1, ROOM);
    assert_eq!(recolors.pixels, u64::from(recolors.images) * 16);
    let [plain, adjusted] = ["picture halftone", "halftone adjustment"].map(|kind| run(kind, 1, ROOM));
    assert_eq!((adjusted.images, adjusted.pixels), (plain.images + 1, plain.pixels + 16));
    for (kind, all) in [("adjustments", recolors), ("halftone adjustment", adjusted)] {
        let short = run(kind, 1, (all.images - 1, all.pixels));
        assert_eq!(all.pixels, short.pixels + 16, "{kind}");
    }

    // An adjustment of a fill recolors no image.
    let fills = run("fill adjustment", 3, (0, 0));
    assert_eq!((fills.expanded, fills.images, fills.pixels), (3, 0, 0));
}

#[test]
fn repeats_report_dressed_symbols_in_their_source() {
    for (name, nested, left) in [("Dressed", false, true), ("Dressed", true, true), ("Plain", false, false)] {
        let mut d = Document::new(200.0, 100.0);
        let art = square(&mut d, 0.0, 0.0, two_fills(RED, GREEN));
        symbol(&mut d, "Dressed", art);
        let art = square(&mut d, 0.0, 0.0, filled(BLUE));
        symbol(&mut d, "Plain", art);
        let source = instance(&mut d, name, Affine::IDENTITY);
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0)));
        let placed = if nested {
            symbol(&mut d, "Outer", repeat);
            instance(&mut d, "Outer", Affine::IDENTITY)
        } else {
            repeat
        };
        let l = layer(&mut d, "Art", vec![placed]);
        d.layers = vec![Arc::new(l)];

        let (_, warnings) = written(&d);
        assert_eq!(warnings.iter().any(|w| w == SYMBOLS_LEFT), left, "{name}, nested: {nested}, {warnings:?}");
        let (_, symbols) = expand_appearances(&mut d, HiddenObjects::Layer);
        assert_eq!((symbols.any, symbols.left), (nested, left));
        assert_eq!(count(&d, is_instance), 1);
    }
}

/// The symbols in the art of a symbol keep their fills where the instances around them put them, and
/// an instance keeps its own changes to its symbol's art.
#[test]
fn nested_symbols_and_changed_instances_keep_their_fills() {
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, 0.0, 0.0, two_fills(RED, GREEN));
    symbol(&mut d, "Inner", art);
    let inner = instance(&mut d, "Inner", Affine::translate((5.0, 0.0)));
    let art = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    symbol(&mut d, "Outer", art);
    let outer = instance(&mut d, "Outer", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
    let mut changed = instance(&mut d, "Inner", Affine::translate((100.0, 50.0)));
    changed.extras_mut().symbol_overrides = vec![SymbolOverride { fill: Some(paint(BLUE)), ..Default::default() }];
    let l = layer(&mut d, "Art", vec![outer, changed]);
    d.layers = vec![Arc::new(l)];
    let (read, _) = written(&d);
    assert_eq!(places(&read, RED), [(20, 10), (100, 50)]);
    assert_eq!(places(&read, GREEN), [(20, 10)]);
    assert_eq!(places(&read, BLUE), [(100, 50)]);
}

/// The art that stands for an instance keeps the instance's id, name, visibility, lock and
/// transparency. An instance of a symbol without appearances to expand stays an instance.
#[test]
fn the_art_of_an_instance_keeps_the_instances_state() {
    let mut d = dressed_symbol();
    let art = square(&mut d, 0.0, 0.0, filled(GREEN));
    symbol(&mut d, "Plain", art);
    let mut dressed = instance(&mut d, "S", Affine::IDENTITY);
    dressed.name = Some("Badge".into());
    (dressed.visible, dressed.locked, dressed.opacity) = (false, true, 0.5);
    let plain = instance(&mut d, "Plain", Affine::IDENTITY);
    let (id, plain_id) = (dressed.id, plain.id);
    let l = layer(&mut d, "Art", vec![dressed, plain]);
    d.layers = vec![Arc::new(l)];
    expand_appearances(&mut d, HiddenObjects::Layer);
    let n = d.node(id).unwrap();
    assert!(matches!(n.kind, NodeKind::Group { .. }), "{:?}", n.kind);
    assert_eq!((n.name.as_deref(), n.visible, n.locked, n.opacity), (Some("Badge"), false, true, 0.5));
    assert!(is_instance(d.node(plain_id).unwrap()));
}

/// `levels` symbols, "S0" with two fills and each of the others with two instances of the one before
/// it, and an instance of the last.
fn doubling_symbols(levels: usize) -> (Document, NodeId) {
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, 0.0, 0.0, two_fills(RED, GREEN));
    symbol(&mut d, "S0", art);
    for level in 1..levels {
        let inside = format!("S{}", level - 1);
        let two = [0.0, 1.0].map(|x| Arc::new(instance(&mut d, &inside, Affine::translate((x, 0.0)))));
        let art = Node::group(d.alloc_id(), two.into());
        symbol(&mut d, &format!("S{level}"), art);
    }
    let last = instance(&mut d, &format!("S{}", levels - 1), Affine::IDENTITY);
    let id = last.id;
    let l = layer(&mut d, "Art", vec![last]);
    d.layers = vec![Arc::new(l)];
    (d, id)
}

/// Nested symbols are expanded while their objects are within the limit. They are counted before any
/// are made: past it the instance stays, and the save says so.
#[test]
fn symbols_with_too_many_objects_stay_instances() {
    let (mut d, _) = doubling_symbols(7);
    let (_, symbols) = expand_appearances(&mut d, HiddenObjects::Layer);
    assert_eq!((symbols.any, symbols.left), (true, false));
    assert_eq!((places(&d, RED).len(), places(&d, GREEN).len()), (64, 64));

    let (d, id) = doubling_symbols(18);
    let mut expanded = d.clone();
    let (_, symbols) = expand_appearances(&mut expanded, HiddenObjects::Layer);
    assert_eq!((symbols.any, symbols.left), (false, true));
    assert_eq!(count(&expanded, |_| true), 2, "the layer and the instance");
    assert!(is_instance(expanded.node(id).unwrap()));
    assert!(written(&d).1.iter().any(|w| w == SYMBOLS_LEFT));
}

/// The ninth of the symbols in one another stays an instance in the art of the eighth, and the save
/// says so.
#[test]
fn symbols_too_deep_in_one_another_stay_instances() {
    let (mut d, _) = doubling_symbols(9);
    let (_, symbols) = expand_appearances(&mut d, HiddenObjects::Layer);
    assert_eq!((symbols.any, symbols.left), (true, true));
    assert_eq!(count(&d, is_instance), 256);
}

#[test]
fn instances_expand_when_their_art_exactly_fits() {
    for (art_opacity, instance_opacity, objects_per_instance) in [(1.0, 1.0, 3), (0.5, 0.75, 4)] {
        let mut d = Document::new(200.0, 100.0);
        let mut art = square(&mut d, 0.0, 0.0, two_fills(RED, GREEN));
        art.opacity = art_opacity;
        symbol(&mut d, "S", art);
        let placed = (0..3)
            .map(|_| {
                let mut inst = instance(&mut d, "S", Affine::IDENTITY);
                inst.opacity = instance_opacity;
                inst
            })
            .collect();
        d.layers = vec![Arc::new(layer(&mut d, "Art", placed))];

        let mut expanded = d.clone();
        let (_, symbols) = place_within(&mut expanded, symbols::Limits::FILE);
        assert_eq!((symbols.any, symbols.left), (true, false));
        let objects = expanded.layers[0].count_with_masks() - 1;
        assert_eq!(objects, 3 * objects_per_instance);
        for (placed, left) in [(objects, 0), (objects - 1, 1)] {
            let mut d = d.clone();
            let (_, symbols) = place_within(&mut d, symbols::Limits { placed, ..symbols::Limits::FILE });
            assert_eq!((symbols.any, symbols.left), (true, left > 0));
            assert_eq!(count(&d, is_instance), left);
        }
    }
}

/// Each square with two fills becomes a group of two, so the first expansion grows past the room
/// limit. A deeper instance fits because it stops expanding sooner. The discarded art restores room
/// for that instance and the ones after it.
#[test]
fn art_that_does_not_fit_leaves_room_for_the_next() {
    let (mut d, full_id) = doubling_symbols(8);
    let squares = (0..300).map(|_| Arc::new(square(&mut d, 0.0, 0.0, two_fills(RED, GREEN)))).collect();
    let art = Node::group(d.alloc_id(), squares);
    d.symbols[0].art = Arc::new(art);
    // One more level leaves S0 as instances, so S7 fits inside Outer.
    let inner = instance(&mut d, "S7", Affine::IDENTITY);
    let art = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    symbol(&mut d, "Outer", art);
    let outer = instance(&mut d, "Outer", Affine::IDENTITY);
    let outer_id = outer.id;
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(outer));
    // These instances need the room that the first attempt gives back.
    let squares = (0..300).map(|_| Arc::new(square(&mut d, 50.0, 0.0, two_fills(RED, BLUE)))).collect();
    let art = Node::group(d.alloc_id(), squares);
    symbol(&mut d, "Next", art);
    let next: Vec<_> = (0..100).map(|_| Arc::new(instance(&mut d, "Next", Affine::IDENTITY))).collect();
    let next_ids: Vec<_> = next.iter().map(|n| n.id).collect();
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().extend(next);
    let (_, symbols) = expand_appearances(&mut d, HiddenObjects::Layer);
    assert_eq!((symbols.any, symbols.left), (true, true));
    assert!(is_instance(d.node(full_id).unwrap()));
    assert!(matches!(d.node(outer_id).unwrap().kind, NodeKind::Group { .. }));
    assert_eq!(next_ids.iter().filter(|id| is_instance(d.node(**id).unwrap())).count(), 0);
}

/// With hidden objects left out of the file, a hidden instance stays an instance, but for one in a
/// hidden layer, which the file holds.
#[test]
fn hidden_instances_that_are_left_out_are_not_expanded() {
    for (layer_visible, left_out) in [(true, true), (false, false)] {
        let mut d = dressed_symbol();
        let mut hidden = instance(&mut d, "S", Affine::IDENTITY);
        hidden.visible = false;
        let id = hidden.id;
        let mut l = layer(&mut d, "Art", vec![hidden]);
        l.visible = layer_visible;
        d.layers = vec![Arc::new(l)];
        expand_appearances(&mut d, HiddenObjects::Omit);
        assert_eq!(is_instance(d.node(id).unwrap()), left_out, "layer visible: {layer_visible}");
    }
}

#[test]
fn a_hidden_symbol_root_that_is_an_instance_expands_with_omit() {
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, 0.0, 0.0, two_fills(RED, GREEN));
    symbol(&mut d, "Inner", art);
    let mut root = instance(&mut d, "Inner", Affine::IDENTITY);
    root.visible = false;
    symbol(&mut d, "Outer", root);
    let outer = instance(&mut d, "Outer", Affine::IDENTITY);
    let l = layer(&mut d, "Art", vec![outer]);
    d.layers = vec![Arc::new(l)];

    let (_, symbols) = expand_appearances(&mut d, HiddenObjects::Omit);
    assert_eq!((symbols.any, symbols.left), (true, false));
    assert_eq!(count(&d, is_instance), 0);
    assert_eq!(places(&d, RED), [(0, 0)]);
    assert_eq!(places(&d, GREEN), [(0, 0)]);
}

#[test]
fn each_symbol_instance_expands_on_the_page_halftone_grid() {
    let mut d = Document::new(200.0, 100.0);
    let mut art = square(&mut d, 0.0, 0.0, filled(RED));
    art.appearance.effects.push(effect("addon.color.halftone", json!({"frequency": 36, "angle": 0})));
    symbol(&mut d, "S", art);
    // The screen step is 2 pt, so the placements land at different phases of the grid.
    let instances = [0.0, 21.0].map(|x| instance(&mut d, "S", Affine::translate((x, 0.0))));
    let l = layer(&mut d, "Art", instances.to_vec());
    d.layers = vec![Arc::new(l)];

    let mut both = d.clone();
    expand_appearances(&mut both, HiddenObjects::Layer);
    let paths = |doc: &Document, id| {
        let mut paths = vec![];
        doc.node(id).unwrap().walk(&mut |n| {
            if let Some(path) = n.path_data() {
                paths.push(path.clone());
            }
        });
        paths
    };
    for inst in instances {
        let id = inst.id;
        let mut only = d.clone();
        *Arc::make_mut(&mut only.layers[0]).children_mut().unwrap() = vec![Arc::new(inst)];
        expand_appearances(&mut only, HiddenObjects::Layer);
        let expected = paths(&only, id);
        assert!(expected.iter().any(|path| path.subpaths.len() > 1), "the expanded dots");
        assert_eq!(paths(&both, id), expected);
    }
}

/// Another instance whose Drop Shadow no longer fits keeps the other appearances of its art.
#[test]
fn an_instance_past_the_raster_limits_keeps_its_fills() {
    let mut d = Document::new(200.0, 100.0);
    let mut shadow = square(&mut d, 0.0, 0.0, filled(RED));
    shadow.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0})));
    let fills = square(&mut d, 0.0, 50.0, two_fills(GREEN, BLUE));
    let art = Node::group(d.alloc_id(), vec![Arc::new(shadow), Arc::new(fills)]);
    symbol(&mut d, "S", art);
    let placed: Vec<_> = (0..1_025).map(|_| instance(&mut d, "S", Affine::IDENTITY)).collect();
    let l = layer(&mut d, "Art", placed);
    d.layers = vec![Arc::new(l)];
    let (raster, symbols) = expand_appearances(&mut d, HiddenObjects::Layer);
    assert_eq!((raster.left, symbols.left), (1, false));
    assert_eq!(count(&d, |n| matches!(n.kind, NodeKind::Image(_))), 1_024);
    assert_eq!((places(&d, GREEN).len(), places(&d, BLUE).len()), (1_025, 1_025));
}

/// A hidden layer keeps its hidden objects. The nesting limit applies even when a shallower
/// expansion of the same symbol succeeds first.
#[test]
fn hidden_layers_keep_hidden_instances_and_nested_expansion_stops_at_the_limit() {
    let mut d = dressed_symbol();
    let mut inside = instance(&mut d, "S", Affine::IDENTITY);
    inside.visible = false;
    let art = Node::group(d.alloc_id(), vec![Arc::new(inside)]);
    symbol(&mut d, "Outer", art);
    let mut layers = vec![];
    for visible in [true, false] {
        let outer = instance(&mut d, "Outer", Affine::IDENTITY);
        let mut l = layer(&mut d, "Art", vec![outer]);
        l.visible = visible;
        layers.push(Arc::new(l));
    }
    d.layers = layers;
    expand_appearances(&mut d, HiddenObjects::Omit);
    let instances = |l: &Node| {
        let mut found = 0;
        l.walk(&mut |n| found += usize::from(is_instance(n)));
        found
    };
    assert_eq!((instances(&d.layers[0]), instances(&d.layers[1])), (1, 0));

    let (mut d, _) = doubling_symbols(9);
    let first = instance(&mut d, "S7", Affine::IDENTITY);
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().insert(0, Arc::new(first));
    expand_appearances(&mut d, HiddenObjects::Layer);
    assert_eq!(count(&d, is_instance), 256);
}

/// The symbols on a layer at opacity 0, which the writer leaves out, are not expanded.
#[test]
fn symbols_on_a_clear_layer_are_not_expanded() {
    let mut d = dressed_symbol();
    let inst = instance(&mut d, "S", Affine::IDENTITY);
    let mut l = layer(&mut d, "Art", vec![inst]);
    l.opacity = 0.0;
    d.layers = vec![Arc::new(l)];
    let (_, symbols) = expand_appearances(&mut d, HiddenObjects::Layer);
    assert_eq!((symbols.any, symbols.left), (false, false));
    assert_eq!(count(&d, is_instance), 1);
}

#[test]
fn nested_instances_give_back_the_room_of_the_replaced_node() {
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, 0.0, 0.0, two_fills(RED, GREEN));
    symbol(&mut d, "Inner", art);
    let inner = instance(&mut d, "Inner", Affine::IDENTITY);
    symbol(&mut d, "Outer", inner);
    let outer = instance(&mut d, "Outer", Affine::IDENTITY);
    d.layers = vec![Arc::new(layer(&mut d, "Art", vec![outer]))];
    let (_, placed) = place_within(&mut d, symbols::Limits { placed: 3, ..symbols::Limits::FILE });
    assert_eq!((placed.any, placed.left), (true, false));
    assert_eq!(count(&d, is_instance), 0);
    assert_eq!(d.layers[0].count_with_masks() - 1, 3);
}
