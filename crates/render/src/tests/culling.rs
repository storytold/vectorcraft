//! The members of a large group or layer that a frame looks at: those in view (#1172).

use std::sync::Arc;

use craft_geom::shapes;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeKind};

use crate::node_checks::LOOKED_AT;
use crate::renderer::MANY;
use crate::*;

/// Squares in view of a 40×40 frame, overlapping.
const NEAR: usize = 20;

/// A view of everything the tests draw, in 40×40 pixels or a little more.
const ALL: Affine = Affine::scale(0.1);

/// A square of `size` points at (`x`, `y`) in a colour of its own.
fn square(d: &mut Document, x: f64, y: f64, size: f64) -> Node {
    let id = d.alloc_id();
    let c = |k: u64| (id.0 * k % 17) as f32 / 16.0;
    let fill = Paint::solid(Color::rgb(c(3), c(5), c(7)));
    Node::path(id, shapes::rectangle(Rect::new(x, y, x + size, y + size)), Appearance::basic(fill, Paint::None, 0.0))
}

/// [`NEAR`] squares in view, spread through the stacking order of `away` squares out of view.
fn squares(d: &mut Document, away: usize) -> Vec<Arc<Node>> {
    let mut out = vec![];
    for i in 0..away {
        out.push(Arc::new(square(d, 200.0 + (i % 50) as f64 * 5.0, (i / 50) as f64 * 5.0, 4.0)));
        if i % (away / NEAR) == 0 {
            // Every few of them in stacking order is near the origin, where a closer view looks.
            let at = (i / (away / NEAR) * 7 % NEAR) as f64 * 1.5;
            out.push(Arc::new(square(d, at, at, 6.0)));
        }
    }
    out
}

/// A clipping path over everything the tests draw.
fn clipping_path(d: &mut Document) -> Arc<Node> {
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 990.0, 990.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut n.kind {
        *clipping = true;
    }
    Arc::new(n)
}

/// `d` with one group of `members` on its layer: a clip group with `clip`.
fn in_group(mut d: Document, members: Vec<Arc<Node>>, clip: bool) -> Document {
    let mut children = if clip { vec![clipping_path(&mut d)] } else { vec![] };
    children.extend(members);
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Group { children, clip })).unwrap();
    d
}

/// A document of [`squares`] in a group, or in a clip group with `clip`.
fn document(away: usize, clip: bool) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let members = squares(&mut d, away);
    in_group(d, members, clip)
}

/// A document of [`squares`] on its layer, in no group.
fn layer(away: usize) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let (id, members) = (d.layers[0].id, squares(&mut d, away));
    if let NodeKind::Layer { children, .. } = &mut d.node_mut(id).unwrap().kind {
        *children = members;
    }
    d
}

/// The members of the group of `d`.
fn members(d: &Document) -> &[Arc<Node>] {
    d.layers[0].children().and_then(|c| c[0].children()).unwrap()
}

#[test]
fn a_still_frame_looks_at_as_many_objects_however_many_are_out_of_view() {
    let outline = RenderOptions { outline: true, ..Default::default() };
    for (what, make, opts) in [
        ("group", (|away| document(away, false)) as fn(usize) -> Document, RenderOptions::default()),
        ("clip group", |away| document(away, true), RenderOptions::default()),
        ("group in Outline view", |away| document(away, false), outline.clone()),
        ("clip group in Outline view", |away| document(away, true), outline),
        ("layer", layer, RenderOptions::default()),
    ] {
        let looked_at = |away: usize| {
            let d = make(away);
            let mut r = Renderer::new();
            // The first frames find where the members are.
            for _ in 0..3 {
                r.render(&d, 40, 40, Affine::IDENTITY, &opts);
            }
            LOOKED_AT.set(0);
            r.render(&d, 40, 40, Affine::IDENTITY, &opts);
            LOOKED_AT.get()
        };
        assert_eq!(looked_at(800), looked_at(100), "{what}: objects looked at with 800 out of view, and with 100");
    }
}

/// Objects that a frame draws, or leaves out, by more than where their own shape is.
fn others(d: &mut Document) -> Vec<Arc<Node>> {
    // Out of view, with a stroke or a shadow that reaches into it.
    let mut stroked = square(d, 60.0, 5.0, 4.0);
    *stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 50.0);
    let mut shadowed = square(d, 60.0, 25.0, 8.0);
    let params = serde_json::json!({"x": -30, "y": 0, "blur": 2, "opacity": 75});
    shadowed.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    // Blends with the art below its group.
    let mut multiplied = square(d, 20.0, 2.0, 9.0);
    multiplied.blend = BlendMode::Multiply;
    let mut hidden = square(d, 0.0, 20.0, 9.0);
    hidden.visible = false;
    // Guides and template layers are drawn in some views only.
    let guides = [2.0, 300.0].map(|x| {
        let mut n = square(d, x, 30.0, 6.0);
        if let NodeKind::Path { guide, .. } = &mut n.kind {
            *guide = true;
        }
        n
    });
    let templates = [10.0, 300.0].map(|x| {
        let art = square(d, x, 30.0, 6.0);
        template_layer(d, art)
    });
    let groups = [4.0, 300.0].map(|x| {
        let pair = [0.0, 4.0].map(|y| Arc::new(square(d, x, y, 6.0)));
        Node::group(d.alloc_id(), pair.to_vec())
    });
    let empty = Node::group(d.alloc_id(), vec![]);
    [stroked, shadowed, multiplied, hidden, empty].into_iter().chain(guides).chain(templates).chain(groups).map(Arc::new).collect()
}

/// A template layer of `art`.
fn template_layer(d: &mut Document, art: Node) -> Node {
    let mut n = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
    if let NodeKind::Layer { children, template, .. } = &mut n.kind {
        (*children, *template) = (vec![Arc::new(art)], true);
    }
    n
}

#[test]
fn a_large_group_draws_what_its_members_draw_in_small_ones() {
    let mut d = Document::new(100.0, 100.0);
    let before = [others(&mut d), squares(&mut d, 80)].concat();
    // One of the squares out of view moves into it.
    let mut after = before.clone();
    let far = before.len() - 1;
    after[far] = Arc::new(Node { id: before[far].id, ..square(&mut d, 25.0, 12.0, 9.0) });
    // Art below the group, which one of its members blends with.
    let below = square(&mut d, 15.0, 0.0, 20.0);
    let (near, closer, away) = (Affine::IDENTITY, Affine::scale(4.0), Affine::translate((5_000.0, 0.0)));
    let frames =
        [(0, near), (0, near), (0, closer), (0, ALL), (0, away), (0, away), (0, away), (0, away), (0, near), (1, near), (1, near), (0, near)];
    let screen = RenderOptions { background: Some([250, 200, 150, 255]), ..Default::default() };
    for (what, opts) in [
        ("Preview", screen.clone()),
        ("Outline", RenderOptions { outline: true, ..screen.clone() }),
        ("Preview without guides and templates", RenderOptions { hide_guides: true, hide_templates: true, ..screen }),
    ] {
        for (kind, clip, opacity) in [("group", false, 1.0), ("translucent group", false, 0.5), ("clip group", true, 1.0)] {
            let grouped = |d: &Document, members: Vec<Arc<Node>>| {
                let mut d = in_group(d.clone(), members, clip);
                let (layer, group) = (d.layers[0].id, d.layers[0].children().unwrap()[0].id);
                d.node_mut(group).unwrap().opacity = opacity;
                d.insert(Some(layer), 0, below.clone()).unwrap();
                d
            };
            let docs = [&before, &after].map(|all| {
                let mut d = d.clone();
                // A frame looks at every member of a group of fewer than `MANY`.
                let small = all.chunks(MANY - 1).map(|some| Arc::new(Node::group(d.alloc_id(), some.to_vec()))).collect();
                (grouped(&d, all.clone()), grouped(&d, small))
            });
            let (mut one, mut each) = (Renderer::new(), Renderer::new());
            for (i, (version, view)) in frames.into_iter().enumerate() {
                let (large, small) = &docs[version];
                let (got, want) = (one.render(large, 40, 40, view, &opts), each.render(small, 40, 40, view, &opts));
                assert!(got.pixels == want.pixels, "{what}, {kind}: the pixels of frame {i}");
                assert_eq!(one.stats.culled, each.stats.culled, "{what}, {kind}: the objects culled in frame {i}");
            }
        }
    }
}

#[test]
fn objects_out_of_view_in_a_large_group_keep_their_paths() {
    let outline = RenderOptions { outline: true, ..Default::default() };
    for (view, opts) in [("Preview", RenderOptions::default()), ("Outline view", outline)] {
        for clip in [false, true] {
            let mut first = document(100, clip);
            if opts.outline {
                // Out of view zoomed in, with an effect of its own: Outline view draws and measures
                // its copy without the effect ([`Renderer::plain_in`]).
                let id = members(&first).last().map(|n| n.id).unwrap();
                let params = serde_json::json!({"moveH": 20});
                let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
                first.node_mut(id).unwrap().appearance.effects.push(effect);
            }
            let mut edited = first.clone();
            edited.node_mut(members(&first)[5].id).unwrap().opacity = 0.5;
            // Zoomed out, an edit, and undo.
            for (what, history) in [("drawn", vec![&first, &first]), ("edited and undone", vec![&first, &first, &edited, &first])] {
                let mut r = Renderer::new();
                for d in history {
                    r.render(d, 60, 60, ALL, &opts);
                }
                let paths = |r: &Renderer| -> Vec<_> {
                    let path = |n: &Arc<Node>| {
                        // The object as drawn: in Outline view, the copy of one with effects.
                        let drawn = r.outline_plain.get(&(Arc::as_ptr(n) as usize)).filter(|e| Arc::ptr_eq(&e.0, n)).map_or(n, |e| &e.1);
                        r.geom.get(&(Arc::as_ptr(drawn) as usize)).and_then(|e| e.path.as_ref().map(Arc::as_ptr))
                    };
                    members(&first)[usize::from(clip)..].iter().map(path).collect()
                };
                let before = paths(&r);
                assert!(before.iter().all(Option::is_some), "{view}: every object is drawn zoomed out");
                for _ in 0..8 {
                    r.render(&first, 40, 40, Affine::IDENTITY, &opts);
                }
                assert!(paths(&r) == before, "{view}, {what}, clip {clip}: zooming out again makes paths again");
            }
        }
    }
}

#[test]
fn old_versions_of_an_object_moved_in_a_large_group_are_let_go() {
    let mut d = document(100, false);
    let (id, first) = (members(&d)[0].id, Arc::downgrade(&members(&d)[0]));
    let mut r = Renderer::new();
    for _ in 0..8 {
        r.render(&d, 40, 40, Affine::IDENTITY, &RenderOptions::default());
        d.node_mut(id).unwrap().transform(Affine::translate((1.0, 0.0)), false);
    }
    assert_eq!(first.strong_count(), 0, "the renderer keeps the object as it was 8 moves ago");
}

#[test]
fn new_symbol_art_brings_an_instance_in_a_large_group_into_view() {
    let mut d = Document::new(100.0, 100.0);
    let art = [300.0, 10.0].map(|x| Arc::new(square(&mut d, x, 10.0, 20.0)));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: art[0].clone() });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    // The group itself is in view, through its first member.
    let others = (0..MANY).map(|i| Arc::new(square(&mut d, i as f64 * 200.0, 0.0, 4.0)));
    let members = others.chain([Arc::new(instance)]).collect();
    let mut d = in_group(d, members, false);
    let mut r = Renderer::new();
    assert_eq!(r.render(&d, 40, 40, Affine::IDENTITY, &RenderOptions::default()).pixel(20, 20)[3], 0);
    // The group and the instance in it stay the same nodes.
    d.symbols[0].art = art[1].clone();
    assert_eq!(r.render(&d, 40, 40, Affine::IDENTITY, &RenderOptions::default()).pixel(20, 20)[3], 255);
}

/// The only layer of a document, of plain paths, whose boxes the renderer keeps for a flat layer
/// (`flat_layer_bounds`) keeps no `Members` beside them: not in the frames drawn through those
/// boxes, nor in those that cannot use them (a hidden id, Outline view), which look at every member.
#[test]
fn a_flat_layer_keeps_no_members_in_any_view() {
    let d = layer(2_100);
    let mut hidden = RenderOptions::default();
    // An id no object has: the same art, drawn without the flat layer's boxes.
    hidden.hidden.insert(vectorcraft_doc::NodeId(u64::MAX));
    let outline = RenderOptions { outline: true, ..Default::default() };
    let mut r = Renderer::new();
    for (what, opts) in [("Preview", RenderOptions::default()), ("a hidden id", hidden), ("Outline view", outline)] {
        for _ in 0..3 {
            r.render(&d, 40, 40, Affine::IDENTITY, &opts);
            let flat = r.flat_layer_bounds.as_ref().is_some_and(|b| b.children.is_some());
            let members = r.geom.values().any(|e| Arc::ptr_eq(&e.node, &d.layers[0]) && e.members.is_some());
            assert!(flat && !members, "{what}: boxes of the flat layer {flat}, Members {members}");
        }
    }
}

/// A wide layer, whose member boxes the renderer keeps in `wide_layers`, keeps no `Members` beside
/// them: not in the frames culled by those boxes, where the entries of its members out of view go,
/// nor in those that cannot use them (a hidden id, Outline view), which look at every member.
#[test]
fn a_wide_layer_keeps_no_members_in_any_view() {
    // Too few members for the boxes of a flat layer (`flat_layer_bounds`).
    let d = layer(1_100);
    let away = Arc::as_ptr(&d.layers[0].children().unwrap()[0]) as usize;
    let mut hidden = RenderOptions::default();
    // An id no object has: the same art, drawn without the wide layer's boxes.
    hidden.hidden.insert(vectorcraft_doc::NodeId(u64::MAX));
    let outline = RenderOptions { outline: true, ..Default::default() };
    let mut r = Renderer::new();
    let draw = |r: &mut Renderer, what: &str, opts: &RenderOptions| {
        for _ in 0..5 {
            r.render(&d, 40, 40, Affine::IDENTITY, opts);
            let members = r.geom.values().any(|e| Arc::ptr_eq(&e.node, &d.layers[0]) && e.members.is_some());
            assert!(!members, "{what}: the wide layer keeps Members");
        }
    };
    draw(&mut r, "Preview", &RenderOptions::default());
    assert!(r.wide_layers.values().flatten().any(|e| Arc::ptr_eq(&e.layer, &d.layers[0])), "Preview: the boxes of the wide layer are kept");
    assert!(!r.geom.contains_key(&away), "Preview: the entry of an object out of view goes");
    draw(&mut r, "a hidden id", &hidden);
    draw(&mut r, "Outline view", &outline);
}

/// A large group measured in one document is the art of an opacity mask in another, at a coarser
/// raster effects resolution. A mask's art is drawn without being measured, so the boxes kept for
/// the group's members are those of the first resolution, and the frame looks at every member.
#[test]
fn member_boxes_are_used_at_the_resolution_they_were_measured_at() {
    let mut d = Document::new(100.0, 100.0);
    d.raster_effects_ppi = 72.0;
    // Out of the view below at 72 ppi. At 1 ppi the image of its Rasterize effect is one white
    // pixel 72 pt wide, which reaches into it.
    let mut dot = square(&mut d, 0.0, 0.0, 1.0);
    let params = serde_json::json!({"background": "white"});
    dot.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    let mut members: Vec<_> = (0..MANY).map(|i| Arc::new(square(&mut d, 200.0 + i as f64 * 5.0, 0.0, 4.0))).collect();
    members.push(Arc::new(dot));
    let group = Arc::new(Node::group(d.alloc_id(), members));
    let layer = d.layers[0].id;
    let mut first = d.clone();
    first.children_mut(Some(layer)).unwrap().push(group.clone());
    let mut second = d.clone();
    second.raster_effects_ppi = 1.0;
    let mut masked = square(&mut second, 0.0, 0.0, 100.0);
    let mask = vectorcraft_doc::OpacityMask { art: group, clip: true, invert: false, disabled: false, linked: true };
    masked.extras_mut().mask = Some(Box::new(mask));
    second.children_mut(Some(layer)).unwrap().push(Arc::new(masked));

    let (view, opts) = (Affine::translate((-20.0, -20.0)), RenderOptions::default());
    let mut r = Renderer::new();
    r.render(&first, 40, 40, view, &opts);
    let drawn = r.render(&second, 40, 40, view, &opts);
    let fresh = Renderer::new().render(&second, 40, 40, view, &opts);
    assert_eq!(fresh.pixel(4, 4)[3], 255, "the mask shows the square where the image is");
    assert!(drawn.pixels == fresh.pixels, "the masked square draws as a renderer that kept no boxes draws it");
}

/// A plain patch is rejected while a large group is measured: a member needs 3D art that the
/// renderer has not built. The group keeps no bounds and no boxes from that measure, so the next
/// frame of the same renderer measures it again and draws what a fresh renderer draws.
#[test]
fn a_patch_rejected_while_a_large_group_is_measured_keeps_no_boxes() {
    let mut d = Document::new(100.0, 100.0);
    let mut members = squares(&mut d, 100);
    let mut solid = square(&mut d, 30.0, 30.0, 6.0);
    let params = serde_json::json!({"depth": 10});
    solid.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params, visible: true });
    // Among the others in stacking order: members before it are measured, members after it are not.
    members.insert(members.len() / 2, Arc::new(solid));
    let d = in_group(d, members, false);
    let group = d.layers[0].children().unwrap()[0].clone();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    assert!(r.render_plain_patch(&d, 40, 40, Affine::IDENTITY, &opts).is_none(), "the patch needs the 3D art of a member");
    assert!(!r.geom.values().any(|e| Arc::ptr_eq(&e.node, &group)), "the rejected patch keeps bounds or boxes for the group");
    let drawn = r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    let fresh = Renderer::new().render(&d, 40, 40, Affine::IDENTITY, &opts);
    assert!(drawn.pixels == fresh.pixels, "the frame after the rejected patch draws what a fresh renderer draws");
}

/// A plain patch measures no members of a large clip group. The measure reads every visible
/// member, also one that the frame leaves out, here by its id, and such a member that needs 3D art
/// the renderer has not built would reject a patch that draws without it (#11211). So the patches
/// after a whole frame are accepted, and the whole frames after them find the boxes.
#[test]
fn a_plain_patch_measures_no_members_of_a_large_clip_group() {
    let mut d = Document::new(100.0, 100.0);
    let mut members = squares(&mut d, 400);
    let mut solid = square(&mut d, 30.0, 30.0, 6.0);
    let params = serde_json::json!({"depth": 10});
    solid.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params, visible: true });
    let mut opts = RenderOptions::default();
    opts.hidden.insert(solid.id);
    members.insert(members.len() / 2, Arc::new(solid));
    let count = members.len();
    let d = in_group(d, members, true);
    let mut r = Renderer::new();
    r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    for patch in 1..=3 {
        assert!(r.render_plain_patch(&d, 40, 40, Affine::IDENTITY, &opts).is_some(), "patch {patch} draws no member that needs 3D art");
    }
    // Of the whole frames after the patches, the first measures the members.
    r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    LOOKED_AT.set(0);
    r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    assert!(LOOKED_AT.get() < count, "a whole frame after the patches looks at {} objects, of {count} members", LOOKED_AT.get());
}
