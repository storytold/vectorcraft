//! Expand Appearance in knockout groups: an object's shadow stays under its members that knock each
//! other out, and an object that expands stays one element of the knockout group around it.

use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer, Knockout, Node, NodeKind, StrokeLayer};
use vectorcraft_render::Rendered;

use crate::*;

/// A 200 × 200 document whose raster effects become images at 72 ppi.
pub(super) fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.edit("Raster Effects", |d, _| {
        d.raster_effects_ppi = 72.0;
        Ok(())
    })
    .unwrap();
    s
}

pub(super) fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

pub(super) fn made(s: &mut Session, id: &str, p: Value) -> NodeId {
    NodeId(run(s, id, p)["id"].as_u64().unwrap())
}

pub(super) fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    s.edit("Change", |d, _| {
        f(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

pub(super) fn select(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
}

fn child_ids(n: &Node) -> Vec<NodeId> {
    n.children().unwrap().iter().map(|c| c.id).collect()
}

/// Expand Appearance of object `id`, selected, or of layer `id`, targeted.
pub(super) fn expand(s: &mut Session, id: NodeId) -> Value {
    if node(s, id).is_layer() {
        run(s, "layer.target", json!({"id": id.0}));
    } else {
        select(s, &[id]);
    }
    run(s, "effect.expandAppearance", json!({}))
}

fn set_knockout(s: &mut Session, id: NodeId) {
    run(s, "transparency.set", json!({"ids": [id.0], "knockout": "on"}));
}

/// The artboard on white, one pixel for each point.
pub(super) fn render(s: &Session) -> Rendered {
    render_document(&s.doc().unwrap().doc)
}

fn render_document(d: &vectorcraft_doc::Document) -> Rendered {
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(d, 200, 200, craft_geom::Affine::IDENTITY, &opts)
}

/// Pixels whose color differs by more than 16 in a channel.
pub(super) fn differing(a: &Rendered, b: &Rendered) -> usize {
    let (a, b) = (a.pixels.as_chunks::<4>().0, b.pixels.as_chunks::<4>().0);
    a.iter().zip(b).filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 16)).count()
}

/// A square of side `side` at (`at`, `at`) with a solid fill.
pub(super) fn square(s: &mut Session, at: u32, side: u32, color: Color) -> NodeId {
    let id = made(s, "shape.rectangle", json!({"x": at, "y": at, "width": side, "height": side}));
    change(s, id, |n| n.appearance = Appearance::basic(Paint::solid(color), Paint::None, 0.0).into());
    id
}

fn group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    made(s, "object.group", json!({}))
}

/// A red square from 10 to 110 and a blue one from 60 to 160, both at 50% opacity.
fn translucent_squares(s: &mut Session) -> [NodeId; 2] {
    let pair = [square(s, 10, 100, Color::rgb(1.0, 0.0, 0.0)), square(s, 60, 100, Color::rgb(0.0, 0.0, 1.0))];
    run(s, "transparency.set", json!({"ids": pair.map(|id| id.0), "opacity": 50}));
    pair
}

/// A group of the [`translucent_squares`].
fn translucent_pair(s: &mut Session) -> (NodeId, [NodeId; 2]) {
    let pair = translucent_squares(s);
    (group(s, &pair), pair)
}

/// `art` in a clip group whose clipping path is a compound path: a square from 5 to 165 and a small one
/// beside the art. Returns the clip group and the compound path.
fn clipped_by_a_compound_path(s: &mut Session, art: NodeId) -> (NodeId, NodeId) {
    let squares = [square(s, 5, 160, Color::BLACK), square(s, 185, 10, Color::BLACK)];
    select(s, &squares);
    let mask = made(s, "object.compoundPath.make", json!({}));
    select(s, &[art, mask]);
    (made(s, "object.clippingMask.make", json!({})), mask)
}

/// Give `id` a hard black Drop Shadow, 20 pt to the right and down.
pub(super) fn cast_shadow(s: &mut Session, id: NodeId) {
    let params = json!({"x": 20, "y": 20, "blur": 0, "opacity": 100, "mode": "normal"});
    run(s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "stylize.dropShadow", "params": params}));
}

/// The red square alone shows at (20, 20), and over its shadow at (50, 50).
fn shadow_shows_through(r: &Rendered) -> bool {
    r.pixel(50, 50)[1] < r.pixel(20, 20)[1]
}

#[test]
fn an_expanded_knockout_groups_shadow_shows_through_its_members() {
    let mut s = session();
    let (id, pair) = translucent_pair(&mut s);
    set_knockout(&mut s, id);
    cast_shadow(&mut s, id);
    let before = render(&s);
    assert!(shadow_shows_through(&before));
    let (layers, undo) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
    run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
    let n = node(&s, id);
    let [image, members] = n.children().unwrap().as_slice() else { panic!("the shadow and the members") };
    assert!(matches!(image.kind, NodeKind::Image(_)), "{}", image.kind_label());
    assert_eq!((n.knockout, members.knockout), (Knockout::Off, Knockout::On));
    assert_eq!(child_ids(members), pair);
    let diff = differing(&before, &render(&s));
    assert!(diff < 150, "{diff} pixels differ");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, layers);
}

/// The steps of a blend knock each other out by its own setting or by that of the group around it.
#[test]
fn an_expanded_blends_shadow_shows_through_its_steps() {
    for in_knockout_group in [false, true] {
        let what = format!("in a knockout group: {in_knockout_group}");
        let mut s = session();
        let pair = translucent_squares(&mut s);
        select(&mut s, &pair);
        let id = made(&mut s, "object.blend.make", json!({"spacing": "steps", "steps": 1}));
        cast_shadow(&mut s, id);
        if in_knockout_group {
            change(&mut s, id, |n| n.knockout = Knockout::Neutral);
            let around = group(&mut s, &[id]);
            set_knockout(&mut s, around);
        } else {
            change(&mut s, id, |n| n.knockout = Knockout::On);
        }
        let before = render(&s);
        assert!(shadow_shows_through(&before), "{what}");
        expand(&mut s, id);
        let n = node(&s, id);
        let [image, blend] = n.children().unwrap().as_slice() else { panic!("{what}: the shadow and the blend") };
        assert!(matches!(image.kind, NodeKind::Image(_)), "{what}: {}", image.kind_label());
        assert!(matches!(blend.kind, NodeKind::Blend { .. }), "{what}: {}", blend.kind_label());
        let outer = if in_knockout_group { Knockout::Off } else { Knockout::Neutral };
        assert_eq!((n.knockout, blend.knockout), (outer, Knockout::On), "{what}");
        let diff = differing(&before, &render(&s));
        assert!(diff < 150, "{what}: {diff} pixels differ");
    }
}

#[test]
fn an_expanded_knockout_layers_shadow_shows_through_its_members() {
    let mut s = session();
    let pair = translucent_squares(&mut s);
    let layer = s.doc().unwrap().doc.layers[0].id;
    change(&mut s, layer, |n| n.knockout = Knockout::On);
    cast_shadow(&mut s, layer);
    let before = render(&s);
    assert!(shadow_shows_through(&before));
    expand(&mut s, layer);
    let n = node(&s, layer);
    let [image, members] = n.children().unwrap().as_slice() else { panic!("the shadow and the members") };
    assert!(matches!(image.kind, NodeKind::Image(_)), "{}", image.kind_label());
    assert_eq!((n.knockout, members.knockout), (Knockout::Off, Knockout::On));
    assert_eq!(child_ids(members), pair);
    let diff = differing(&before, &render(&s));
    assert!(diff < 150, "{diff} pixels differ");
}

/// A layer with a sublayer, a layer whose clipping path paints and a live group keep their members where
/// they are: the image goes below them in the same knockout group.
#[test]
fn layers_of_layers_painted_clips_and_live_groups_keep_their_members_beside_the_shadow() {
    for kind in ["layer with a sublayer", "layer with a painted clipping path", "Live Paint group"] {
        let mut s = session();
        let pair = translucent_squares(&mut s);
        let layer = s.doc().unwrap().doc.layers[0].id;
        let id = match kind {
            "layer with a sublayer" => {
                s.edit("Nest", |d, _| {
                    let id = d.alloc_id();
                    let n = d.node_mut(layer).unwrap();
                    let mut sublayer = n.clone();
                    sublayer.id = id;
                    *n.children_mut().unwrap() = vec![Arc::new(sublayer)];
                    Ok(())
                })
                .unwrap();
                layer
            }
            "layer with a painted clipping path" => {
                let mask = square(&mut s, 5, 160, Color::BLACK);
                run(&mut s, "layer.clippingMask.toggle", json!({"id": layer.0}));
                change(&mut s, mask, |n| n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into());
                layer
            }
            _ => {
                select(&mut s, &pair);
                made(&mut s, "livePaint.make", json!({}))
            }
        };
        change(&mut s, id, |n| n.knockout = Knockout::On);
        cast_shadow(&mut s, id);
        let members = child_ids(&node(&s, id));
        expand(&mut s, id);
        let n = node(&s, id);
        let image = &n.children().unwrap()[0];
        assert!(matches!(image.kind, NodeKind::Image(_)), "{kind}: {}", image.kind_label());
        assert_eq!((n.knockout, &child_ids(&n)[1..]), (Knockout::On, members.as_slice()), "{kind}");
    }
}

/// The stroke of a clipping path paints over the art of its clip group, which stays one element of the
/// knockout group around it.
#[test]
fn an_expanded_clip_group_stays_one_element_with_its_clipping_paths_stroke() {
    let mut s = session();
    let (pair, _) = translucent_pair(&mut s);
    let (clip, mask) = clipped_by_a_compound_path(&mut s, pair);
    change(&mut s, mask, |n| {
        let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
        stroked.stroke_mut().unwrap().opacity = 0.5;
        n.appearance = stroked.into();
    });
    let around = group(&mut s, &[clip]);
    set_knockout(&mut s, around);
    let before = render(&s);
    let [red, green, ..] = before.pixel(12, 50);
    assert!(red > green, "the red square shows through the stroke: {red}, {green}");
    expand(&mut s, clip);
    let n = node(&s, clip);
    let [inner, _stroke] = n.children().unwrap().as_slice() else { panic!("the clipped art and the stroke") };
    assert_eq!((n.knockout, inner.clips(), inner.knockout), (Knockout::Off, true, Knockout::On));
    let diff = differing(&before, &render(&s));
    assert!(diff < 150, "{diff} pixels differ");
}

/// The art of an opacity mask takes no part in a page that is a knockout group.
#[test]
fn brush_art_in_an_opacity_mask_takes_no_knockout_from_the_page() {
    let mut s = session();
    let brushed = |s: &mut Session, at: u32| {
        let id = square(s, at, 30, Color::BLACK);
        change(s, id, |n| n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into());
        run(s, "brush.apply", json!({"name": "10 pt. Oval", "ids": [id.0]}));
        id
    };
    let used = brushed(&mut s, 20);
    let masked = square(&mut s, 100, 60, Color::BLACK);
    let mask = brushed(&mut s, 115);
    select(&mut s, &[masked, mask]);
    run(&mut s, "transparency.makeOpacityMask", json!({}));
    run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
    run(&mut s, "brush.delete", json!({"name": "10 pt. Oval", "expandStrokes": true}));
    assert_eq!(node(&s, used).knockout, Knockout::Off, "the page makes the object an element of a knockout group");
    let mut groups = vec![];
    let masked = node(&s, masked);
    masked.extras().mask.as_ref().unwrap().art.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Group { .. }) {
            groups.push(n.knockout);
        }
    });
    assert!(!groups.is_empty(), "the stroke became the art of its brush");
    assert_eq!(groups.iter().filter(|knockout| **knockout == Knockout::Off).count(), 0, "{groups:?}");
}

/// A group that is neutral to knockout takes it from the group around it or from the page, and so does its
/// shadow. The parts of a symbol instance with a shadow never knock each other out.
#[test]
fn an_expanded_neutral_object_in_a_knockout_group_keeps_its_shadow() {
    for kind in ["group", "clip group", "symbol instance"] {
        for page in [false, true] {
            let what = format!("{kind}, on a knockout page: {page}");
            let mut s = session();
            let (pair, _) = translucent_pair(&mut s);
            let id = match kind {
                "group" => pair,
                "clip group" => {
                    let mask = square(&mut s, 5, 160, Color::BLACK);
                    run(&mut s, "select.set", json!({"ids": [pair.0, mask.0]}));
                    made(&mut s, "object.clippingMask.make", json!({}))
                }
                _ => {
                    run(&mut s, "select.set", json!({"ids": [pair.0]}));
                    made(&mut s, "symbol.new", json!({"name": "Pair"}))
                }
            };
            cast_shadow(&mut s, id);
            if page {
                run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
            } else {
                let around = group(&mut s, &[id]);
                set_knockout(&mut s, around);
            }
            assert_eq!(node(&s, id).knockout, Knockout::Neutral, "{what}");
            let before = render(&s);
            assert!(shadow_shows_through(&before), "{what}");
            run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
            let n = node(&s, id);
            let [image, members] = n.children().unwrap().as_slice() else { panic!("{what}: the shadow and the members") };
            assert!(matches!(image.kind, NodeKind::Image(_)), "{what}: {}", image.kind_label());
            let inside = if kind == "symbol instance" { Knockout::Neutral } else { Knockout::On };
            assert_eq!((n.knockout, members.knockout), (Knockout::Off, inside), "{what}");
            let diff = differing(&before, &render(&s));
            assert!(diff < 150, "{what}: {diff} pixels differ");
        }
    }
}

/// The document with its blurs as images. None stays an effect in the layers, the opacity masks or the
/// symbols.
fn with_blurs_as_images(s: &Session, what: &str) -> vectorcraft_doc::Document {
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).expect("the blur becomes an image");
    let (mut blurs, mut images) = (0, 0);
    for art in flat.layers.iter().chain(flat.symbols.iter().map(|symbol| &symbol.art)) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            blurs += n.appearance.effects.iter().filter(|e| e.id == "blur.gaussian").count();
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
        });
    }
    assert_eq!((blurs, images > 0), (0, true), "{what}: {images} images");
    flat
}

/// For an output that has no raster effects, the image of an effect is made with the knockout of the place
/// where its object is drawn: that of the page or of the group around the object. A symbol instance is one
/// element there, whose art takes none.
#[test]
fn an_effect_image_takes_the_knockout_of_the_place_it_is_drawn_in() {
    // Whether the page is a knockout group, the setting of the group around the object, and whether the
    // members of a group there knock each other out.
    let places = [(false, None, false), (true, None, true), (true, Some("off"), false), (false, Some("on"), true)];
    for symbol in [false, true] {
        for (page, around, knocked_out) in places {
            let what = format!("in a symbol: {symbol}, on a knockout page: {page}, in a group: {around:?}");
            let mut s = session();
            let (pair, _) = translucent_pair(&mut s);
            run(&mut s, "effect.apply", json!({"ids": [pair.0], "item": null, "effect": "blur.gaussian", "params": {"radius": 2}}));
            let mut id = pair;
            if symbol {
                let art = Arc::new(node(&s, pair));
                select(&mut s, &[pair]);
                id = made(&mut s, "symbol.new", json!({"name": "Pair"}));
                // At full size, the instance does not enlarge the image of the blur.
                s.edit("Full Size", |d, _| {
                    d.symbols.iter_mut().find(|symbol| symbol.name == "Pair").unwrap().art = art;
                    let NodeKind::SymbolInstance { xf, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("the instance") };
                    *xf = Default::default();
                    Ok(())
                })
                .unwrap();
            }
            if let Some(knockout) = around {
                let around = group(&mut s, &[id]);
                run(&mut s, "transparency.set", json!({"ids": [around.0], "knockout": knockout}));
            }
            if page {
                run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
            }
            // The blue square lies on the red one here, or on the white page alone.
            let drawn = render(&s);
            assert_eq!(drawn.pixel(85, 85)[1] > 96, knocked_out && !symbol, "{what}: {:?}", drawn.pixel(85, 85));
            let diff = differing(&drawn, &render_document(&with_blurs_as_images(&s, &what)));
            assert!(diff < 150, "{what}: {diff} pixels differ");
        }
    }
}

/// The image of an effect in the art of an opacity mask takes no knockout from the page.
#[test]
fn an_effect_image_in_an_opacity_mask_takes_no_knockout_from_the_page() {
    let mut s = session();
    let masked = square(&mut s, 0, 200, Color::BLACK);
    // A mask shows its art's luminance, so the two squares are white and black.
    let squares = [square(&mut s, 10, 100, Color::WHITE), square(&mut s, 60, 100, Color::BLACK)];
    run(&mut s, "transparency.set", json!({"ids": squares.map(|id| id.0), "opacity": 50}));
    let pair = group(&mut s, &squares);
    run(&mut s, "effect.apply", json!({"ids": [pair.0], "item": null, "effect": "blur.gaussian", "params": {"radius": 2}}));
    select(&mut s, &[masked, pair]);
    run(&mut s, "transparency.makeOpacityMask", json!({}));
    let normal = render(&s);
    let (both, black) = (normal.pixel(85, 85)[0], normal.pixel(140, 140)[0]);
    assert!(black.saturating_sub(both) > 16, "the white square shows through the black one: {both}, {black}");
    run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
    assert_eq!(differing(&normal, &render(&s)), 0, "the page does not change the mask on the canvas");
    let diff = differing(&normal, &render_document(&with_blurs_as_images(&s, "in an opacity mask")));
    assert!(diff < 150, "{diff} pixels differ");
}

/// The art of an opacity mask or a pattern that is being edited takes no part in a page that is a knockout
/// group.
#[test]
fn art_that_is_edited_apart_from_a_knockout_page_expands_without_knockout() {
    for pattern in [false, true] {
        let what = format!("in a pattern: {pattern}");
        let mut s = session();
        run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
        let base = square(&mut s, 0, 200, Color::BLACK);
        select(&mut s, &[base]);
        if pattern {
            run(&mut s, "object.pattern.make", json!({"name": "Tile"}));
        } else {
            run(&mut s, "transparency.makeOpacityMask", json!({"ids": [base.0]}));
        }
        let (id, pair) = translucent_pair(&mut s);
        cast_shadow(&mut s, id);
        let d = &s.doc().unwrap().doc;
        let edited = if pattern { d.pattern_edit.as_ref().unwrap().layer } else { d.mask_edit.unwrap().layer };
        assert_eq!(d.layer_of(id), Some(edited), "{what}");
        expand(&mut s, id);
        let n = node(&s, id);
        let image = &n.children().unwrap()[0];
        assert!(matches!(image.kind, NodeKind::Image(_)), "{what}: {}", image.kind_label());
        assert_eq!((n.knockout, &child_ids(&n)[1..]), (Knockout::Neutral, pair.as_slice()), "{what}");
    }
}

/// The fills of a path blend with each other in a knockout group, and still do as objects of their own.
#[test]
fn an_expanded_path_stays_one_element_of_a_knockout_group() {
    for shadow in [false, true] {
        let mut s = session();
        let id = square(&mut s, 40, 80, Color::rgb(1.0, 1.0, 0.0));
        let mut cyan = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
        cyan.blend = BlendMode::Multiply;
        s.edit("Appearance", |d, _| {
            d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Fill(cyan));
            Ok(())
        })
        .unwrap();
        if shadow {
            cast_shadow(&mut s, id);
        }
        let around = group(&mut s, &[id]);
        set_knockout(&mut s, around);
        let before = render(&s);
        let [red, green, ..] = before.pixel(80, 80);
        assert!(red < green, "the cyan fill multiplies with the yellow one: {red}, {green}");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        assert_eq!(node(&s, id).knockout, Knockout::Off, "with a shadow: {shadow}");
        let diff = differing(&before, &render(&s));
        assert!(diff < 150, "with a shadow: {shadow}: {diff} pixels differ");
    }
}

/// A fill or stroke that a group has of its own at 50% opacity shows the members under it where they knock
/// each other out, and still does as an object among them. `inherited` is a neutral setting in a group whose
/// own is On.
#[test]
fn a_see_through_fill_or_stroke_of_a_knockout_group_shows_the_members_after_it_expands() {
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let fill = FillLayer { opacity: 0.5, ..FillLayer::new(blue.clone()) };
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 8}), visible: true };
    for (what, item) in [
        ("fill", AppearanceItem::Fill(fill.clone())),
        ("stroke", AppearanceItem::Stroke(StrokeLayer { opacity: 0.5, ..StrokeLayer::new(blue, 30.0) })),
        ("fill with an effect", AppearanceItem::Fill(FillLayer { effects: vec![offset], ..fill })),
    ] {
        for inherited in [false, true] {
            let what = format!("{what}, inherited: {inherited}");
            let mut s = session();
            let red = square(&mut s, 40, 80, Color::rgb(1.0, 0.0, 0.0));
            let id = group(&mut s, &[red]);
            let knocking_out = if inherited { group(&mut s, &[id]) } else { id };
            set_knockout(&mut s, knocking_out);
            change(&mut s, id, |n| n.appearance.items.push(item.clone()));
            let before = render(&s);
            let [red, green, ..] = before.pixel(45, 45);
            assert!(red < 200 && green < 64, "{what}: the square shows through the blue paint, and the page does not: {red}, {green}");
            run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
            let n = node(&s, id);
            assert!(n.appearance.items.is_empty(), "{what}: it is an object now");
            assert_eq!(n.children().map(|c| c.len()), Some(2), "{what}");
            let diff = differing(&before, &render(&s));
            assert!(diff < 150, "{what}: {diff} pixels differ");
        }
    }
}

/// A path whose one visible fill or stroke has 50% opacity shows the square under it in a knockout group, and
/// so does the art that Object > Expand and Outline Stroke make of it.
#[test]
fn a_path_with_one_see_through_paint_shows_what_is_under_it_after_object_expand() {
    let gradient = || {
        let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#0040ff"}]);
        json!({"gradient": {"kind": "linear", "stops": stops}})
    };
    for (what, command) in [("gradient fill", "object.expand"), ("gradient stroke", "object.expand"), ("brush", "object.path.outlineStroke")] {
        let mut s = session();
        let red = square(&mut s, 40, 80, Color::rgb(1.0, 0.0, 0.0));
        let id = square(&mut s, 60, 80, Color::rgb(0.0, 0.0, 1.0));
        select(&mut s, &[id]);
        let item = if what == "gradient fill" {
            run(&mut s, "paint.setFill", gradient());
            0
        } else {
            run(&mut s, "paint.setFill", json!({"none": true}));
            run(&mut s, "paint.setStroke", if what == "brush" { json!({"color": "#0000ff"}) } else { gradient() });
            run(&mut s, "stroke.set", json!({"weight": 30}));
            if what == "brush" {
                run(&mut s, "brush.apply", json!({"name": "Leaves"}));
            }
            1
        };
        run(&mut s, "transparency.set", json!({"ids": [id.0], "item": item, "opacity": 50}));
        let around = group(&mut s, &[red, id]);
        set_knockout(&mut s, around);
        let before = render(&s);
        let [red, green, ..] = before.pixel(65, 80);
        assert!(red < 200 && green < 100, "{what}: the square shows through the paint, and the page does not: {red}, {green}");
        select(&mut s, &[id]);
        run(&mut s, command, json!({}));
        assert!(!matches!(node(&s, around).children().unwrap()[1].kind, NodeKind::Path { .. }), "{what}: {command} makes other art of it");
        let diff = differing(&before, &render(&s));
        assert!(diff < 150, "{what}: {command}: {diff} pixels differ");
    }
}

/// The result names the objects that expand, also where the members of a knockout group move into a group
/// of their own and the clip group around them gives its art new ids.
#[test]
fn expanding_a_knockout_group_with_a_shadow_names_the_members_that_expand() {
    let mut s = session();
    let (id, [first, _]) = translucent_pair(&mut s);
    set_knockout(&mut s, id);
    cast_shadow(&mut s, id);
    let green = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    change(&mut s, first, |n| n.appearance.items.push(AppearanceItem::Fill(green)));
    let (clip, mask) = clipped_by_a_compound_path(&mut s, id);
    run(&mut s, "effect.apply", json!({"ids": [mask.0], "item": null, "effect": "path.offsetPath", "params": {"offset": 3}}));
    let out = run(&mut s, "effect.expandAppearance", json!({"ids": [clip.0]}));
    let ids: Vec<NodeId> = out["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert_eq!([id, first, mask].map(|id| ids.contains(&id)), [true; 3], "{ids:?}");
    let images = ids.iter().filter(|id| matches!(node(&s, **id).kind, NodeKind::Image(_))).count();
    assert_eq!(images, 0, "{ids:?}");
}
