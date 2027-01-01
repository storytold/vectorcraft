//! The geometry effects of images and gradient meshes in envelopes with Distort Appearance: they
//! apply before the bend, as those of a path in the same place do.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes, union_opt};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::live::{
    EnvelopeKind, EnvelopeOptions, GradientMesh, MeshAppearance, generation_refusals, mesh_warp_cost, smooth_handles, with_generation_budget,
};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, ImageObject, Node, NodeId, NodeKind, OpacityMask};

use crate::distort::COPIES_MADE;
use crate::reshape::{BENT_PIECE_OBJECTS, IMAGES_CUT, WARP_IMAGE_CELLS};
use crate::{
    bake_document, expand_live, expand_live_deep, expand_live_deep_for_drawing, expanded_clipping_live_group, expanded_live_group,
    expanded_live_group_charged,
};

/// The rows and columns an envelope with Fidelity 50 cuts an image into.
const CELLS: usize = 10;

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A Transform effect that makes an object half as large about its center.
fn halved() -> Effect {
    fx("distort.transform", json!({ "scaleH": 50, "scaleV": 50 }))
}

/// A Transform effect that makes `copies` copies, each 10 pt right of the one before.
fn copied(copies: usize) -> Effect {
    fx("distort.transform", json!({ "moveH": 10, "copies": copies }))
}

/// An Arch warp effect.
fn arch() -> Effect {
    fx("warp.arch", json!({ "bend": 30 }))
}

fn bending() -> EnvelopeOptions {
    EnvelopeOptions { distort_appearance: true, ..Default::default() }
}

/// `n` with the effects `effects`.
fn with_effects(mut n: Node, effects: &[Effect]) -> Node {
    n.appearance.effects = effects.to_vec();
    n
}

/// A black 100 pt square at the origin.
fn path() -> Node {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    Node::path(NodeId(102), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look)
}

/// An image that covers the square of [`path`].
fn image() -> Node {
    let image =
        ImageObject { key: "k".into(), width: 100, height: 100, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    Node::new(NodeId(102), NodeKind::Image(Box::new(image)))
}

fn mesh_data() -> GradientMesh {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut mesh = GradientMesh::for_path(&square, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
    mesh.points[0].color = Color::rgb(1.0, 1.0, 1.0);
    mesh
}

/// A black gradient mesh with one white corner that covers the square of [`path`].
fn mesh() -> Node {
    Node::new(NodeId(102), NodeKind::Mesh(mesh_data()))
}

/// The image and the mesh.
fn objects() -> [(&'static str, Node); 2] {
    [("image", image()), ("mesh", mesh())]
}

/// A Squeeze warp.
fn squeeze() -> EnvelopeKind {
    EnvelopeKind::Warp { style: "squeeze".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }
}

/// A warp, a mesh and a top object. The last two take (x, y) of the square to (x + xy / 100, y).
fn kinds() -> [(&'static str, EnvelopeKind); 3] {
    let corners = [(0.0, 0.0), (100.0, 0.0), (200.0, 100.0), (0.0, 100.0)].map(Point::from);
    let [top_left, top_right, bottom_right, bottom_left] = corners;
    let points = vec![top_left, top_right, bottom_left, bottom_right];
    let handles = smooth_handles(1, 1, &points);
    let outline = PathData::single(SubPath::polyline(&corners, true));
    [
        ("warp", squeeze()),
        ("mesh", EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles }),
        ("top object", EnvelopeKind::TopObject { path: outline, corners: Some([0, 1, 2, 3]), axes: None }),
    ]
}

/// `content` in an envelope.
fn enveloped(content: Node, kind: EnvelopeKind, options: EnvelopeOptions) -> Node {
    let content = vec![Arc::new(content)];
    let frame = Box::new(Affine::IDENTITY);
    Node::new(NodeId(101), NodeKind::Envelope { content, kind: Box::new(kind), frame, options, fidelity: 50.0, editing: false })
}

/// The clipping path of `n` when it is a clip group.
fn clip_of(n: &Node) -> Option<&Arc<Node>> {
    n.children().filter(|_| n.clips()).and_then(|c| c.first())
}

/// The bounds of what `art` shows: of each path, and of the clipping path of each clip group.
fn shown(art: &Node) -> Option<Rect> {
    if let Some(clip) = clip_of(art) {
        return clip.geometric_bounds();
    }
    if matches!(art.kind, NodeKind::Path { .. }) {
        return art.geometric_bounds();
    }
    art.children().into_iter().flatten().fold(None, |bounds, c| union_opt(bounds, shown(c)))
}

/// The bounds of the pieces of the bent images in `art`, and how many images they are the pieces of.
fn image_pieces(art: &Node) -> (Option<Rect>, usize) {
    let (mut bounds, mut images) = (None, 0);
    art.walk(&mut |n| {
        let pieces = n.children().into_iter().flatten().filter(|c| c.extras().warp_piece);
        let mut any = false;
        for piece in pieces {
            any = true;
            bounds = union_opt(bounds, clip_of(piece).and_then(|clip| clip.geometric_bounds()));
        }
        images += usize::from(any);
    });
    (bounds, images)
}

/// How far the edges of `a` and `b` are apart, the largest of the four.
fn apart(a: Rect, b: Rect) -> f64 {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().fold(0.0, |most, d| most.max(d.abs()))
}

/// The ids of the effects left in `art`.
fn effects_in(art: &Node) -> Vec<String> {
    let mut ids = vec![];
    art.walk(&mut |n| ids.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
    ids
}

/// An image and a mesh end up where a path with the same box and effects does, in each kind of
/// envelope, and none of their geometry effects is left to apply after the bend.
#[test]
fn geometry_effects_of_images_and_meshes_apply_before_the_bend() {
    for (envelope, kind) in kinds() {
        for (what, effects, images) in
            [("scaled", vec![halved()], Some(1)), ("copied", vec![halved(), copied(2)], Some(3)), ("arched", vec![halved(), arch()], None)]
        {
            let evaluated = |n: Node| expand_live_deep(None, &enveloped(with_effects(n, &effects), kind.clone(), bending()));
            let expected = shown(&evaluated(path())).unwrap();
            for (object, n) in objects() {
                let art = evaluated(n);
                let bounds = shown(&art).unwrap();
                assert!(apart(bounds, expected) < 0.5, "{object}, {what}, {envelope}: {bounds:?} and {expected:?}");
                assert_eq!(effects_in(&art), Vec::<String>::new(), "{object}, {what}, {envelope}");
            }
            // The Arch cuts the image into pieces of its own, each showing part of the whole image.
            if let Some(images) = images {
                let (bounds, count) = image_pieces(&evaluated(image()));
                let bounds = bounds.unwrap();
                assert!(apart(bounds, expected) < 2.0, "the pixels, {what}, {envelope}: {bounds:?} and {expected:?}");
                assert_eq!(count, images, "{what}, {envelope}");
            }
        }

        // Scaling the bent square instead gives another box.
        let bent = shown(&expand_live_deep(None, &enveloped(path(), kind.clone(), bending()))).unwrap();
        let after = Rect::from_center_size(bent.center(), bent.size() * 0.5);
        let before = shown(&expand_live_deep(None, &enveloped(with_effects(path(), &[halved()]), kind, bending()))).unwrap();
        assert!(apart(before, after) > 2.0, "{envelope}: {before:?} and {after:?}");
    }
}

/// The envelope cuts the image again in each piece a Warp effect cut it into, only where that piece
/// shows it: a piece shows half of one of the image's 10 × 10 cells, which reaches into at most
/// 3 × 3 of the envelope's, also in an image ten times as wide as high that is turned.
#[test]
fn a_piece_of_a_warped_image_is_cut_only_where_it_shows() {
    let turned = Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::scale_non_uniform(1.0, 0.1);
    for (what, xf) in [("upright", Affine::IDENTITY), ("turned", turned)] {
        let mut image = image();
        if let NodeKind::Image(im) = &mut image.kind {
            im.xf = xf;
        }
        let art = expand_live_deep(None, &enveloped(with_effects(image, &[arch()]), squeeze(), bending()));
        let mut pieces = 0;
        art.walk(&mut |n| {
            let Some(clip) = clip_of(n).filter(|_| n.extras().warp_piece) else { return };
            let Some(image) = n.children().and_then(|c| c.get(1)).filter(|c| matches!(c.kind, NodeKind::Group { .. })) else { return };
            pieces += 1;
            let cut = image.children().map_or(0, Vec::len);
            assert!((1..=2 * 3 * 3).contains(&cut), "{what}: {cut} pieces");
            let (clip, shown) = (clip.geometric_bounds().unwrap(), image.geometric_bounds().unwrap());
            assert!(shown.inflate(0.5, 0.5).contains_rect(clip), "{what}: {shown:?} covers {clip:?}");
        });
        assert_eq!(pieces, 2 * WARP_IMAGE_CELLS * WARP_IMAGE_CELLS, "{what}");
    }
}

/// The clipping path of a piece in the corner of the image of [`image`]: a triangle, as a Warp
/// effect gives each piece.
fn corner() -> Node {
    let triangle = [(0.0, 0.0), (5.0, 0.0), (5.0, 5.0)].map(Point::from);
    Node::path(NodeId(20), PathData::single(SubPath::polyline(&triangle, true)), Appearance::default())
}

/// An effect on the image in a piece, on the piece's clip or on neither: only without one is the
/// image cut only where the clip shows it, as an effect can bring its other cells into view.
#[test]
fn a_piece_whose_art_has_an_effect_is_cut_whole() {
    let clip = corner();
    let blur = fx("blur.gaussian", json!({ "radius": 4 }));
    for (on_clip, on_image, whole) in [(false, false, false), (true, false, true), (false, true, true)] {
        let with = |n: Node, on: bool| Arc::new(if on { with_effects(n, std::slice::from_ref(&blur)) } else { n });
        let mut piece = Node::new(NodeId(21), NodeKind::Group { children: vec![with(clip.clone(), on_clip), with(image(), on_image)], clip: true });
        piece.extras_mut().warp_piece = true;
        let art = expand_live(None, &enveloped(piece, squeeze(), EnvelopeOptions::default()));
        let mut cut = 0;
        for n in &art {
            n.walk(&mut |n| {
                if !n.extras().warp_piece {
                    cut = cut.max(n.children().into_iter().flatten().filter(|c| c.extras().warp_piece).count());
                }
            });
        }
        let every = 2 * CELLS * CELLS;
        assert!(if whole { cut == every } else { (1..every).contains(&cut) }, "clip {on_clip}, image {on_image}: {cut} pieces");
    }
}

/// The clip of a piece does not bound the art of the opacity mask on the image in it: the image is
/// cut only where the clip shows it, and an image in its mask is cut whole.
#[test]
fn the_opacity_mask_of_a_piece_is_cut_whole() {
    let mut masked = image();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node { id: NodeId(107), ..image() }, true)));
    let mut piece = Node::new(NodeId(21), NodeKind::Group { children: vec![Arc::new(corner()), Arc::new(masked)], clip: true });
    piece.extras_mut().warp_piece = true;
    let art = expand_live(None, &enveloped(piece, squeeze(), EnvelopeOptions::default()));
    let cut = |n: &Node| n.children().into_iter().flatten().filter(|c| c.extras().warp_piece).count();
    let mut counts = vec![];
    for n in &art {
        n.walk(&mut |n| {
            if let Some(mask) = n.extras().mask.as_ref() {
                counts.push((cut(n), cut(&mask.art)));
            }
        });
    }
    let every = 2 * CELLS * CELLS;
    assert_eq!(counts.len(), 1, "{counts:?}");
    let (shown, in_mask) = counts[0];
    assert!((1..every).contains(&shown), "{shown} pieces of the image");
    assert_eq!(in_mask, every, "pieces of the image in its mask");
}

/// An image or mesh with a geometry effect in a linked opacity mask in the envelope masks where a path
/// with the same box and effect does, in the art the canvas draws and in the art an export writes.
#[test]
fn effects_in_a_linked_opacity_mask_apply_before_the_bend() {
    let mask_art = |art: &Node| {
        let mut found = None;
        art.walk(&mut |n| {
            if let Some(mask) = n.extras().mask.as_ref() {
                found = Some(Arc::clone(&mask.art));
            }
        });
        found.unwrap()
    };
    for (envelope, kind) in kinds() {
        let masks = |n: Node| {
            let mut masked = Node { id: NodeId(105), ..path() };
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(with_effects(n, &[halved()]), true)));
            let mut doc = Document::new(400.0, 400.0);
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, enveloped(masked, kind.clone(), bending())).unwrap();
            let only = |d: &Document| Arc::clone(&d.layers[0].children().unwrap()[0]);
            let canvas = mask_art(&expand_live_deep_for_drawing(Some(&doc), &only(&doc)));
            // The exporters bake the document first, which leaves the art of this mask as it is.
            let baked = bake_document(&doc);
            let written = baked.as_ref().unwrap_or(&doc);
            [("canvas", canvas), ("export", mask_art(&expand_live_deep(Some(written), &only(written))))]
        };
        let expected = masks(path()).map(|(_, art)| shown(&art).unwrap());
        for (object, n) in objects() {
            for ((to, art), expected) in masks(n).into_iter().zip(expected) {
                assert_eq!(effects_in(&art), Vec::<String>::new(), "{object}, {envelope}, {to}");
                let bounds = shown(&art).unwrap();
                assert!(apart(bounds, expected) < 0.5, "{object}, {envelope}, {to}: {bounds:?} and {expected:?}");
            }
        }
    }
}

/// A Warp effect leaves the images uncut when the evaluation has no room for what the envelope makes
/// of their pieces, so each image is still drawn.
#[test]
fn images_stay_whole_when_their_bent_pieces_pass_the_object_limit() {
    let art = enveloped(with_effects(image(), &[copied(2), arch()]), squeeze(), bending());
    let room = 3 * 2 * WARP_IMAGE_CELLS * WARP_IMAGE_CELLS * BENT_PIECE_OBJECTS;
    for (limit, fits) in [(room - 1, false), (2 * room, true)] {
        IMAGES_CUT.with(|cut| cut.set(0));
        let refused = generation_refusals();
        let drawn = with_generation_budget(limit, || expand_live_deep(None, &art));
        assert_eq!(IMAGES_CUT.with(std::cell::Cell::get) > 0, fits, "with {limit} objects");
        assert_eq!(generation_refusals() == refused, fits, "with {limit} objects");
        if !fits {
            assert_eq!(image_pieces(&drawn).1, 3);
        }
    }
}

/// Two warped images in one envelope share the room of the evaluation. Whatever room there is for the
/// second after the first, both are drawn: the finished art, which spends the pieces once more, fits.
#[test]
fn every_image_is_drawn_when_the_room_runs_out_between_them() {
    let keyed = |id: u64, key: &str| {
        let mut n = with_effects(image(), &[arch()]);
        n.id = NodeId(id);
        if let NodeKind::Image(im) = &mut n.kind {
            im.key = key.into();
        }
        Arc::new(n)
    };
    let art = enveloped(Node::group(NodeId(110), vec![keyed(111, "a"), keyed(112, "b")]), squeeze(), bending());
    let room = 2 * WARP_IMAGE_CELLS * WARP_IMAGE_CELLS * BENT_PIECE_OBJECTS;
    for limit in [room, room * 3 / 2, 2 * room, 3 * room] {
        let drawn = with_generation_budget(limit, || expand_live_deep(None, &art));
        let mut keys = std::collections::BTreeSet::new();
        drawn.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                keys.insert(im.key.clone());
            }
        });
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["a", "b"], "with {limit} objects");
    }
}

/// The finished art of an envelope counts once: the image of a second envelope is warped when there is
/// room for both, though the first has spent almost half of it.
#[test]
fn a_finished_envelope_leaves_its_room_to_the_next() {
    let warped = |id: u64| {
        let mut n = enveloped(with_effects(image(), &[arch()]), squeeze(), bending());
        n.id = NodeId(id);
        Arc::new(n)
    };
    let both = Node::group(NodeId(110), vec![warped(111), warped(112)]);
    let room = 2 * WARP_IMAGE_CELLS * WARP_IMAGE_CELLS * BENT_PIECE_OBJECTS;
    IMAGES_CUT.with(|cut| cut.set(0));
    let refused = generation_refusals();
    with_generation_budget(2 * room, || expand_live_deep(None, &both));
    let cut = IMAGES_CUT.with(std::cell::Cell::get);
    IMAGES_CUT.with(|cut| cut.set(0));
    with_generation_budget(2 * room, || expand_live_deep(None, &warped(111)));
    assert_eq!(cut, 2 * IMAGES_CUT.with(std::cell::Cell::get), "both images are cut");
    assert_eq!(generation_refusals(), refused);
}

/// The shadow, opacity, blend mode and opacity mask of an image or mesh stay on its bent art, once
/// each. The copies of a Transform effect listed after an image's shadow each carry that shadow.
#[test]
fn other_effects_and_transparency_stay_on_the_bent_art_once() {
    let shadow = || fx("stylize.dropShadow", json!({}));
    for (object, n) in objects() {
        let mut n = with_effects(n, &[halved(), shadow()]);
        n.opacity = 0.5;
        n.blend = BlendMode::Multiply;
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(path(), true)));
        let art = expand_live_deep(None, &enveloped(n, squeeze(), bending()));
        assert_eq!(effects_in(&art), ["stylize.dropShadow"], "{object}");
        let (mut faded, mut multiplied, mut masked) = (0, 0, 0);
        art.walk(&mut |n| {
            faded += usize::from(n.opacity < 1.0);
            multiplied += usize::from(n.blend == BlendMode::Multiply);
            masked += usize::from(n.extras().mask.is_some());
        });
        assert_eq!((faded, multiplied, masked), (1, 1, 1), "{object}");
    }

    let art = expand_live_deep(None, &enveloped(with_effects(image(), &[shadow(), copied(2)]), squeeze(), bending()));
    assert_eq!(effects_in(&art), ["stylize.dropShadow"; 3]);
}

/// With Distort Appearance off, an image or mesh bends without its effect, which stays on it.
#[test]
fn without_distort_appearance_the_effect_stays_on_the_bent_object() {
    for (object, n) in objects() {
        let evaluated = |n: Node| {
            let art = expand_live(None, &enveloped(n, squeeze(), EnvelopeOptions::default()));
            Node::group(NodeId(101), art.into_iter().map(Arc::new).collect())
        };
        let plain = evaluated(n.clone());
        let art = evaluated(with_effects(n, &[halved()]));
        assert_eq!(effects_in(&art), ["distort.transform"], "{object}");
        assert_eq!(art.geometric_bounds().unwrap(), plain.geometric_bounds().unwrap(), "{object}");
    }
}

/// The canvas and Expand bend the same art, and so does a baked export of an envelope whose contents
/// keep their box when the effect is baked.
#[test]
fn the_canvas_expand_and_a_baked_export_give_the_same_art() {
    let second = |art: &Node| shown(&art.children().unwrap()[1]).unwrap();
    for (what, kind) in kinds() {
        for (object, n) in objects() {
            // The square gives the envelope the same contents box before and after the bake.
            let square = Node { id: NodeId(105), ..path() };
            let mut envelope = enveloped(square, kind.clone(), bending());
            envelope.children_mut().unwrap().push(Arc::new(with_effects(n, &[halved()])));
            let mut doc = Document::new(400.0, 400.0);
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, envelope.clone()).unwrap();
            let canvas = second(&expand_live_deep_for_drawing(Some(&doc), &envelope));
            let expanded = second(&expanded_live_group(Some(&doc), &envelope));
            assert!(apart(expanded, canvas) < 1e-6, "{object}, {what}: {expanded:?} and {canvas:?}");
            let baked = bake_document(&doc).unwrap();
            let exported = second(&expand_live_deep(Some(&baked), &baked.layers[0].children().unwrap()[0]));
            assert!(apart(exported, canvas) < 0.5, "{object}, {what}: {exported:?} and {canvas:?}");
        }
    }
}

/// An image or mesh that is the clipping path of a clip group in an envelope clips to the region a
/// path with the same box and effect clips to.
#[test]
fn a_clipping_image_or_mesh_takes_its_effect_before_the_bend() {
    let region = |clip: Node| {
        let clip = with_effects(clip, &[halved()]);
        let clipped = Node { id: NodeId(103), ..path() };
        let children = vec![Arc::new(clip), Arc::new(clipped)];
        let group = Node::new(NodeId(104), NodeKind::Group { children, clip: true });
        // The square gives the envelope the same contents box whatever the clip.
        let square = Node { id: NodeId(105), ..path() };
        let content = Node::group(NodeId(106), vec![Arc::new(square), Arc::new(group)]);
        let art = expand_live_deep(None, &enveloped(content, squeeze(), bending()));
        assert_eq!(effects_in(&art), Vec::<String>::new());
        let mut region = None;
        art.walk(&mut |n| {
            if n.id == NodeId(104) {
                region = clip_of(n).and_then(|clip| clip.geometric_bounds());
            }
        });
        region.unwrap()
    };
    let expected = region(path());
    for (object, n) in objects().into_iter().chain([("image with a shape", image_with_a_shape())]) {
        let bounds = region(n);
        assert!(apart(bounds, expected) < 0.5, "{object}: {bounds:?} and {expected:?}");
    }
}

/// The image, with a fill that paints an ellipse larger than the image.
fn image_with_a_shape() -> Node {
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects = vec![fx("convertToShape.ellipse", json!({ "relative": true, "extraW": 50, "extraH": 50 }))];
    let mut filled = image();
    filled.appearance.items = vec![AppearanceItem::Fill(fill)];
    assert!(crate::has_item_geometry(&filled));
    filled
}

/// Expand of an envelope that is a clipping path clips to the bent image, without the larger shape
/// that a fill of the image paints, and to the bent path of the same box when the object has an effect.
#[test]
fn a_shape_an_image_fill_paints_adds_nothing_to_an_expanded_clipping_envelope() {
    let doc = Document::new(400.0, 400.0);
    let expand = |n: Node| expanded_clipping_live_group(&doc, &enveloped(n, squeeze(), bending()), true);
    let region = |n: Node| expand(n).geometric_bounds().unwrap();
    let (bounds, expected) = (region(image_with_a_shape()), region(image()));
    assert!(apart(bounds, expected) < 1e-6, "{bounds:?} and {expected:?}");

    // The square gives the envelope the same contents box whatever the member. It is no part of what is measured.
    let halved_region = |n: Node| {
        let square = Node { id: NodeId(105), ..path() };
        let art = expand(Node::group(NodeId(106), vec![Arc::new(square), Arc::new(with_effects(n, &[halved()]))]));
        assert_eq!(effects_in(&art), Vec::<String>::new());
        let mut bounds = None;
        art.walk(&mut |n| {
            if n.id == NodeId(102) {
                bounds = union_opt(bounds, n.geometric_bounds());
            }
        });
        bounds.unwrap()
    };
    let (bounds, expected) = (halved_region(image_with_a_shape()), halved_region(path()));
    assert!(apart(bounds, expected) < 0.5, "{bounds:?} and {expected:?}");
}

/// The placement limit counts the copies of an image and the pieces of a mesh: art that takes all of
/// the limit is made and art that takes one object more is not. The copies of an image stop there.
#[test]
fn the_placement_limit_counts_what_the_effects_make() {
    const ROOM: usize = 1_000_000;
    let evaluated = |n: Node, effects: &[Effect], left: &mut usize| {
        let envelope = enveloped(with_effects(n, effects), squeeze(), bending());
        expanded_live_group_charged(None, &envelope, left).is_some()
    };
    let cost = |n: Node, effects: &[Effect]| {
        let mut left = ROOM;
        assert!(evaluated(n, effects, &mut left));
        ROOM - left
    };
    let (one, six) = (cost(image(), &[]), cost(image(), &[copied(5)]));
    assert!(six >= one + 5 * mesh_warp_cost(CELLS), "six images cost {six}, one {one}");
    let (pieces, whole) = (mesh_data().pieces(8).len(), cost(mesh(), &[halved()]));
    assert!(pieces > 1 && whole >= pieces, "{pieces} pieces cost {whole}");

    for (object, n, effect, cost) in [("image", image(), copied(5), six), ("mesh", mesh(), halved(), whole)] {
        let (mut exact, mut short) = (cost, cost - 1);
        assert!(evaluated(n.clone(), std::slice::from_ref(&effect), &mut exact), "{object}: {cost} objects fit");
        assert!(!evaluated(n, &[effect], &mut short), "{object}: {cost} objects do not fit in one less");
    }

    // A Warp effect cuts none of the image's 101 copies when their pieces do not fit.
    let mut left = 100 * mesh_warp_cost(WARP_IMAGE_CELLS);
    IMAGES_CUT.with(|cut| cut.set(0));
    assert!(!evaluated(image(), &[copied(100), arch()], &mut left));
    assert_eq!(IMAGES_CUT.with(std::cell::Cell::get), 0);

    // The frame that clips the image takes its 1000 copies in one path, which the limit counts once.
    let mut left = 100;
    COPIES_MADE.with(|made| made.set(0));
    assert!(!evaluated(image(), &[copied(1000)], &mut left));
    let made = COPIES_MADE.with(std::cell::Cell::get);
    assert!(made <= 1100, "the image is copied at most 100 times: {made}");
}
