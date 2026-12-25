//! Envelopes with a geometry effect of their own, or in a group or linked opacity mask that is
//! evaluated for one: Distort Appearance and Distort Pattern Fills bend what they bend without it.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::kurbo::{PathEl, flatten};
use craft_geom::{Affine, BezPath, FillRule, Homography, Point, Rect, Shape, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, smooth_handles};
use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeId, NodeKind, OpacityMask, StrokeLayer, Symbol};

use crate::{
    InstanceEffectTransfer, add_instance_row_effects, bake_document, evaluate_container, expand_live_deep, member_leaves, member_shapes,
    project_leaves, project_leaves_reserving, reshape, shape_art,
};

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn moved(by: f64) -> Effect {
    fx("distort.transform", json!({ "moveH": by }))
}

/// A 100 pt black square with a 16 pt red stroke.
fn stroked() -> Node {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 16.0);
    Node::path(NodeId(102), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), look)
}

/// `content` in a Squeeze envelope.
fn squeezed(content: Node, options: EnvelopeOptions) -> Node {
    let kind = EnvelopeKind::Warp { style: "squeeze".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    Node::new(
        NodeId(101),
        NodeKind::Envelope {
            content: vec![Arc::new(content)],
            kind: Box::new(kind),
            frame: Box::new(Affine::IDENTITY),
            options,
            fidelity: 50.0,
            editing: false,
        },
    )
}

fn bending() -> EnvelopeOptions {
    EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() }
}

/// The painted fills and strokes in `art`, each with the bounds of its path or compound path and
/// whether it is a stroke.
fn painted(art: &Node) -> Vec<(Rect, bool)> {
    let mut rows = vec![];
    art.walk(&mut |n| {
        for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
            let bounds = n.geometric_bounds().expect("a shape");
            rows.push((bounds, matches!(item, AppearanceItem::Stroke(_))));
        }
    });
    rows
}

/// The rows of `art` are those of `plain`, moved right by `by`.
fn assert_moved(art: &Node, plain: &Node, by: f64, what: &str) {
    let (rows, expected) = (painted(art), painted(plain));
    assert_eq!(rows.len(), expected.len(), "{what}: {rows:?} and {expected:?}");
    for ((b, stroke), (p, plain_stroke)) in rows.iter().zip(&expected) {
        let edges = [b.x0 - p.x0 - by, b.x1 - p.x1 - by, b.y0 - p.y0, b.y1 - p.y1];
        assert!(edges.iter().all(|e| e.abs() < 1e-3), "{what}: {b:?} and {p:?}");
        assert_eq!(stroke, plain_stroke, "{what}");
    }
}

/// An effect on an envelope, or on the group that holds it, moves the art the envelope draws
/// without it: the stroke bent as the outline it fills, and the effects of the contents applied
/// before the bend. With Distort Appearance off, the stroke stays a stroke.
#[test]
fn an_effect_on_an_envelope_or_its_group_applies_to_the_bent_appearance() {
    let mut offset = stroked();
    offset.appearance.effects.push(fx("path.offsetPath", json!({ "offset": 10 })));
    for (what, content, options, strokes) in [
        ("stroke", stroked(), bending(), 0),
        ("contents with Offset Path", offset, bending(), 0),
        ("Distort Appearance off", stroked(), EnvelopeOptions::default(), 1),
    ] {
        let envelope = squeezed(content, options);
        let plain = expand_live_deep(None, &envelope);
        assert_eq!(painted(&plain).iter().filter(|(_, stroke)| *stroke).count(), strokes, "{what}");

        let mut group = Node::group(NodeId(103), vec![Arc::new(envelope.clone())]);
        group.appearance.effects.push(moved(40.0));
        assert_moved(&evaluate_container(None, &group).unwrap(), &plain, 40.0, &format!("{what}, effect on the group"));

        let mut effected = envelope;
        effected.appearance.effects.push(moved(40.0));
        assert_moved(&reshape(None, &effected, None).unwrap(), &plain, 40.0, &format!("{what}, effect on the envelope"));

        // The exporters write what `bake_document` gives.
        let mut doc = Document::new(400.0, 400.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, effected).unwrap();
        let baked = bake_document(&doc).unwrap();
        assert_moved(&baked.layers[0], &plain, 40.0, &format!("{what}, exported"));
    }
}

/// The effect of a group in the contents still applies before the bend, on the canvas and in print
/// artwork, which charges what it makes.
#[test]
fn an_effect_on_an_envelope_keeps_the_effects_of_a_group_in_it_bent() {
    let mut content = Node::group(NodeId(109), vec![Arc::new(stroked())]);
    content.appearance.effects.push(fx("path.offsetPath", json!({ "offset": 10 })));
    let mut envelope = squeezed(content, bending());
    let plain = expand_live_deep(None, &envelope);
    assert_eq!(painted(&plain).len(), 2, "the fill and the outlined stroke");
    envelope.appearance.effects.push(moved(40.0));
    assert_moved(&reshape(None, &envelope, None).unwrap(), &plain, 40.0, "effect on the envelope");

    let mut masked = stroked();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(envelope, true)));
    let mut print = Node::group(NodeId(104), vec![Arc::new(masked)]);
    let mut canvas = print.clone();
    let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    project_leaves(&mut canvas, &h, None);
    assert!(project_leaves_reserving(&mut print, &h, None, &|_| true));
    let mask_of = |art: &Node| Arc::clone(&art.children().unwrap()[0].extras().mask.as_ref().unwrap().art);
    let (canvas, print) = (mask_of(&canvas), mask_of(&print));
    assert_eq!(painted(&canvas).len(), 2, "the fill and the outlined stroke");
    assert_moved(&print, &canvas, 0.0, "print");
}

/// A Transform effect with its default settings on a group in an envelope leaves the art of an
/// envelope in that group as it is without the effect: the symbol instance in it stays bent.
#[test]
fn an_effect_on_a_group_keeps_a_symbol_bent_by_an_envelope_in_it() {
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(stroked()) });
    let instance = Node::new(NodeId(108), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let mut inner = squeezed(instance, bending());
    let NodeKind::Envelope { kind, .. } = &mut inner.kind else { panic!("an envelope") };
    **kind = EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let art = |group: &Node| expand_live_deep(Some(&doc), &squeezed(group.clone(), bending()));
    let with_effect = |group: &Node| {
        let mut group = group.clone();
        group.appearance.effects.push(fx("distort.transform", json!({})));
        art(&group)
    };
    let repeat = Node::new(NodeId(112), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(inner.clone())], 2.0, 2.0)));
    for (what, member) in [("an envelope", inner.clone()), ("an envelope in a repeat", repeat)] {
        let group = Node::group(NodeId(103), vec![Arc::new(member)]);
        let plain = art(&group);
        assert!(painted(&plain).len() >= 2, "{what}: the fill and the outlined stroke");
        assert_moved(&with_effect(&group), &plain, 0.0, what);
    }

    // So does the one in the opacity mask of a member.
    let mut masked = stroked();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(inner.clone(), true)));
    let group = Node::group(NodeId(103), vec![Arc::new(masked)]);
    let mask_of = |art: &Node| {
        let mut mask = None;
        art.walk(&mut |c| mask = mask.take().or_else(|| c.extras().mask.as_ref().map(|m| Arc::clone(&m.art))));
        mask.expect("the member's mask")
    };
    assert_moved(&mask_of(&with_effect(&group)), &mask_of(&art(&group)), 0.0, "an envelope in a mask");

    // And the one in a group that also has a fill of its own.
    let black = |art: &Node| {
        let mut bounds = None;
        art.walk(&mut |c| {
            if c.appearance.fill().is_some_and(|f| f.paint == Paint::solid(Color::BLACK)) {
                bounds = bounds.or_else(|| c.geometric_bounds());
            }
        });
        bounds.expect("the symbol's fill")
    };
    let mut group = Node::group(NodeId(103), vec![Arc::new(inner)]);
    let plain = black(&art(&group));
    group.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)))));
    let filled = black(&with_effect(&group));
    let edges = [filled.x0 - plain.x0, filled.x1 - plain.x1, filled.y0 - plain.y0, filled.y1 - plain.y1];
    assert!(edges.iter().all(|e| e.abs() < 1e-3), "a group with its own fill: {filled:?} and {plain:?}");
}

/// The art that `n` draws in an envelope in `doc`.
fn bent_in(doc: &Document, n: &Node) -> Node {
    expand_live_deep(Some(doc), &squeezed(n.clone(), bending()))
}

/// A document with the symbol "Square", which draws [`stroked`].
fn doc_with_square() -> Document {
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(stroked()) });
    doc
}

/// An instance of the symbol "Square".
fn instance() -> Node {
    Node::new(NodeId(108), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY })
}

/// `members` in a group with a Transform effect with its default settings.
fn effected_group(id: u64, members: Vec<Node>) -> Node {
    let mut group = Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
    group.appearance.effects.push(fx("distort.transform", json!({})));
    group
}

fn repeated(n: Node) -> Node {
    Node::new(NodeId(112), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 2.0, 2.0)))
}

/// An envelope in a repeat keeps the effect of its own when the group around the repeat has one too.
#[test]
fn an_effect_on_a_group_keeps_the_effects_of_an_envelope_in_a_repeat() {
    let still = squeezed(stroked(), bending());
    let mut inner = still.clone();
    inner.appearance.effects.push(moved(40.0));
    let doc = Document::new(400.0, 400.0);
    let plain = bent_in(&doc, &Node::group(NodeId(103), vec![Arc::new(repeated(inner.clone()))]));
    let unmoved = bent_in(&doc, &Node::group(NodeId(103), vec![Arc::new(repeated(still))]));
    assert!((painted(&plain)[0].0.x0 - painted(&unmoved)[0].0.x0).abs() > 5.0, "the envelope's own effect moves it");
    assert_moved(&bent_in(&doc, &effected_group(103, vec![repeated(inner)])), &plain, 0.0, "an envelope with an effect in a repeat");
}

/// A Pathfinder operation in a repeat unites the paths an envelope in it bends, not the outlines of
/// their strokes, when the group around the repeat has an effect too.
#[test]
fn an_effect_on_a_group_keeps_stroke_outlines_out_of_a_pathfinder_group_in_a_repeat() {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let above = Node::path(NodeId(106), shapes::rectangle(Rect::new(80.0, 80.0, 120.0, 120.0)), look);
    let mut united = Node::group(NodeId(103), vec![Arc::new(squeezed(stroked(), bending())), Arc::new(above)]);
    united.appearance.effects.push(fx("pathfinder.add", json!({})));
    let doc = Document::new(400.0, 400.0);
    let bounds = |n: &Node| painted(&bent_in(&doc, n)).into_iter().map(|(b, _)| b).reduce(|a, b| a.union(b)).expect("the united shape");
    let plain = bounds(&Node::group(NodeId(105), vec![Arc::new(repeated(united.clone()))]));
    let effected = bounds(&effected_group(105, vec![repeated(united)]));
    let edges = [effected.x0 - plain.x0, effected.x1 - plain.x1, effected.y0 - plain.y0, effected.y1 - plain.y1];
    assert!(edges.iter().all(|e| e.abs() < 1.0), "{effected:?} and {plain:?}");
}

/// The fill of a group paints the shapes of its paths and nothing for a symbol instance in an
/// envelope, with an effect on the group as without one.
#[test]
fn a_groups_own_fill_leaves_out_a_symbol_in_an_envelope() {
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let doc = doc_with_square();
    let members = || vec![stroked(), squeezed(instance(), bending())];
    let filled = |mut group: Node| {
        group.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(green.clone())));
        let art = bent_in(&doc, &group);
        let mut shapes = 0;
        art.walk(&mut |n| shapes += n.appearance.items.iter().filter(|i| *i.paint() == green).count());
        let mut marks = 0;
        art.walk(&mut |n| marks += usize::from(n.extras().symbol_art));
        assert_eq!(marks, 0, "the mark of the symbol's art is taken off");
        shapes
    };
    assert_eq!(filled(Node::group(NodeId(103), members().into_iter().map(Arc::new).collect())), 1, "without an effect");
    assert_eq!(filled(effected_group(103, members())), 1, "with an effect");
}

/// An envelope bends the symbol in it when it is the hidden root of an enabled opacity mask, which
/// draws all the same, and in the opacity mask of a member of a repeat.
#[test]
fn an_effect_on_a_group_bends_a_symbol_in_a_mask_that_draws() {
    let doc = doc_with_square();
    let masked = |visible| {
        let mut n = stroked();
        let mask = Node { visible, ..squeezed(instance(), bending()) };
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        n
    };
    for (what, member) in [("a hidden root", masked(false)), ("a repeat", repeated(masked(true)))] {
        let art = crate::bake_container_appearance(Some(&doc), &effected_group(103, vec![member]), true).unwrap();
        let (mut masks, mut instances) = (0, 0);
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| {
            masks += usize::from(n.extras().mask.is_some());
            instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
        });
        assert!(masks > 0, "{what}");
        assert_eq!(instances, 0, "{what}: the instance became art that the envelope bends");
    }
}

/// Envelopes and groups with effects inside one another all bend the symbol in the innermost one.
#[test]
fn a_symbol_stays_bent_in_five_envelopes_in_groups_with_effects() {
    let doc = doc_with_square();
    let nest = |group: &dyn Fn(Node) -> Node| (0..5).fold(instance(), |n, _| group(squeezed(n, bending())));
    let plain = bent_in(&doc, &nest(&|n| Node::group(NodeId(103), vec![Arc::new(n)])));
    assert!(painted(&plain).len() >= 2, "the fill and the outlined stroke");
    assert_moved(&bent_in(&doc, &nest(&|n| effected_group(103, vec![n]))), &plain, 0.0, "five groups with effects");
}

/// A placed document of 400 by 400 pt that shows `art` with the symbols of `file`, read already.
fn placed(key: &str, file: Document, art: Node) -> Node {
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/envelope.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 400.0,
        height: 400.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let read = (file, Node::group(NodeId(0), vec![Arc::new(art)]), Rect::new(0.0, 0.0, 400.0, 400.0));
    vectorcraft_doc::placed_document::prime(&p, Default::default(), read);
    Node::new(NodeId(120), NodeKind::PlacedDocument(Box::new(p)))
}

/// The stroke of glyph outlines that a placed document already holds is plain art and bends, also
/// when type in the document that shows it has the id those outlines have in their own file, in the
/// steps of a blend, and in the opacity mask of the placed document.
#[test]
fn an_effect_on_a_group_bends_the_stroke_of_stored_outlines_in_a_placed_document() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let doc = Document::new(400.0, 400.0);
    let outlines = |id| {
        let mut outlines = Node::group(NodeId(id), vec![Arc::new(stroked())]);
        outlines.extras_mut().type_outlines = true;
        outlines
    };
    let placed = placed("envelope-stored-outlines", doc.clone(), outlines(130));
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(200.0, 100.0), "I", Default::default());
    let text = Node::new(NodeId(130), NodeKind::Text(Box::new(text)));
    let mut key = Node { id: NodeId(121), ..placed.clone() };
    key.transform(Affine::translate((60.0, 0.0)), false);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(NodeId(122), NodeKind::Blend { children: vec![Arc::new(placed.clone()), Arc::new(key)], spec });
    let masked = placed.clone().with_mask(Some(Box::new(OpacityMask::new(outlines(140), true))));
    for (what, pieces, members) in [
        ("alone", 1, vec![placed.clone()]),
        ("beside type of the same id", 1, vec![placed, text]),
        ("in a blend with a step", 3, vec![blend]),
        ("with stored outlines in its mask", 2, vec![masked]),
    ] {
        let (mut fills, mut strokes) = (0, 0);
        vectorcraft_doc::swatches::walk_with_masks(&bent_in(&doc, &effected_group(103, members)), &mut |n| {
            for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                match item {
                    AppearanceItem::Fill(_) => fills += 1,
                    AppearanceItem::Stroke(_) => strokes += 1,
                }
            }
        });
        assert!(fills >= 2 * pieces, "{what}: the fill and the outlined stroke of each, {fills} fills");
        assert_eq!(strokes, 0, "{what}: the stroke bends as its outline");
    }
}

/// The strokes in an envelope in a group with a fill of its own bend in a repeat in a group with an
/// effect.
#[test]
fn an_effect_on_a_group_bends_strokes_in_a_filled_group_in_a_repeat() {
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let mut filled = Node::group(NodeId(105), vec![Arc::new(squeezed(stroked(), bending()))]);
    filled.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(green)));
    let rows = painted(&bent_in(&Document::new(400.0, 400.0), &effected_group(103, vec![repeated(filled)])));
    assert!(rows.len() >= 3, "the group's fill, the fill and the outlined stroke: {rows:?}");
    assert!(rows.iter().all(|(_, stroke)| !stroke), "the stroke bends as its outline: {rows:?}");
}

/// A symbol in an envelope in a distorted Repeater with an effect of its own becomes art that the
/// envelope bends, in a repeat in a group with an effect.
#[test]
fn an_effect_on_a_group_bends_a_symbol_in_a_distorted_repeater_with_an_effect() {
    let boundary = Arc::new(Node { id: NodeId(114), ..stroked() });
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(squeezed(instance(), bending()))], boundary);
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects: vec![moved(20.0)] }));
    let mut repeater = Node::new(NodeId(113), NodeKind::Repeat(spec));
    repeater.appearance.effects.push(moved(10.0));
    let doc = doc_with_square();
    let art = crate::bake_container_appearance(Some(&doc), &effected_group(103, vec![repeated(repeater)]), true).unwrap();
    let mut instances = 0;
    vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert!(!painted(&art).is_empty(), "the copies draw");
    assert_eq!(instances, 0, "the instance became art that the envelope bends");
}

/// A path whose stroke, at `opacity`, is too complex to outline.
fn complex(opacity: f32) -> Node {
    let mut path = craft_geom::BezPath::new();
    for _ in 0..2048 {
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 0.0));
        path.line_to((1.0, 1.0));
    }
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
    let mut complex = Node::path(NodeId(102), craft_geom::PathData::from_bezpath(&path), look);
    let stroke = complex.appearance.stroke_mut().unwrap();
    stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    stroke.opacity = opacity;
    complex
}

/// Flatten Transparency requires complete outlines. A stroke too complex to outline in an envelope
/// in a group with an effect stops it, and one at 0% opacity, which does not draw, does not.
#[test]
fn a_clear_stroke_too_complex_to_outline_does_not_stop_flattening() {
    for (opacity, completes) in [(1.0, false), (0.0, true)] {
        let group = effected_group(103, vec![squeezed(complex(opacity), bending())]);
        let art = crate::try_live_outlines(|| crate::bake_container_appearance(None, &group, true));
        assert_eq!(art.is_ok(), completes, "{opacity}");
    }
}

/// The hidden root of an enabled opacity mask draws, and so does the art of that root's own mask. A
/// stroke too complex to outline in either is reported, but not in a disabled mask or in the mask
/// of a hidden object.
#[test]
fn a_stroke_too_complex_to_outline_is_reported_in_the_masks_of_a_hidden_mask_root() {
    let masked = |id, visible, disabled, art| {
        let mask = OpacityMask { disabled, ..OpacityMask::new(art, true) };
        Node { id: NodeId(id), visible, ..stroked() }.with_mask(Some(Box::new(mask)))
    };
    let envelope = |visible| Node { visible, ..squeezed(complex(1.0), bending()) };
    let root = |disabled| masked(104, false, disabled, envelope(true));
    for (what, member, completes) in [
        ("a hidden root", masked(105, true, false, envelope(false)), false),
        ("the mask of a hidden root", masked(105, true, false, root(false)), false),
        ("a disabled mask of a hidden root", masked(105, true, false, root(true)), true),
        ("the mask of a hidden root of a disabled mask", masked(105, true, true, root(false)), true),
        ("the masks of a hidden object", masked(105, false, false, root(false)), true),
    ] {
        let group = effected_group(103, vec![member]);
        let baked = crate::try_live_outlines(|| crate::bake_container_appearance(None, &group, true));
        assert_eq!(baked.is_ok(), completes, "{what}, in an envelope");
        let evaluated = crate::try_live_outlines(|| evaluate_container(None, &group));
        assert_eq!(evaluated.is_ok(), completes, "{what}, outside one");
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
        let projected = crate::try_live_outlines(|| project_leaves(&mut group.clone(), &h, None));
        assert_eq!(projected.is_ok(), completes, "{what}, in perspective");
    }
}

/// The patterns in a symbol's art keep their place on the page when a writer draws a mounted
/// placement from its own origin: they move with the art, also in a placed document's own symbols.
#[test]
fn an_effect_on_a_group_keeps_pattern_origins_in_mounted_art() {
    let mut doc = Document::new(400.0, 400.0);
    let look = Appearance::basic(pattern_paint("Dots"), Paint::None, 0.0);
    let art = Node::path(NodeId(102), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), look);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    // Pattern fills stay as they are, so the art keeps where their tiles start.
    let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
    let bent = |n| effected_group(103, vec![squeezed(n, options)]);
    let file = placed("envelope-mounted-patterns", doc.clone(), effected_group(131, vec![squeezed(bent(instance()), options)]));
    let origin = Vec2::new(30.0, 7.0);
    let starts = |art: &Node| {
        let mut starts = vec![];
        art.walk(&mut |n| {
            for item in &n.appearance.items {
                if let Paint::Pattern { xf, .. } = item.paint() {
                    starts.push(xf.translation());
                }
            }
        });
        starts
    };
    for (what, member) in [("a symbol", bent(instance())), ("a symbol of a placed document", effected_group(103, vec![file]))] {
        let envelope = squeezed(member, options);
        let page = starts(&expand_live_deep(Some(&doc), &envelope));
        let mut mounted = envelope;
        mounted.transform(Affine::translate(-origin), false);
        let mounted = starts(&crate::expand_live_deep_mounted(&doc, &mounted, origin));
        assert!(!page.is_empty() && page.len() == mounted.len(), "{what}: {page:?} and {mounted:?}");
        for (page, mounted) in page.iter().zip(&mounted) {
            assert!((*page - origin - *mounted).hypot() < 1e-6, "{what}: {page:?} on the page, {mounted:?} in the placement");
        }
    }
}

/// A live object in an envelope draws with its geometry and raster effects, no Pathfinder effect, and
/// a 3D effect only when it is a blend, an envelope or a repeat.
#[test]
fn a_live_object_in_an_envelope_draws_the_effects_of_its_kind() {
    let children = || vec![Arc::new(stroked()), Arc::new(stroked())];
    let solid = &[crate::EXTRUDE, "distort.transform", "stylize.dropShadow"];
    let kinds: [(&str, NodeKind, &[&str]); 4] = [
        ("blend", NodeKind::Blend { children: children(), spec: Default::default() }, solid),
        ("envelope", squeezed(stroked(), EnvelopeOptions::default()).kind, solid),
        ("repeat", NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(children(), 2.0, 2.0)), solid),
        ("intertwine", NodeKind::Intertwine { children: children() }, &["distort.transform", "stylize.dropShadow"]),
    ];
    for (name, kind, drawn) in kinds {
        let mut live = Node::new(NodeId(110), kind);
        for id in [crate::EXTRUDE, "pathfinder.add", "distort.transform", "stylize.dropShadow"] {
            live.appearance.effects.push(fx(id, json!({})));
        }
        // Without Distort Appearance the effects stay on the bent art.
        let art = crate::expand_live(None, &squeezed(live, EnvelopeOptions::default()));
        let mut ids = vec![];
        for n in &art {
            n.walk(&mut |c| ids.extend(c.appearance.effects.iter().map(|e| e.id.clone())));
        }
        assert_eq!(ids, drawn, "{name}");
    }
}

/// An Intertwine group that its Transform effect moves in an envelope draws there as a group with that
/// effect does, also in a group whose own effect bends, on its own and in a symbol's art.
#[test]
fn an_effect_on_a_group_keeps_the_transform_effect_of_an_intertwine_in_it() {
    let children = vec![Arc::new(stroked()), Arc::new(Node { id: NodeId(104), ..stroked() })];
    let doc_of = |kind| {
        let mut art = Node::new(NodeId(110), kind);
        art.appearance.effects.push(moved(40.0));
        let mut doc = Document::new(400.0, 400.0);
        doc.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art.clone()) });
        (doc, art)
    };
    let (plain, group) = doc_of(NodeKind::Group { children: children.clone(), clip: false });
    let (woven, intertwine) = doc_of(NodeKind::Intertwine { children });
    for (what, group, intertwine) in [("in the group", group, intertwine), ("in a symbol", instance(), instance())] {
        let expected = bent_in(&plain, &effected_group(103, vec![group]));
        assert!(!painted(&expected).is_empty(), "{what}");
        assert_moved(&bent_in(&woven, &effected_group(103, vec![intertwine])), &expected, 0.0, what);
    }
}

/// The fill of a group and a compound shape or Pathfinder operation take the bent shape of an
/// envelope's path, not the outline of its stroke.
#[test]
fn an_envelope_gives_other_shapes_its_paths_without_stroke_outlines() {
    let envelope = squeezed(stroked(), bending());
    let group = Node::group(NodeId(103), vec![Arc::new(envelope.clone())]);
    assert_eq!(member_shapes(None, &group).len(), 1);
    let strokes: Vec<bool> = painted(&shape_art(None, &envelope, None).unwrap()).into_iter().map(|(_, stroke)| stroke).collect();
    assert_eq!(strokes, [false, true], "the path keeps its fill and its stroke");
}

/// So does one in the art of a symbol instance that takes part in a compound shape or a Pathfinder
/// operation.
#[test]
fn an_envelope_in_a_symbol_gives_other_shapes_its_path_without_a_stroke_outline() {
    let art = Node::group(NodeId(107), vec![Arc::new(squeezed(stroked(), bending()))]);
    let instance = Node::new(NodeId(108), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    let hook = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| art.clone());
    let leaves = member_leaves(None, &instance, Some(&hook));
    let strokes: Vec<bool> = leaves.iter().flat_map(painted).map(|(_, stroke)| stroke).collect();
    assert_eq!((leaves.len(), strokes), (1, vec![false, true]), "one path, which keeps its fill and its stroke");
}

/// So does one in a group that takes the shapes of its members, when an effect is on that group or
/// around it, and one that clips.
#[test]
fn an_effect_around_a_group_that_takes_shapes_leaves_stroke_outlines_out_of_them() {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let below = Node::path(NodeId(106), shapes::rectangle(Rect::new(80.0, 80.0, 220.0, 120.0)), look);
    let mut united = Node::group(NodeId(103), vec![Arc::new(below), Arc::new(squeezed(stroked(), bending()))]);
    united.appearance.effects.push(fx("pathfinder.add", json!({})));
    let plain = evaluate_container(None, &united).unwrap();
    assert!(!painted(&plain).is_empty());
    let mut outer = Node::group(NodeId(105), vec![Arc::new(united)]);
    outer.appearance.effects.push(moved(40.0));
    assert_moved(&evaluate_container(None, &outer).unwrap(), &plain, 40.0, "Unite in a group with an effect");

    let mut filled = Node::group(NodeId(103), vec![Arc::new(squeezed(stroked(), bending()))]);
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    filled.appearance = blue.into();
    filled.appearance.effects.push(moved(40.0));
    let filled = evaluate_container(None, &filled).unwrap();
    let blue = |n: &Node| n.appearance.items.iter().any(|i| i.paint().color() == Some(Color::rgb(0.0, 0.0, 1.0)));
    let mut shapes = 0;
    filled.walk(&mut |n| shapes += usize::from(blue(n)));
    assert_eq!(shapes, 1, "the group's fill paints the shape of the path alone");

    let mut clipping = Node::group(NodeId(103), vec![Arc::new(squeezed(stroked(), bending()))]);
    let width = |n: &Node| crate::clip::clip_outline(n).unwrap().0.bounding_box().width();
    let plain = width(&clipping);
    clipping.appearance.effects.push(moved(40.0));
    let effected = width(&clipping);
    // The stroke's outline would make it about 16 pt wider.
    assert!((effected - plain).abs() < 1.0, "the clipping region is that of the path: {effected} and {plain}");
}

/// A stroke at 0% opacity stays a stroke, so one too complex to outline does not stop an edit.
#[test]
fn an_effect_on_an_envelope_leaves_a_clear_stroke_a_stroke() {
    let mut content = stroked();
    content.appearance.stroke_mut().unwrap().opacity = 0.0;
    let mut envelope = squeezed(content, bending());
    envelope.appearance.effects.push(moved(40.0));
    let strokes: Vec<bool> = painted(&reshape(None, &envelope, None).unwrap()).into_iter().map(|(_, stroke)| stroke).collect();
    assert_eq!(strokes, [false, true]);
}

/// The tiles of a pattern fill bend with an envelope that has an effect, as without one.
#[test]
fn an_effect_on_an_envelope_keeps_its_pattern_fills_bent() {
    let dot = shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0));
    let dot = Node::path(NodeId(109), dot, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
    dots.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut doc = Document::new(400.0, 400.0);
    doc.patterns.push(dots);
    let mut content = stroked();
    content.appearance = Appearance::basic(pattern_paint("Dots"), Paint::None, 0.0).into();
    let mut envelope = squeezed(content, bending());
    envelope.appearance.effects.push(moved(40.0));

    let art = reshape(Some(&doc), &envelope, None).unwrap();

    let mut patterns = 0;
    art.walk(&mut |n| {
        let pattern = |i: &&AppearanceItem| matches!(i, AppearanceItem::Fill(f) if matches!(f.paint, Paint::Pattern { .. }));
        patterns += n.appearance.items.iter().filter(pattern).count();
    });
    assert_eq!(patterns, 0, "no pattern fill is left unbent");
    assert!(painted(&art).len() > 1, "the tiles are drawn");
}

/// Paints that tell the parts of the clip group in [`flared`] apart: its pattern's dots, the stroke
/// of its clipping path and the art it clips.
const DOT: [f32; 3] = [0.0, 0.0, 1.0];
const LINE: [f32; 3] = [1.0, 0.0, 0.0];
const ART: [f32; 3] = [0.0, 1.0, 0.0];

fn color([r, g, b]: [f32; 3]) -> Color {
    Color::rgb(r, g, b)
}

/// The corners of a rectangle's outline, clockwise from the top left.
type Ring = [(f64, f64); 4];

// The envelope of `flared` takes (x, y) to (x + xy / 100, y), so each side of an upright rectangle
// stays straight and its corners give the bent shape.
/// The clipping path, (20, 20) to (60, 60).
const REGION: Ring = [(24.0, 20.0), (72.0, 20.0), (96.0, 60.0), (32.0, 60.0)];
/// The dot of the pattern tile that covers the clipping path, (30, 30) to (50, 50).
const BENT_DOT: Ring = [(39.0, 30.0), (65.0, 30.0), (75.0, 50.0), (45.0, 50.0)];
/// The edges of the clipping path's 8 pt stroke, (16, 16) to (64, 64) and (24, 24) to (56, 56).
const BENT_LINE: [Ring; 2] =
    [[(18.56, 16.0), (74.24, 16.0), (104.96, 64.0), (26.24, 64.0)], [(29.76, 24.0), (69.44, 24.0), (87.36, 56.0), (37.44, 56.0)]];
/// The clipped art, (0, 0) to (100, 100).
const BENT_ART: Ring = [(0.0, 0.0), (100.0, 0.0), (200.0, 100.0), (0.0, 100.0)];

fn upright(id: u64, from: f64, to: f64, look: Appearance) -> Node {
    Node::path(NodeId(id), shapes::rectangle(Rect::new(from, from, to, to)), look)
}

fn filled(rgb: [f32; 3]) -> Appearance {
    Appearance::basic(Paint::solid(color(rgb)), Paint::None, 0.0)
}

/// A document whose pattern "Dots" has a 100 pt tile with one dot in it.
fn doc_with_dots() -> Document {
    let mut dots = PatternDef::new("Dots", vec![Arc::new(upright(109, 30.0, 50.0, filled(DOT)))]);
    dots.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut doc = Document::new(400.0, 400.0);
    doc.patterns.push(dots);
    doc
}

/// The paint of a clipping path in [`flared`]: a pattern fill, an 8 pt stroke or both.
fn clip_look(pattern: bool, stroke: bool) -> Appearance {
    let fill = if pattern { pattern_paint("Dots") } else { Paint::None };
    if stroke { Appearance::basic(fill, Paint::solid(color(LINE)), 8.0) } else { Appearance::basic(fill, Paint::None, 0.0) }
}

/// A clip group in a mesh envelope that flares toward its bottom edge: it takes (x, y) of the box
/// (0, 0) to (100, 100) to (x + xy / 100, y). `clip` clips a larger square.
fn flared(clip: Node, options: EnvelopeOptions) -> Node {
    let art = upright(111, 0.0, 100.0, filled(ART));
    let clipped = Node::new(NodeId(112), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    // The unpainted square gives the contents their box, which the clipping path would shrink.
    let content = vec![Arc::new(upright(113, 0.0, 100.0, Appearance::default())), Arc::new(clipped)];
    let points = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0), (200.0, 100.0)].map(Point::from).to_vec();
    // Handles a third of the way along each straight side make the mesh follow that rule exactly.
    let handles = smooth_handles(1, 1, &points);
    Node::new(
        NodeId(101),
        NodeKind::Envelope {
            content,
            kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles }),
            frame: Box::new(Affine::IDENTITY),
            options,
            fidelity: 50.0,
            editing: false,
        },
    )
}

/// A region or paint of [`flared`] in evaluated art: its kind (see [`parts`]), how many clip groups
/// clip it, and its outline.
type Part = (&'static str, usize, &'static [Ring]);

const CLIP: Part = ("clip", 0, &[REGION]);
/// The dots have a clip of their own, in the shape of the fill, inside the clip group.
const DOT_CLIP: Part = ("clip", 1, &[REGION]);
const DOTS: Part = ("dot", 2, &[BENT_DOT]);
const CLIPPED: Part = ("art", 1, &[BENT_ART]);
/// The outline of the stroke paints over the clip group, which does not clip it.
const OUTLINED: Part = ("line", 0, &BENT_LINE);
/// A pattern fill taken out of the clipping path, and one that is still on it.
const PATTERN_INSIDE: Part = ("pattern", 1, &[REGION]);
const PATTERN_ON_CLIP: Part = ("pattern", 0, &[REGION]);
const STROKE_ON_CLIP: Part = ("stroke", 0, &[REGION]);

/// What `art` clips to and paints, in paint order, each with how many clip groups clip it and its
/// outline: "clip" for a clipping path's region, "dot" for a pattern's dot, "line" for the filled
/// outline of the clipping path's stroke, "art" for the clipped art, "pattern" for a pattern fill
/// and "stroke" for a stroke. A clip group does not clip its own clipping path. Paint on anything
/// but a path or compound path, such as a group, is "paint on another object" without an outline.
fn parts(art: &Node) -> Vec<(&'static str, usize, BezPath)> {
    fn add(n: &Node, clips: bool, depth: usize, rows: &mut Vec<(&'static str, usize, BezPath)>) {
        if let Some(outline) = n.stroke_path() {
            if clips {
                rows.push(("clip", depth, outline.clone()));
            }
            for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                let solid = |rgb| item.paint().color() == Some(color(rgb));
                let kind = match item {
                    AppearanceItem::Stroke(_) => "stroke",
                    AppearanceItem::Fill(f) if matches!(f.paint, Paint::Pattern { .. }) => "pattern",
                    AppearanceItem::Fill(_) if solid(DOT) => "dot",
                    AppearanceItem::Fill(_) if solid(LINE) => "line",
                    AppearanceItem::Fill(_) if solid(ART) => "art",
                    AppearanceItem::Fill(_) => "another paint",
                };
                rows.push((kind, depth, outline.clone()));
            }
            return;
        }
        let painted = n.appearance.items.iter().filter(|item| crate::paints(item));
        rows.extend(painted.map(|_| ("paint on another object", depth, BezPath::new())));
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let clips = i == 0 && n.clips();
            add(c, clips, depth + usize::from(n.clips() && !clips), rows);
        }
    }
    let mut rows = vec![];
    add(art, false, 0, &mut rows);
    rows
}

/// The points of each contour of `outline`, its curves flattened, and whether the contour is closed.
fn contours(outline: &BezPath) -> Vec<(Vec<Point>, bool)> {
    let mut contours: Vec<(Vec<Point>, bool)> = vec![];
    flatten(outline, 0.001, |el| match el {
        PathEl::MoveTo(p) => contours.push((vec![p], false)),
        PathEl::LineTo(p) => contours.last_mut().unwrap().0.push(p),
        PathEl::ClosePath => contours.last_mut().unwrap().1 = true,
        _ => {}
    });
    contours
}

/// The area a closed contour through `points` goes around, below zero when it goes the other way.
fn signed_area(points: &[Point]) -> f64 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| a.to_vec2().cross(b.to_vec2())).sum::<f64>() / 2.0
}

/// Do the two edges of a closed stroke's outline go opposite ways? The outline is filled nonzero, so
/// two edges that go the same way fill the inside of the stroke too.
fn leaves_its_inside_open(outline: &BezPath) -> bool {
    match contours(outline).as_slice() {
        [(a, _), (b, _)] => signed_area(a) * signed_area(b) < 0.0,
        _ => false,
    }
}

/// Does the closed contour through `points` go once around `ring`: does each of its segments run
/// along one side, with a point at each corner? It may go either way and have more points along a side.
fn follows(points: &[Point], ring: &[Point; 4]) -> bool {
    const NEAR: f64 = 0.02;
    let sides = [(ring[0], ring[1]), (ring[1], ring[2]), (ring[2], ring[3]), (ring[3], ring[0])];
    let on_side = |p: Point, (a, b): (Point, Point)| {
        let along = ((p - a).dot(b - a) / (b - a).hypot2()).clamp(0.0, 1.0);
        p.distance(a + (b - a) * along) < NEAR
    };
    let mut segments = points.iter().zip(points.iter().cycle().skip(1));
    let along_sides = segments.all(|(&p, &q)| sides.iter().any(|&side| on_side(p, side) && on_side(q, side)));
    let at_corners = ring.iter().all(|corner| points.iter().any(|p| p.distance(*corner) < NEAR));
    // A contour that turns back along the sides goes around no area.
    let around = sides.iter().map(|(a, b)| a.distance(*b)).sum::<f64>();
    along_sides && at_corners && (signed_area(points).abs() - signed_area(ring).abs()).abs() < NEAR * around
}

/// `outline` is made of `rings`, moved right by `by`: one contour for each ring, going once around it.
fn assert_rings(outline: &BezPath, rings: &[Ring], by: f64, what: &str) {
    let contours = contours(outline);
    assert_eq!(contours.len(), rings.len(), "{what}: {outline:?}");
    for ring in rings {
        let ring = ring.map(|(x, y)| Point::new(x + by, y));
        assert!(contours.iter().any(|(points, _)| follows(points, &ring)), "{what}: no contour goes around {ring:?}: {contours:?}");
    }
}

/// An outline with a point at each corner of a ring and none off its sides is still refused when it
/// crosses from side to side, turns back or misses a corner; extra points along a side are fine.
#[test]
fn an_outline_follows_a_ring_only_along_its_sides() {
    let [a, b, c, d] = REGION.map(Point::from);
    let ring = [a, b, c, d];
    let halfway = b.midpoint(c);
    for (points, expected) in [
        (vec![a, b, c, d], true),
        (vec![c, b, a, d], true),
        (vec![halfway, c, d, a, b], true),
        (vec![a, b, c, d, a], true),
        (vec![a, c, b, d], false),
        (vec![a, b, c, d, c, b], false),
        (vec![a, b, halfway, d], false),
    ] {
        assert_eq!(follows(&points, &ring), expected, "{points:?}");
    }
}

/// The outline of a stroke is refused when both its edges go the same way, and a contour without its
/// closing side is told from a closed one, which a stroke draws differently.
#[test]
fn an_outline_is_checked_for_its_open_inside_and_its_closing_side() {
    let edges = |inner_reversed: bool, closed: bool| {
        let mut path = BezPath::new();
        for (ring, reversed) in BENT_LINE.into_iter().zip([false, inner_reversed]) {
            let mut points = ring.map(Point::from);
            if reversed {
                points.reverse();
            }
            path.move_to(points[0]);
            points[1..].iter().for_each(|&p| path.line_to(p));
            if closed {
                path.close_path();
            }
        }
        path
    };
    assert!(leaves_its_inside_open(&edges(true, true)));
    assert!(!leaves_its_inside_open(&edges(false, true)));
    for closed in [true, false] {
        let found: Vec<bool> = contours(&edges(true, closed)).into_iter().map(|(_, closed)| closed).collect();
        assert_eq!(found, [closed, closed]);
    }
}

/// [`parts`] of `art` are `expected`, moved right by `by`. A stroke runs along closed contours, and
/// the outline of one leaves its inside open.
fn assert_parts(art: &Node, expected: &[Part], by: f64, what: &str) {
    let rows = parts(art);
    let drawn: Vec<(&str, usize)> = rows.iter().map(|&(kind, depth, _)| (kind, depth)).collect();
    assert_eq!(drawn, expected.iter().map(|&(kind, depth, _)| (kind, depth)).collect::<Vec<_>>(), "{what}");
    for ((kind, _, outline), (_, _, rings)) in rows.iter().zip(expected) {
        assert_rings(outline, rings, by, &format!("{what}, {kind}"));
        match *kind {
            "stroke" => assert!(contours(outline).iter().all(|(_, closed)| *closed), "{what}: the stroke has no closing side: {outline:?}"),
            "line" => assert!(leaves_its_inside_open(outline), "{what}: the outline fills the inside of the stroke: {outline:?}"),
            _ => {}
        }
    }
}

/// The pattern fill and the stroke of a clipping path bend with an envelope that has an effect, as
/// Envelope Options ask, and the path clips to its own bent shape: the tiles paint behind the
/// clipped art, inside the clip, and the stroke's outline paints over the clip group. With Distort
/// Pattern Fills off the fill stays a pattern fill, and with Distort Appearance off the stroke
/// stays a stroke too.
#[test]
fn an_effect_on_an_envelope_keeps_the_paint_of_a_clipping_path_bent() {
    let doc = doc_with_dots();
    let all = bending();
    let no_patterns = EnvelopeOptions { distort_pattern_fills: false, ..all };
    let no_appearance = EnvelopeOptions { distort_appearance: false, ..all };
    for (what, (fills, strokes), options, expected) in [
        ("both", (true, true), all, vec![CLIP, DOT_CLIP, DOTS, CLIPPED, OUTLINED]),
        ("pattern fill", (true, false), all, vec![CLIP, DOT_CLIP, DOTS, CLIPPED]),
        ("stroke", (false, true), all, vec![CLIP, CLIPPED, OUTLINED]),
        ("both, Distort Pattern Fills off", (true, true), no_patterns, vec![CLIP, PATTERN_INSIDE, CLIPPED, OUTLINED]),
        ("pattern fill, Distort Pattern Fills off", (true, false), no_patterns, vec![CLIP, PATTERN_ON_CLIP, CLIPPED]),
        ("stroke, Distort Pattern Fills off", (false, true), no_patterns, vec![CLIP, CLIPPED, OUTLINED]),
        ("both, Distort Appearance off", (true, true), no_appearance, vec![CLIP, PATTERN_ON_CLIP, STROKE_ON_CLIP, CLIPPED]),
    ] {
        let path = upright(110, 20.0, 60.0, clip_look(fills, strokes));
        let contour = Arc::new(upright(114, 20.0, 60.0, Appearance::default()));
        let mut compound = Node::new(NodeId(110), NodeKind::Compound { children: vec![contour], rule: FillRule::EvenOdd });
        compound.appearance = path.appearance.clone();
        for (shape, clipping) in [("path", path), ("compound path", compound)] {
            let what = format!("{what}, {shape}");
            let envelope = flared(clipping, options);
            assert_parts(&expand_live_deep(Some(&doc), &envelope), &expected, 0.0, &what);

            let mut group = Node::group(NodeId(103), vec![Arc::new(envelope.clone())]);
            group.appearance.effects.push(moved(40.0));
            assert_parts(&evaluate_container(Some(&doc), &group).unwrap(), &expected, 40.0, &format!("{what}, effect on the group"));

            let mut effected = envelope;
            effected.appearance.effects.push(moved(40.0));
            assert_parts(&reshape(Some(&doc), &effected, None).unwrap(), &expected, 40.0, &format!("{what}, effect on the envelope"));
        }
    }
}

/// In a symbol's art, the outlined stroke of that clipping path takes the instance's stroke effects,
/// and its pattern fill, which stays one fill there, takes the fill effects, on the canvas and in
/// print. The region takes neither.
#[test]
fn the_paint_of_a_clipping_path_in_an_envelope_takes_the_instances_row_effects() {
    let mut doc = doc_with_dots();
    let art = flared(upright(110, 20.0, 60.0, clip_look(true, true)), bending());
    doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
    let mut instance = Node::new(NodeId(108), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    let (mut fill, mut stroke) = (FillLayer::new(Paint::None), StrokeLayer::new(Paint::None, 1.0));
    fill.effects.push(moved(3.0));
    stroke.effects.push(moved(7.0));
    instance.appearance.items.extend([AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);

    let mut canvas = art.clone();
    add_instance_row_effects(Some(&doc), &instance, &mut canvas);
    let symbols = doc.symbol_boxes().quick();
    let transfer = InstanceEffectTransfer::new(&symbols);
    let mut print = art;
    transfer.transfer_instance(&instance, &mut print, &|_| true, &|_, _, _, _| None, &HashSet::new()).expect("print takes the art");

    for (what, art) in [("canvas", canvas), ("print", print)] {
        // The effects stay on the rows, so the outlines are where the envelope puts them.
        assert_parts(&art, &[CLIP, PATTERN_INSIDE, CLIPPED, OUTLINED], 0.0, what);
        let mut moves = vec![];
        art.walk(&mut |n| {
            for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                moves.push(item.effects().iter().filter_map(|e| e.params["moveH"].as_f64()).collect::<Vec<_>>());
            }
        });
        assert_eq!(moves, [[3.0], [3.0], [7.0]], "{what}: the pattern fill, the clipped art, then the stroke");
    }
}

/// The paint of that clipping path bends in a linked opacity mask too, on the canvas and in print
/// artwork, which projects the mask with the object.
#[test]
fn projecting_a_linked_mask_bends_the_paint_of_a_clipping_path_in_it() {
    let doc = doc_with_dots();
    let mask = Node::group(NodeId(105), vec![Arc::new(flared(upright(110, 20.0, 60.0, clip_look(true, true)), bending()))]);
    let mut masked = stroked();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let mut canvas = Node::group(NodeId(104), vec![Arc::new(masked)]);
    let mut print = canvas.clone();
    let right = Homography([[1.0, 0.0, 40.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    project_leaves(&mut canvas, &right, Some(&doc));
    assert!(project_leaves_reserving(&mut print, &right, Some(&doc), &|_| true));
    for (what, art) in [("canvas", canvas), ("print", print)] {
        let mask = &art.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
        assert_parts(mask, &[CLIP, DOT_CLIP, DOTS, CLIPPED, OUTLINED], 40.0, what);
    }
}

/// Type "IIII" from (5, 60) at 40 pt in a test font built from the bundled Source Sans 3: two blue
/// characters, then two green ones, which outline as two paths apart from each other.
fn two_run_type(id: u64) -> Node {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    static FONT: std::sync::Once = std::sync::Once::new();
    FONT.call_once(|| {
        vectorcraft_text::FontDb::global().add_font(height_font(true).expect("the test font builds"));
    });
    let style = |color: Color| CharStyle { font_family: HEIGHT_FAMILY.into(), size: 40.0, fill: Paint::solid(color), ..Default::default() };
    let (blue, green) = (style(Color::rgb(0.0, 0.0, 1.0)), style(Color::rgb(0.0, 1.0, 0.0)));
    let mut t = TextObject::point(craft_geom::Point::new(5.0, 60.0), "II", blue);
    t.runs.push(vectorcraft_doc::TextRun::new("II", green));
    Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
}

/// Two overlapping squares of different colors, as a group.
fn two_squares(id: u64) -> Node {
    let square = |k: u64, x: f64, color: Color| {
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id + k), shapes::rectangle(Rect::new(x, 50.0, x + 60.0, 110.0)), look))
    };
    Node::group(NodeId(id), vec![square(1, 50.0, Color::rgb(0.0, 0.0, 1.0)), square(2, 80.0, Color::rgb(0.0, 1.0, 0.0))])
}

/// A document with the symbol "S", whose art is [`two_squares`], and an instance of it.
fn with_instance() -> (Document, Node) {
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(two_squares(120)) });
    (doc, Node::new(NodeId(108), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY }))
}

/// How many groups and layers in `art` combine their members by a Pathfinder effect.
fn combining(art: &Node) -> usize {
    let mut count = 0;
    art.walk(&mut |n| count += usize::from(crate::has_pathfinder(n)));
    count
}

/// `n` with `effects` after its own.
fn with_effects(n: &Node, effects: &[Effect]) -> Node {
    let mut n = n.clone();
    n.appearance.effects.extend(effects.iter().cloned());
    n
}

/// `art` in a group whose Transform effect moves it 40 pt, evaluated.
fn in_moved_group(doc: &Document, art: Node) -> Node {
    let mut group = Node::group(NodeId(103), vec![Arc::new(art)]);
    group.appearance.effects.push(moved(40.0));
    evaluate_container(Some(doc), &group).unwrap()
}

/// A Pathfinder effect on type, a symbol instance or a path does nothing, in an envelope as outside
/// one: the pieces of the object's art stay apart, with a geometry effect beside it and without.
#[test]
fn a_pathfinder_effect_on_one_object_in_an_envelope_combines_nothing() {
    let (doc, instance) = with_instance();
    let plain_options = EnvelopeOptions::default();
    for (what, object, options, pieces) in [
        ("type", two_run_type(102), plain_options, 2),
        ("type, Distort Appearance", two_run_type(102), bending(), 2),
        ("a symbol instance", instance.clone(), plain_options, 2),
        ("a symbol instance, Distort Appearance", instance, bending(), 2),
        ("a path, Distort Appearance", stroked(), bending(), 2),
    ] {
        for geometry in [vec![], vec![fx("path.offsetPath", json!({ "offset": 1 }))]] {
            let what = format!("{what}, {} geometry effects", geometry.len());
            let without = with_effects(&object, &geometry);
            let with = with_effects(&without, &[fx("pathfinder.add", json!({}))]);
            let drawn = |n: Node| expand_live_deep(Some(&doc), &squeezed(n, options));
            let art = drawn(with);
            assert_eq!(combining(&art), 0, "{what}: no group combines its members");
            let (moved, want) = (in_moved_group(&doc, art), in_moved_group(&doc, drawn(without)));
            assert_eq!(painted(&want).len(), pieces, "{what}: its own pieces");
            assert_moved(&moved, &want, 0.0, &what);
        }
    }
}

/// The tiles of a pattern fill that bend with an envelope are not combined either.
#[test]
fn a_pathfinder_effect_on_a_path_with_a_bent_pattern_fill_combines_nothing() {
    let dot = shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0));
    let dot = Node::path(NodeId(109), dot, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
    dots.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut doc = Document::new(400.0, 400.0);
    doc.patterns.push(dots);
    let mut content = stroked();
    content.appearance = Appearance::basic(pattern_paint("Dots"), Paint::None, 0.0).into();
    let drawn = |n: Node| expand_live_deep(Some(&doc), &squeezed(n, bending()));
    let art = drawn(with_effects(&content, &[fx("pathfinder.add", json!({}))]));
    assert_eq!(combining(&art), 0, "no group combines the tiles");
    let (moved, want) = (in_moved_group(&doc, art), in_moved_group(&doc, drawn(content)));
    assert!(painted(&want).len() > 1, "the tiles are drawn");
    assert_moved(&moved, &want, 0.0, "the tiles");
}

/// A group in an envelope keeps its Pathfinder effect, which combines its members.
#[test]
fn a_pathfinder_effect_on_a_group_in_an_envelope_combines_its_members() {
    let doc = Document::new(400.0, 400.0);
    let united = with_effects(&two_squares(110), &[fx("pathfinder.add", json!({}))]);
    let art = expand_live_deep(Some(&doc), &squeezed(united, bending()));
    assert_eq!(combining(&art), 1);
    assert_eq!(painted(&in_moved_group(&doc, art)).len(), 1, "one shape is left of the two squares");
}

/// Outside an envelope too, the art that geometry effects make of one object is not combined by its
/// Pathfinder effect: in a group with an effect, and in an export. A hidden Pathfinder effect stays
/// listed on that art.
#[test]
fn a_pathfinder_effect_on_one_object_with_a_geometry_effect_combines_nothing() {
    let (doc, instance) = with_instance();
    let offset = || fx("path.offsetPath", json!({ "offset": 1 }));
    let mut own_row = stroked();
    own_row.appearance.items[0].effects_mut().push(offset());
    for (what, object, geometry) in [
        ("type", two_run_type(102), vec![offset()]),
        ("moved type", two_run_type(102), vec![moved(30.0)]),
        ("a symbol instance", instance, vec![offset()]),
        ("a path whose fill has an effect", own_row, vec![]),
    ] {
        let without = with_effects(&object, &geometry);
        let with = with_effects(&without, &[fx("pathfinder.add", json!({}))]);
        assert_moved(&in_moved_group(&doc, with.clone()), &in_moved_group(&doc, without.clone()), 0.0, &format!("{what}, in a group"));

        let exported = |n: Node| {
            let mut doc = doc.clone();
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, n).unwrap();
            Arc::clone(&bake_document(&doc).unwrap().layers[0])
        };
        let art = exported(with);
        assert_eq!(combining(&art), 0, "{what}, exported");
        assert_moved(&art, &exported(without), 0.0, &format!("{what}, exported"));
    }

    let hidden = Effect { visible: false, ..fx("pathfinder.add", json!({})) };
    let art = reshape(Some(&doc), &with_effects(&two_run_type(102), &[offset(), hidden.clone()]), None).unwrap();
    assert_eq!(art.appearance.effects, [hidden]);
}

/// An envelope in a linked opacity mask is projected with its strokes bent, in print artwork, which
/// charges what it makes, as on the canvas.
#[test]
fn projecting_a_linked_mask_bends_the_strokes_of_an_envelope_in_it() {
    let mask = Node::group(NodeId(105), vec![Arc::new(squeezed(stroked(), bending()))]);
    let mut masked = stroked();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    let mut canvas = Node::group(NodeId(104), vec![Arc::new(masked)]);
    let mut print = canvas.clone();
    let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
    project_leaves(&mut canvas, &h, None);
    assert!(project_leaves_reserving(&mut print, &h, None, &|_| true));
    let mask_of = |art: &Node| Arc::clone(&art.children().unwrap()[0].extras().mask.as_ref().unwrap().art);
    let (canvas, print) = (mask_of(&canvas), mask_of(&print));
    let strokes: Vec<bool> = painted(&canvas).into_iter().map(|(_, stroke)| stroke).collect();
    assert_eq!(strokes, [false, false], "the fill, then the outlined stroke");
    assert_moved(&print, &canvas, 0.0, "print");
}
