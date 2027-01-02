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

/// The art of an envelope for effects of its own bends the instance in it, as it bends the same paths without
/// a symbol. The paths cover the square that stands for the instance, so both map from one box.
#[test]
fn the_art_of_an_envelope_bends_the_instances_in_it() {
    type Art = fn(Option<&Document>, &Node, Option<&Node>) -> Option<Node>;
    let path = |id, r| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(r), look))
    };
    let middle = Rect::new(-4.0, -4.0, 4.0, 4.0);
    let paths = Node::group(NodeId(104), vec![path(102, Rect::new(-10.0, -10.0, 10.0, 10.0)), path(103, middle)]);
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(paths.clone()) });
    let functions: [(&str, Art); _] = [("canvas_art", crate::canvas_art), ("outline_art", crate::outline_art)];
    for options in [bending(), EnvelopeOptions::default()] {
        for (what, art) in functions {
            let drawn = art(Some(&doc), &squeezed(instance(), options), None).unwrap();
            let plain = art(Some(&doc), &squeezed(paths.clone(), options), None).unwrap();
            let mut instances = 0;
            drawn.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
            assert_eq!((instances, painted(&plain).len()), (0, 2), "{what}");
            let bent = painted(&plain)[1].0;
            assert!((bent.height() - middle.height()).abs() + (bent.width() - middle.width()).abs() > 1.0, "{what}: bent to {bent:?}");
            assert_moved(&drawn, &plain, 0.0, what);
        }
    }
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
    // An envelope measures an instance as the 20 pt square around the origin, which the art fills here.
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0);
    let art = Node::path(NodeId(102), shapes::rectangle(Rect::new(-9.0, -9.0, 9.0, 9.0)), look);
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let nest = |group: &dyn Fn(Node) -> Node| (0..5).fold(instance(), |n, _| group(squeezed(n, bending())));
    let plain = bent_in(&doc, &nest(&|n| Node::group(NodeId(103), vec![Arc::new(n)])));
    assert!(painted(&plain).len() >= 2, "the fill and the outlined stroke");
    assert_moved(&bent_in(&doc, &nest(&|n| effected_group(103, vec![n]))), &plain, 0.0, "five groups with effects");
}

/// Symbol art far past the square that an envelope maps from grows with each envelope around it. Its
/// paths are not cut into 64 times as many pieces by each of them.
#[test]
fn nested_envelopes_cut_art_past_a_symbols_square_into_a_bounded_number_of_pieces() {
    let nested = (0..3).fold(instance(), |n, _| squeezed(n, EnvelopeOptions::default()));
    let mut most = 0;
    expand_live_deep(Some(&doc_with_square()), &nested).walk(&mut |n| most = most.max(n.path_data().map_or(0, |p| p.anchor_count())));
    assert!(most > 4 && most <= 200_000, "{most} anchors");
}

/// What a document stores for a file that [`placed`] read: its bytes, of which there are none.
fn empty_file() -> vectorcraft_doc::ImageBlob {
    vectorcraft_doc::ImageBlob::new("application/json", vec![])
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
    let mut doc = doc;
    doc.images.insert("envelope-stored-outlines".into(), empty_file());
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
    doc.images.insert("envelope-mounted-patterns".into(), empty_file());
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
        let mounted = starts(&crate::expand_live_deep_mounted(&doc, &mounted, origin, Affine::IDENTITY));
        assert!(!page.is_empty() && page.len() == mounted.len(), "{what}: {page:?} and {mounted:?}");
        for (page, mounted) in page.iter().zip(&mounted) {
            assert!((*page - origin - *mounted).hypot() < 1e-6, "{what}: {page:?} on the page, {mounted:?} in the placement");
        }
    }
}

/// A live object in an envelope draws with its geometry, 3D and raster effects. A Pathfinder effect
/// stays when the 3D effect of the live object builds faces for it to combine.
#[test]
fn a_live_object_in_an_envelope_draws_the_effects_of_its_kind() {
    let children = || vec![Arc::new(stroked()), Arc::new(stroked())];
    let effects = [crate::EXTRUDE, "pathfinder.add", "distort.transform", "stylize.dropShadow"];
    let file = placed("envelope-live-effects", Document::new(400.0, 400.0), stroked());
    let kinds = [
        ("blend", NodeKind::Blend { children: children(), spec: Default::default() }),
        ("envelope", squeezed(stroked(), EnvelopeOptions::default()).kind),
        ("repeat", NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(children(), 2.0, 2.0))),
        ("intertwine", NodeKind::Intertwine { children: children() }),
        ("placed document", file.kind),
    ];
    for (name, kind) in kinds {
        let mut live = Node::new(NodeId(110), kind);
        for id in effects {
            live.appearance.effects.push(fx(id, json!({})));
        }
        // Without Distort Appearance the effects stay on the bent art.
        let art = crate::expand_live(None, &squeezed(live, EnvelopeOptions::default()));
        let mut ids = vec![];
        for n in &art {
            n.walk(&mut |c| ids.extend(c.appearance.effects.iter().map(|e| e.id.clone())));
        }
        assert_eq!(ids, effects, "{name}");
    }
}

/// The effects of a group with a 3D effect in an envelope with Distort Appearance all apply in order
/// before the envelope bends what they make, so the geometry effect listed after the 3D effect still
/// reshapes the solid.
#[test]
fn a_group_with_a_3d_effect_in_an_envelope_keeps_its_effects_in_order() {
    let mut group = extruded(&Node::group(NodeId(103), vec![Arc::new(stroked())]), false);
    group.appearance.effects.push(moved(40.0));
    assert!(crate::bake_container_appearance(None, &group, true).is_none());
    let solid = crate::solid_art_drawn_in(None, &group).expect("the solid, moved");
    // An unpainted path around both gives them one box to bend from.
    let frame = Node::path(NodeId(109), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::default());
    let squeezed = |n: Node, options| squeezed(Node::group(NodeId(111), vec![Arc::new(frame.clone()), Arc::new(n)]), options);
    let art = expand_live_deep(None, &squeezed(group, bending()));
    let mut ids = vec![];
    art.walk(&mut |c| ids.extend(c.appearance.effects.iter().map(|e| e.id.clone())));
    assert!(ids.is_empty(), "{ids:?}");
    let bent = expand_live_deep(None, &squeezed(solid, bending()));
    assert!(painted(&bent).len() > 1, "the faces");
    assert_moved(&art, &bent, 0.0, "the moved solid");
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

/// The stroke of its own of a group in an envelope, and a Pathfinder operation there, take the bent
/// shape of the path of an envelope in the group, not the outline of that path's stroke.
#[test]
fn a_group_in_an_envelope_leaves_stroke_outlines_out_of_its_own_stroke() {
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.x1 - b.x1, a.y0 - b.y0, a.y1 - b.y1].iter().all(|e| e.abs() < 1.0);
    let inner = squeezed(stroked(), bending());
    let bent = painted(&expand_live_deep(None, &inner))[0].0;
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    for by in [None, Some(40.0)] {
        let expected = bent + Vec2::new(by.unwrap_or(0.0), 0.0);
        let effected = |mut group: Node| {
            group.appearance.effects.extend(by.map(moved));
            crate::bake_container_appearance(None, &group, true).expect("the group's appearance is baked")
        };
        let mut own = Node::group(NodeId(103), vec![Arc::new(inner.clone())]);
        own.appearance.items.push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(green.clone(), 2.0)));
        let mut rows = vec![];
        effected(own).walk(&mut |n| {
            rows.extend(n.appearance.items.iter().filter(|i| *i.paint() == green).map(|_| n.geometric_bounds().expect("a shape")));
        });
        assert!(matches!(rows[..], [b] if near(b, expected)), "moved by {by:?}: {rows:?}, and the path {expected:?}");

        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let above = Node::path(NodeId(106), shapes::rectangle(Rect::new(95.0, 80.0, 105.0, 120.0)), look);
        let mut united = Node::group(NodeId(103), vec![Arc::new(inner.clone()), Arc::new(above)]);
        united.appearance.effects.push(fx("pathfinder.add", json!({})));
        let bounds = painted(&effected(united)).into_iter().map(|(b, _)| b).reduce(|a, b| a.union(b)).expect("the united shape");
        assert!(near(bounds, expected), "moved by {by:?}: the united shape {bounds:?}, and the path {expected:?}");
    }
}

/// An effect on a group in an envelope reshapes a stroke with a gradient along or across it in an
/// envelope in the group, and what the outer envelope draws of the stroke moves with it.
#[test]
fn an_effect_on_a_group_moves_a_gradient_stroke_in_an_envelope_in_it() {
    use vectorcraft_doc::StrokeGradientMode;
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};

    let doc = Document::new(400.0, 400.0);
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(gradient, 16.0);
        stroke.gradient_mode = mode;
        let mut path = stroked();
        path.appearance.items.retain(|i| matches!(i, AppearanceItem::Fill(_)));
        path.appearance.items.push(AppearanceItem::Stroke(stroke));
        let group = |by: f64| {
            let mut group = Node::group(NodeId(103), vec![Arc::new(squeezed(path.clone(), bending()))]);
            group.appearance.effects.push(moved(by));
            group
        };
        let baked = |by: f64| crate::bake_container_appearance(None, &group(by), true).expect("the group's effect is baked");
        let (moved_art, plain) = (baked(40.0), baked(10.0));
        assert!(painted(&plain).iter().any(|(_, stroke)| *stroke), "{mode:?}: the stroke stays one for the group's effect");
        assert_moved(&moved_art, &plain, 30.0, &format!("{mode:?}, the group's art"));

        // The outer envelope makes the stroke gradient meshes, which lie where the stroke is. They are
        // clipped to its outline, and drawn as pieces of one color each.
        let meshes = |by: f64| {
            let mut bounds = vec![];
            bent_in(&doc, &group(by)).walk(&mut |n| {
                for art in n.children().into_iter().flatten().skip(1).filter(|_| n.clips()) {
                    bounds.extend(painted(art).into_iter().map(|(b, _)| b));
                }
            });
            bounds.into_iter().reduce(|a: Rect, b| a.union(b)).expect("the stroke's meshes")
        };
        // A path with that stroke alone is its own art, so an envelope does not bake it again and again.
        let mut alone = path.clone();
        alone.appearance.items.retain(|i| matches!(i, AppearanceItem::Stroke(_)));
        assert!(crate::bake::bake_appearance_for_effects(None, &alone).is_none(), "{mode:?}: the stroke alone");
        assert!(crate::bake::bake_appearance_for_effects(None, &path).is_some(), "{mode:?}: the fill and the stroke apart");

        // A compound path becomes one path, whatever paint its contours have of their own.
        let mut compound = Node::new(NodeId(104), NodeKind::Compound { children: vec![Arc::new(stroked())], rule: craft_geom::FillRule::NonZero });
        compound.appearance = alone.appearance.clone();
        assert!(crate::bake::bake_appearance_for_effects(None, &compound).is_some(), "{mode:?}: a compound path with the stroke alone");

        // The outer envelope bends the art it moves over, so the meshes move by about the 30 pt between
        // the two effects and not by all of them.
        let (far, close) = (meshes(40.0), meshes(10.0));
        let shifts = [far.x0 - close.x0, far.x1 - close.x1];
        assert!(shifts.iter().all(|s| (15.0..45.0).contains(s)), "{mode:?}: the meshes {far:?} and {close:?}");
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

/// The strokes in a scaled pattern's tiles are as wide in an envelope that has an effect as in one
/// without.
#[test]
fn an_effect_on_an_envelope_keeps_the_strokes_of_a_scaled_pattern() {
    let line = shapes::line(Point::new(2.0, 5.0), Point::new(8.0, 5.0));
    let line = Node::path(NodeId(109), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let mut lines = PatternDef::new("Lines", vec![Arc::new(line)]);
    lines.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    let mut doc = Document::new(400.0, 400.0);
    doc.patterns.push(lines);
    let mut content = stroked();
    let paint = Paint::Pattern { pattern: "Lines".into(), xf: Affine::scale(4.0) };
    content.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
    // A mesh that keeps the shape of what is in it.
    let points = [(50.0, 50.0), (150.0, 50.0), (50.0, 150.0), (150.0, 150.0)].map(|(x, y)| Point::new(x, y)).to_vec();
    let mut envelope = squeezed(content, bending());
    let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
    **kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] };
    let plain = expand_live_deep(Some(&doc), &envelope);
    envelope.appearance.effects.push(moved(40.0));

    let art = reshape(Some(&doc), &envelope, None).unwrap();

    let lines: Vec<Rect> = painted(&art).into_iter().map(|(b, _)| b).filter(|b| b.width() < 30.0).collect();
    assert!(!lines.is_empty(), "the tiles are drawn");
    assert!(lines.iter().all(|b| (b.width() - 24.0).abs() < 0.01 && (b.height() - 4.0).abs() < 0.01), "{lines:?}");
    assert_moved(&art, &plain, 40.0, "the tiles");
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
/// and its pattern fill takes the fill effects as one fill: a pattern on the canvas, and the group of
/// its bent tiles in print. The region takes neither.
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

    let moves_of = |effects: &[Effect]| effects.iter().filter_map(|e| e.params["moveH"].as_f64()).collect::<Vec<_>>();
    let printed = vec![vec![3.0], vec![], vec![3.0], vec![7.0]];
    for (what, art, expected, expected_moves) in [
        ("canvas", canvas, vec![CLIP, PATTERN_INSIDE, CLIPPED, OUTLINED], vec![vec![3.0], vec![3.0], vec![7.0]]),
        ("print", print, vec![CLIP, DOT_CLIP, DOTS, CLIPPED, OUTLINED], printed),
    ] {
        // The effects stay on the rows and the tiles, so the outlines are where the envelope puts them.
        assert_parts(&art, &expected, 0.0, what);
        let mut moves = vec![];
        art.walk(&mut |n| {
            if n.extras().pattern_tiles {
                moves.push(moves_of(&n.appearance.effects));
            }
            for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                moves.push(moves_of(item.effects()));
            }
        });
        assert_eq!(moves, expected_moves, "{what}: the pattern fill or its tiles and their dot, the clipped art, then the stroke");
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

/// A Pathfinder effect on type in an envelope combines the letters before the envelope bends them, with
/// a geometry effect beside it and without: Add makes one shape of the two runs.
#[test]
fn a_pathfinder_effect_on_type_in_an_envelope_combines_its_letters() {
    let doc = Document::new(400.0, 400.0);
    for options in [EnvelopeOptions::default(), bending()] {
        for geometry in [vec![], vec![fx("path.offsetPath", json!({ "offset": 1 }))]] {
            let what = format!("Distort Appearance {}, {} geometry effects", options.distort_appearance, geometry.len());
            let without = with_effects(&two_run_type(102), &geometry);
            let with = with_effects(&without, &[fx("pathfinder.add", json!({}))]);
            let drawn = |n: Node| in_moved_group(&doc, expand_live_deep(Some(&doc), &squeezed(n, options)));
            let (united, apart) = (painted(&drawn(with)), painted(&drawn(without)));
            assert_eq!((united.len(), apart.len()), (1, 2), "{what}: {united:?} and {apart:?}");
            let around = apart[0].0.union(apart[1].0);
            let edges = [united[0].0.x0 - around.x0, united[0].0.x1 - around.x1, united[0].0.y0 - around.y0, united[0].0.y1 - around.y1];
            assert!(edges.iter().all(|e| e.abs() < 0.2), "{what}: {united:?} and {around:?}");
        }
    }
}

/// A Pathfinder effect on a symbol instance or a path does nothing, in an envelope as outside
/// one: the pieces of the object's art stay apart, with a geometry effect beside it and without.
#[test]
fn a_pathfinder_effect_on_one_object_in_an_envelope_combines_nothing() {
    let (doc, instance) = with_instance();
    let plain_options = EnvelopeOptions::default();
    for (what, object, options, pieces) in [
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

/// With a visible 3D effect before or after it, the Pathfinder effect of type in an envelope stays on
/// the group of its bent art and combines its faces, not its flat pieces. A symbol instance's stays
/// off its art, since it does nothing on the faces either. A path with a pattern fill that Distort
/// Appearance bends is bent as those faces, with a 3D effect on its fill too. The effect stays off that
/// art when the 3D effect is hidden, which leaves flat pieces and tiles.
#[test]
fn a_pathfinder_effect_with_a_3d_effect_stays_on_the_art_of_an_object() {
    let carrying = |art: &Node| {
        let mut count = 0;
        art.walk(&mut |n| count += usize::from(n.appearance.effects.iter().any(|e| e.visible && crate::is_pathfinder(&e.id))));
        count
    };
    let (mut doc, instance) = with_instance();
    let dot = shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0));
    let dot = Node::path(NodeId(109), dot, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
    dots.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    doc.patterns.push(dots);
    let mut patterned = stroked();
    patterned.appearance = Appearance::basic(pattern_paint("Dots"), Paint::None, 0.0).into();
    let (extrude, add) = (extrude(), fx("pathfinder.add", json!({})));
    let hidden = Effect { visible: false, ..extrude.clone() };
    for (order, effects, kept) in [
        ("after it", [extrude.clone(), add.clone()], 1),
        ("before it", [add.clone(), extrude.clone()], 1),
        ("after a hidden one", [hidden, add.clone()], 0),
    ] {
        for (what, object, kept) in [("type", two_run_type(102), kept), ("a symbol instance", instance.clone(), 0)] {
            let art = expand_live_deep(Some(&doc), &squeezed(with_effects(&object, &effects), EnvelopeOptions::default()));
            assert_eq!((carrying(&art), combining(&art)), (kept, 0), "{what}, {order}");
        }
        let art = expand_live_deep(Some(&doc), &squeezed(with_effects(&patterned, &effects), bending()));
        assert_eq!((carrying(&art), combining(&art)), (kept, kept), "a path with a pattern fill, {order}");
    }
    let mut on_fill = with_effects(&patterned, &[add]);
    on_fill.appearance.items[0].effects_mut().push(extrude);
    let art = expand_live_deep(Some(&doc), &squeezed(on_fill, bending()));
    assert_eq!((carrying(&art), combining(&art)), (1, 1), "the 3D effect on the pattern fill");
}

/// The Pathfinder effect of a group in an envelope combines its members: with Distort Appearance before
/// the envelope bends them, else on the bent art, which keeps it.
#[test]
fn a_pathfinder_effect_on_a_group_in_an_envelope_combines_its_members() {
    let doc = Document::new(400.0, 400.0);
    let united = with_effects(&two_squares(110), &[fx("pathfinder.add", json!({}))]);
    for (options, kept) in [(EnvelopeOptions::default(), 1), (bending(), 0)] {
        let art = expand_live_deep(Some(&doc), &squeezed(united.clone(), options));
        assert_eq!(combining(&art), kept, "{options:?}");
        let shapes = if kept == 0 { painted(&art).len() } else { painted(&in_moved_group(&doc, art)).len() };
        assert_eq!(shapes, 1, "one shape is left of the two squares: {options:?}");
    }
}

/// Outside an envelope too, the art that geometry effects make of an object other than type is not
/// combined by its Pathfinder effect: in a group with an effect, and in an export. A hidden Pathfinder
/// effect stays listed on the art of type.
#[test]
fn a_pathfinder_effect_on_one_object_with_a_geometry_effect_combines_nothing() {
    let (doc, instance) = with_instance();
    let offset = || fx("path.offsetPath", json!({ "offset": 1 }));
    let mut own_row = stroked();
    own_row.appearance.items[0].effects_mut().push(offset());
    for (what, object, geometry) in [("a symbol instance", instance, vec![offset()]), ("a path whose fill has an effect", own_row, vec![])] {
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

fn extrude() -> Effect {
    fx("threeD.extrude", json!({ "depth": 20, "position": "isometricTop" }))
}

/// `n` with Extrude & Bevel on the object itself, or `on_fill` on a red fill of its own.
fn extruded(n: &Node, on_fill: bool) -> Node {
    let mut n = n.clone();
    if on_fill {
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        n.appearance.items[0].effects_mut().push(extrude());
    } else {
        n.appearance.effects.push(extrude());
    }
    n
}

/// What the 3D effects in `art` paint, as the canvas draws it: the faces of each object with one,
/// combined by the Pathfinder effects that object has.
fn painted_faces(doc: &Document, art: &Node) -> Vec<(Rect, bool)> {
    let mut rows = vec![];
    art.walk(&mut |n| {
        if crate::has_solid(n) {
            let faces = crate::solid_art_drawn_in(Some(doc), n).expect("the solids build");
            rows.extend(painted(&evaluate_container(Some(doc), &faces).unwrap_or(faces)));
        }
    });
    rows
}

/// A placed document in an envelope builds the solid of its 3D effect, as outside one. The crossed box
/// that Outline mode shows for it draws flat.
#[test]
fn a_placed_document_in_an_envelope_builds_the_solid_of_its_3d_effect() {
    let mut doc = Document::new(400.0, 400.0);
    doc.images.insert("envelope-solid".into(), empty_file());
    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
    let object = extruded(&placed("envelope-solid", Document::new(400.0, 400.0), square), false);
    let faces = || painted_faces(&doc, &expand_live_deep(Some(&doc), &squeezed(object.clone(), EnvelopeOptions::default())));
    assert!(!faces().is_empty());
    let _crossed = vectorcraft_doc::placed_document::Crossed::set(true);
    assert!(faces().is_empty());
}

/// A Pathfinder effect combines the faces that a 3D effect builds from an object in an envelope,
/// as from the object outside one: on the object itself, and on a fill of type.
#[test]
fn a_pathfinder_effect_combines_the_faces_of_a_bent_object() {
    let doc = Document::new(400.0, 400.0);
    for (what, object, on_fill) in [("type", two_run_type(102), false), ("type, on its fill", two_run_type(102), true)] {
        let without = extruded(&object, on_fill);
        let with = with_effects(&without, &[fx("pathfinder.add", json!({}))]);
        let drawn = |n: Node| expand_live_deep(Some(&doc), &squeezed(n, EnvelopeOptions::default()));
        let (art, plain) = (drawn(with), drawn(without));
        assert_eq!(combining(&art), 0, "{what}: its flat pieces are not combined");
        let (combined, apart) = (painted_faces(&doc, &art), painted_faces(&doc, &plain));
        assert!(!combined.is_empty() && combined.len() < apart.len(), "{what}: {} and {}", combined.len(), apart.len());

        // Expanded into a document, it draws the same faces.
        let mut settled = art;
        crate::settle_object_pieces(&doc, &mut settled, false);
        assert_eq!(painted_faces(&doc, &settled), combined, "{what}");

        // So does the Pathfinder effect listed before the 3D effect, and a second 3D effect after the
        // one that is drawn leaves the faces combined.
        if !on_fill {
            let before = extruded(&with_effects(&object, &[fx("pathfinder.add", json!({}))]), false);
            assert_eq!(painted_faces(&doc, &drawn(before)), combined, "{what}, the Pathfinder effect first");
            let later = [fx("pathfinder.add", json!({})), fx("threeD.rotate", json!({}))];
            let twice = painted_faces(&doc, &drawn(with_effects(&extruded(&object, false), &later)));
            assert_eq!(twice, combined, "{what}, with a second 3D effect");
        }
    }
}

/// A Pathfinder effect combines the faces that a 3D effect builds from a live object inside another
/// live object, as it does for the object on its own.
#[test]
fn a_pathfinder_effect_combines_the_faces_of_a_live_object_in_another() {
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let doc = Document::new(400.0, 400.0);
    let squares = |id: u64| two_squares(id).children().expect("the squares").clone();
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    let kinds = [
        ("blend", NodeKind::Blend { children: squares(110), spec: Box::new(spec) }),
        ("repeat", NodeKind::Repeat(RepeatSpec::mirror(squares(110), 90.0, 0.0))),
        ("Intertwine group", NodeKind::Intertwine { children: squares(110) }),
        ("envelope", squeezed(two_squares(110), EnvelopeOptions::default()).kind),
    ];
    for (what, kind) in kinds {
        let apart = extruded(&Node::new(NodeId(102), kind), false);
        let united = with_effects(&apart, &[fx("pathfinder.add", json!({}))]);
        let faces = |n: Node| {
            let alone = painted_faces(&doc, &n).len();
            let woven = Node::new(NodeId(101), NodeKind::Intertwine { children: vec![Arc::new(n.clone())] });
            let repeated = Node::new(NodeId(101), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(n.clone())], 90.0, 0.0)));
            let bent = squeezed(n, EnvelopeOptions::default());
            let inside = [woven, repeated, bent].map(|outer| {
                let mut art = crate::reshape::evaluated(Some(&doc), &outer);
                assert_eq!(combining(&art), 0, "{what}: its flat pieces are not combined");
                let drawn = painted_faces(&doc, &art).len();
                // Expanded into a document, it draws the same faces.
                crate::settle_object_pieces(&doc, &mut art, false);
                assert_eq!(painted_faces(&doc, &art).len(), drawn, "{what}: settled");
                drawn
            });
            (alone, inside)
        };
        let ((one, [woven, repeated, bent]), (more, plain)) = (faces(united), faces(apart));
        assert!(one > 0 && one < more, "{what}: {one} and {more} faces");
        assert_eq!(woven, one, "{what} in an Intertwine group");
        assert!(repeated > 0 && repeated < plain[1], "{what} in a repeat: {repeated} and {}", plain[1]);
        assert!(bent > 0 && bent < plain[2], "{what} in an envelope: {bent} and {}", plain[2]);
    }
}

/// The Pathfinder effect of a symbol instance does nothing on its 3D faces, in an envelope as outside
/// one: the bent instance draws the faces it has without that effect, which its art does not carry.
#[test]
fn a_pathfinder_effect_leaves_the_faces_of_a_bent_symbol_instance_apart() {
    let (doc, instance) = with_instance();
    let add = || fx("pathfinder.add", json!({}));
    let drawn = |n: Node| expand_live_deep(Some(&doc), &squeezed(n, EnvelopeOptions::default()));
    let plain = painted_faces(&doc, &drawn(extruded(&instance, false)));
    assert!(plain.len() > 1);
    for (order, n) in [
        ("after the 3D effect", with_effects(&extruded(&instance, false), &[add()])),
        ("before it", extruded(&with_effects(&instance, &[add()]), false)),
    ] {
        let art = drawn(n);
        art.walk(&mut |n| assert!(n.appearance.effects.iter().all(|e| !crate::is_pathfinder(&e.id)), "{order}"));
        assert_eq!(painted_faces(&doc, &art), plain, "{order}");
    }
}

/// When the 3D effect of bent type builds nothing (Revolve of more points than it takes), the type's
/// Pathfinder effect leaves its flat characters apart, as outside an envelope.
#[test]
fn a_pathfinder_effect_leaves_the_flat_pieces_of_a_bent_object_apart() {
    let doc = Document::new(400.0, 400.0);
    let mut large = two_run_type(102);
    let NodeKind::Text(t) = &mut large.kind else { panic!("type") };
    for run in &mut t.runs {
        run.style.size = 800.0;
    }
    let (roughen, revolve) = (fx("distort.roughen", json!({ "size": 1, "detail": 100 })), fx(crate::REVOLVE, json!({ "segments": 128 })));
    let bent = with_effects(&large, &[roughen, revolve, fx("pathfinder.add", json!({}))]);
    let art = expand_live_deep(Some(&doc), &squeezed(bent, EnvelopeOptions::default()));

    let mut drawn = vec![];
    art.walk(&mut |n| {
        if crate::has_revolve(n) {
            assert!(crate::revolve_art_drawn_in(Some(&doc), n).is_none(), "too many points for faces");
            drawn.push(painted(&evaluate_container(Some(&doc), n).unwrap_or_else(|| n.clone())).len());
        }
    });
    assert_eq!(drawn, [2], "the blue and the green characters are left");

    // Expanded into a document, which saves no mark of the pieces, the group has no Pathfinder effect.
    let mut settled = art;
    crate::settle_object_pieces(&doc, &mut settled, false);
    let mut revolved = 0;
    settled.walk(&mut |n| {
        assert!(!n.extras().object_pieces);
        assert!(n.appearance.effects.iter().all(|e| !crate::is_pathfinder(&e.id)));
        revolved += usize::from(crate::has_revolve(n));
    });
    assert_eq!(revolved, 1);
}

/// Settling the group of an expanded blend builds its solids once more to learn whether there are
/// faces to combine. The evaluation around it is not charged for them: it can still make all the
/// objects it was allowed, and nothing was refused.
#[test]
fn settling_an_expanded_blend_takes_nothing_from_the_budget() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec, charge_generated, generation_refusals, with_generation_budget};
    let doc = Document::new(400.0, 400.0);
    let bar = |id: u64, x: f64, color: Color| {
        let shape = shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0));
        Arc::new(Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(color), Paint::None, 0.0)))
    };
    let blend = |id: u64, children: Vec<Arc<Node>>| {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(20), ..Default::default() };
        Node::new(NodeId(id), NodeKind::Blend { children, spec: Box::new(spec) })
    };
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let inner = Arc::new(blend(110, vec![bar(111, 0.0, red), bar(112, 200.0, blue)]));
    let picture = vectorcraft_doc::ImageObject {
        key: "picture".into(),
        width: 40,
        height: 40,
        xf: Affine::translate((300.0, 0.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    // A 3D effect builds nothing from art that holds an image.
    for (member, faces) in [(bar(113, 300.0, blue), true), (Arc::new(Node::new(NodeId(113), NodeKind::Image(Box::new(picture)))), false)] {
        let outer = with_effects(&blend(120, vec![inner.clone(), member]), &[extrude(), fx("pathfinder.add", json!({}))]);
        let NodeKind::Blend { children, .. } = &outer.kind else { panic!("a blend") };
        let mut group = Node::group(NodeId(121), children.clone());
        group.take_effects_as_group(&outer);
        assert!(group.awaits_faces());
        with_generation_budget(10, || {
            let refusals = generation_refusals();
            crate::settle_object_pieces(&doc, &mut group, false);
            assert_eq!(generation_refusals(), refusals, "faces: {faces}");
            assert!(charge_generated(10), "faces: {faces}: the budget is whole");
        });
        assert!(!group.extras().object_pieces);
        let combines = group.appearance.effects.iter().any(|e| crate::is_pathfinder(&e.id));
        assert_eq!(combines, faces, "a blend of more objects than the budget has left is built whole");
    }
}

/// Learning whether a 3D effect builds faces does not fail an edit that requires complete stroke
/// outlines: one too complex, which Outline Stroke before the 3D effect makes, is only measured.
#[test]
fn settling_a_group_does_not_report_a_stroke_outline_it_only_measures() {
    let doc = Document::new(400.0, 400.0);
    let mut path = craft_geom::BezPath::new();
    for _ in 0..2048 {
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 0.0));
        path.line_to((1.0, 1.0));
    }
    let mut look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 20.0);
    for item in &mut look.items {
        match item {
            AppearanceItem::Stroke(stroke) => {
                stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
            }
            AppearanceItem::Fill(_) => item.effects_mut().extend([fx("path.outlineStroke", json!({})), extrude()]),
        }
    }
    look.effects.push(fx("pathfinder.add", json!({})));
    let from = Node::path(NodeId(102), craft_geom::PathData::from_bezpath(&path), look);
    let measured = crate::try_live_outlines(|| crate::three_d_bounds_art_in(Some(&doc), &from));
    assert!(measured.is_err(), "the outline is too complex");

    let mut group = Node::group(NodeId(103), vec![Arc::new(stroked())]);
    let settled = crate::try_live_outlines(|| crate::take_group_effects(&doc, &mut group, &from, || false));
    assert!(settled.is_ok());
}

/// Bent type that clips a group clips by its flat characters, which have no 3D faces: expanded into a
/// document, it has no Pathfinder effect, which would intersect them.
#[test]
fn a_pathfinder_effect_leaves_the_region_of_bent_clipping_type() {
    let doc = Document::new(400.0, 400.0);
    let rotate = fx("threeD.rotate", json!({}));
    let clip = with_effects(&two_run_type(102), &[rotate.clone(), fx("pathfinder.intersect", json!({}))]);
    let shown = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0));
    let shown = Node::path(NodeId(103), shown, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let group = Node::new(NodeId(104), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
    let clips = |art: &Node| {
        let mut found = vec![];
        art.walk(&mut |n| found.extend(n.children().filter(|_| n.clips()).and_then(|c| c.first()).cloned()));
        found
    };
    let art = expand_live_deep(Some(&doc), &squeezed(group, EnvelopeOptions::default()));
    let settled = |art: &Node| {
        let mut art = art.clone();
        crate::settle_object_pieces(&doc, &mut art, false);
        art
    };
    let (bent, stored) = (clips(&art), clips(&settled(&art)));
    assert_eq!((bent.len(), stored.len()), (1, 1));
    assert!(bent[0].awaits_faces());
    assert_eq!(stored[0].appearance.effects, [rotate]);
    assert_eq!(crate::clip_outline(&stored[0]), crate::clip_outline(&bent[0]));

    // The art that a clip group clips keeps its effects, also when that clip group is a clipping path.
    let bent_type = with_effects(&two_run_type(105), &[extrude(), fx("pathfinder.intersect", json!({}))]);
    let bent_type = expand_live_deep(Some(&doc), &squeezed(bent_type, EnvelopeOptions::default()));
    let square = Node::path(NodeId(106), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::default());
    let clip_group =
        |id: u64, children: Vec<Node>| Node::new(NodeId(id), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip: true });
    let nested = settled(&clip_group(107, vec![clip_group(108, vec![square.clone(), bent_type]), square]));
    let mut kept = 0;
    nested.walk(&mut |n| kept += usize::from(n.appearance.effects.iter().any(|e| crate::is_pathfinder(&e.id))));
    assert_eq!(kept, 1);
}

/// Area type with a painted frame that has an effect of its own is exported with the faces the
/// canvas draws, built from the frame and the characters together and combined by the type's
/// Pathfinder effect. Without a 3D effect that builds faces, its frame and characters are separate.
#[test]
fn a_pathfinder_effect_combines_the_faces_of_exported_area_type() {
    let mut area = two_run_type(102);
    let NodeKind::Text(t) = &mut area.kind else { panic!("type") };
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0)) };
    let mut frame = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0);
    frame.effects.push(fx("path.offsetPath", json!({ "offset": 10 })));
    t.type_path_paint = Some(Box::new(frame));
    let mut doc = Document::new(400.0, 400.0);
    doc.raise_next_id(10_000);
    let layer = doc.layers[0].id;

    assert!(crate::separate_type_path(&doc, &area).is_some());
    let mut hidden = extruded(&area, false);
    hidden.appearance.effects[0].visible = false;
    assert!(crate::separate_type_path(&doc, &hidden).is_some());

    // Revolve builds nothing from as many points as Roughen gives the outlines: the frame and the
    // characters stay flat, and no Pathfinder effect joins them.
    let (roughen, revolve) = (fx("distort.roughen", json!({ "size": 1, "detail": 100 })), fx(crate::REVOLVE, json!({ "segments": 128 })));
    let mut tall = area.clone();
    let NodeKind::Text(t) = &mut tall.kind else { panic!("type") };
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)) };
    let flat = with_effects(&tall, &[roughen.clone(), revolve.clone(), fx("pathfinder.add", json!({}))]);
    let group = crate::separate_type_path(&doc, &flat).expect("no faces are built");
    assert_eq!(group.appearance.effects, [roughen, revolve]);
    assert!(!group.extras().object_pieces);

    for (what, on_fill) in [("on the type", false), ("on its fill", true)] {
        let without = extruded(&area, on_fill);
        let with = with_effects(&without, &[fx("pathfinder.add", json!({}))]);
        assert!(crate::separate_type_path(&doc, &with).is_none(), "{what}");
        let (canvas, apart) = (painted_faces(&doc, &with), painted_faces(&doc, &without));
        assert!(!canvas.is_empty() && canvas.len() < apart.len(), "{what}: {} and {}", canvas.len(), apart.len());

        let mut exported = doc.clone();
        exported.insert(Some(layer), 0, with).unwrap();
        let exported = painted(&bake_document(&exported).unwrap().layers[0]);
        assert_eq!(exported.len(), canvas.len(), "{what}: {exported:?} and {canvas:?}");
        for ((b, stroke), (want, want_stroke)) in exported.iter().zip(&canvas) {
            let edges = [b.x0 - want.x0, b.x1 - want.x1, b.y0 - want.y0, b.y1 - want.y1];
            assert!(edges.iter().all(|e| e.abs() < 1e-6), "{what}: {b:?} and {want:?}");
            assert_eq!(stroke, want_stroke, "{what}");
        }
    }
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

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

/// [`two_run_type`] with a red fill of its own (`fill`), a red stroke, or neither.
fn type_painted(id: u64, fill: bool, stroke: bool) -> Node {
    let mut n = two_run_type(id);
    if fill || stroke {
        let paint = |on: bool| if on { red() } else { Paint::None };
        n.appearance = Appearance::basic(paint(fill), paint(stroke), 2.0).into();
    }
    n
}

/// [`two_run_type`] in a frame with a yellow fill, or with a yellow stroke alone (`stroked`). The type
/// starts at (5, 60), so the frame goes from (5, 20) to (305, 110), on the page of [`on_a_page`].
fn framed_type(id: u64, stroked: bool) -> Node {
    let mut n = two_run_type(id);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, -40.0, 300.0, 50.0)) };
    let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let (fill, stroke) = if stroked { (Paint::None, yellow) } else { (yellow, Paint::None) };
    t.type_path_paint = Some(Box::new(Appearance::basic(fill, stroke, 2.0)));
    n
}

/// [`type_painted`] whose first characters have a bitmap glyph among them.
fn type_with_a_bitmap_glyph(id: u64, fill: bool) -> Node {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    static FONT: std::sync::Once = std::sync::Once::new();
    FONT.call_once(|| {
        vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(true).expect("the test font builds"));
    });
    let mut n = type_painted(id, fill, false);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.runs[0].text = format!("{COLOUR_CHAR}I");
    t.runs[0].style.font_family = colour_bitmap_family(true).into();
    let mut images = 0;
    crate::outline_text(&n).expect("outlines").walk(&mut |c| images += usize::from(matches!(c.kind, NodeKind::Image(_))));
    assert_eq!(images, 1, "the bitmap of the glyph");
    n
}

/// The one shape and the paint that a 3D effect takes from type `n` outside an envelope: a path when
/// the type has fills or strokes of its own, otherwise that path in a group. The path lies on the page
/// of [`on_a_page`]. An envelope measures type by its characters, without its frame, so a frame past
/// the page would give the path a larger box to bend than the type.
fn as_one_object(n: &Node) -> Node {
    let (path, rule) = crate::solids::profile(n).expect("outlines");
    let bounds = path.bounds().expect("outlines");
    assert!(PAGE.contains_rect(bounds), "{bounds:?} is past the page");
    let look = Appearance { items: crate::solids::solid_paints(n), ..Default::default() };
    let shape = crate::group::shape_node(n.id, path, rule, look);
    if n.appearance.items.is_empty() { Node::group(n.id, vec![Arc::new(shape)]) } else { shape }
}

/// The rectangle of [`on_a_page`].
const PAGE: Rect = Rect::new(-20.0, -20.0, 320.0, 120.0);

/// `art` over a black rectangle that is larger than it ([`PAGE`]), as one group: an envelope takes the
/// box it bends from the rectangle.
fn on_a_page(art: Node) -> Node {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let page = Node::path(NodeId(140), shapes::rectangle(PAGE), look);
    Node::group(NodeId(141), vec![Arc::new(page), Arc::new(art)])
}

/// The painted fills and strokes in `art`, each with the bounds of its shape and its paint.
fn colors(art: &Node) -> Vec<(Rect, Paint)> {
    let mut rows = vec![];
    art.walk(&mut |n| {
        let items = n.appearance.items.iter().filter(|item| crate::paints(item));
        rows.extend(items.map(|item| (n.geometric_bounds().expect("a shape"), item.paint().clone())));
    });
    rows
}

/// The faces that the 3D effects in `art` draw, as the canvas draws them.
fn face_colors(doc: &Document, art: &Node) -> Vec<(Rect, Paint)> {
    let mut rows = vec![];
    art.walk(&mut |n| {
        let faces = if crate::has_revolve(n) {
            crate::revolve_art_drawn_in(Some(doc), n)
        } else if crate::has_solid(n) {
            crate::solid_art_drawn_in(Some(doc), n)
        } else {
            return;
        };
        let faces = faces.expect("the faces build");
        rows.extend(colors(&evaluate_container(Some(doc), &faces).unwrap_or(faces)));
    });
    rows
}

/// `rows` are those of `expected`, and there are some.
fn assert_same_faces(rows: &[(Rect, Paint)], expected: &[(Rect, Paint)], what: &str) {
    assert!(!expected.is_empty(), "{what}");
    assert_eq!(rows.len(), expected.len(), "{what}");
    for ((b, paint), (want, want_paint)) in rows.iter().zip(expected) {
        let edges = [b.x0 - want.x0, b.x1 - want.x1, b.y0 - want.y0, b.y1 - want.y1];
        assert!(edges.iter().all(|e| e.abs() < 1e-6), "{what}: {b:?} and {want:?}");
        assert_eq!(paint, want_paint, "{what}");
    }
}

/// `art` with its bent type settled for `doc`, without a mark of it left.
fn settled(doc: &Document, art: &Node) -> Node {
    let mut art = art.clone();
    crate::settle_object_pieces(doc, &mut art, false);
    art.walk(&mut |n| assert_eq!(n.extras().bent_type, None));
    art
}

/// The rows that `bake_document` gives of `n` in `doc`.
fn exported_colors(doc: &Document, n: Node) -> Vec<(Rect, Paint)> {
    let mut doc = doc.clone();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, n).unwrap();
    colors(&bake_document(&doc).unwrap().layers[0])
}

/// A 3D effect on bent type builds the faces of one bent object from it, in the paint that it gives
/// type outside an envelope: its own fill or stroke, or that of its first characters or its frame.
/// The bitmap of a glyph is left out, as it is there. Expanded into a document, the type draws the same
/// faces.
#[test]
fn a_3d_effect_builds_the_faces_of_bent_type_once() {
    let doc = Document::new(400.0, 400.0);
    let revolve = || fx(crate::REVOLVE, json!({ "segments": 8 }));
    for (what, object) in [
        ("its own fill", type_painted(102, true, false)),
        ("its own stroke", type_painted(102, false, true)),
        ("its own fill and stroke", type_painted(102, true, true)),
        ("the fills of its characters", two_run_type(102)),
        ("a painted frame", framed_type(102, false)),
        ("a frame with a stroke alone", framed_type(102, true)),
        ("the fills of its characters, with a bitmap glyph", type_with_a_bitmap_glyph(102, false)),
        ("its own fill, with a bitmap glyph", type_with_a_bitmap_glyph(102, true)),
    ] {
        for effect in [extrude(), revolve()] {
            let what = format!("{what}, {}", effect.id);
            let bent = |n: &Node| squeezed(on_a_page(with_effects(n, std::slice::from_ref(&effect))), EnvelopeOptions::default());
            let (envelope, one) = (bent(&object), bent(&as_one_object(&object)));
            let art = expand_live_deep(Some(&doc), &envelope);
            let expected = face_colors(&doc, &expand_live_deep(Some(&doc), &one));
            assert_same_faces(&face_colors(&doc, &art), &expected, &what);
            assert_same_faces(&face_colors(&doc, &settled(&doc, &art)), &expected, &format!("{what}, expanded"));
        }
    }
}

/// The faces that a 3D effect builds of bent type show its inline graphic in the graphic's own color, also
/// when the type is expanded into a document.
#[test]
fn a_3d_effect_builds_the_inline_graphic_of_bent_type() {
    let reddish = |color: Color| {
        let [r, g, b] = color.to_rgb();
        r > g + 0.1 && r > b + 0.1
    };
    let shows_red = |rows: &[(Rect, Paint)]| {
        rows.iter().any(|(_, paint)| match paint {
            Paint::Gradient(g) => g.gradient.stops.iter().any(|stop| reddish(stop.color)),
            paint => paint.color().is_some_and(reddish),
        })
    };
    let mark = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(red(), Paint::None, 0.0));
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    for effect in [extrude(), fx(crate::REVOLVE, json!({ "segments": 8 }))] {
        for graphic in [false, true] {
            let what = format!("{}, with a graphic: {graphic}", effect.id);
            let mut object = two_run_type(102);
            if graphic {
                let NodeKind::Text(t) = &mut object.kind else { panic!("type") };
                let style = t.runs[0].style.clone();
                let mut art = vectorcraft_doc::InlineArt::new("Mark");
                art.bounds = doc.inline_art_bounds("Mark");
                t.runs.push(vectorcraft_doc::TextRun::inline(art, style));
            }
            let bent = squeezed(on_a_page(with_effects(&object, std::slice::from_ref(&effect))), EnvelopeOptions::default());
            let art = expand_live_deep(Some(&doc), &bent);
            assert_eq!(shows_red(&face_colors(&doc, &art)), graphic, "{what}");
            assert_eq!(shows_red(&face_colors(&doc, &settled(&doc, &art))), graphic, "{what}, expanded");
        }
    }
}

/// Type with a 3D effect on one of its own fills bends as the one object it is outside an envelope: its
/// other fill stays flat beside the faces, wherever its characters are listed, the paint of its
/// characters is left out, and a Pathfinder effect of the type combines the flat fill with the faces. A
/// flat envelope and Expand draw what the type draws on the page.
#[test]
fn a_3d_effect_on_a_fill_of_bent_type_keeps_its_other_fill() {
    let doc = Document::new(400.0, 400.0);
    let yellow = || Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let shows_yellow = |rows: &[(Rect, Paint)]| rows.iter().any(|(_, paint)| *paint == yellow());
    let mut extruded = FillLayer::new(red());
    extruded.effects.push(extrude());
    let items = vec![AppearanceItem::Fill(extruded), AppearanceItem::Fill(FillLayer::new(yellow()))];
    for below in [0, 1, 2] {
        let mut object = two_run_type(102);
        object.appearance = Appearance { items: items.clone(), ..Default::default() }.into();
        object.appearance.set_contents_at(below);
        for effects in [vec![], vec![fx("pathfinder.add", json!({}))]] {
            let what = format!("{below} fills below the characters, {} effects", effects.len());
            let one = with_effects(&as_one_object(&object), &effects);
            let object = with_effects(&object, &effects);
            let bent = |n: &Node| expand_live_deep(Some(&doc), &squeezed(on_a_page(n.clone()), EnvelopeOptions::default()));
            let (art, whole) = (bent(&object), bent(&one));
            let expected = face_colors(&doc, &whole);
            assert_same_faces(&face_colors(&doc, &art), &expected, &what);
            assert_same_faces(&face_colors(&doc, &settled(&doc, &art)), &expected, &format!("{what}, expanded"));
            assert_same_faces(&colors(&art), &colors(&whole), &format!("{what}, all paint"));

            let mut envelope = squeezed(on_a_page(object.clone()), EnvelopeOptions::default());
            let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
            **kind = EnvelopeKind::Warp { style: "squeeze".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
            let (flat, page) = (face_colors(&doc, &expand_live_deep(Some(&doc), &envelope)), face_colors(&doc, &object));
            assert_eq!(shows_yellow(&flat), shows_yellow(&page), "{what}: {flat:?} and {page:?}");
            assert!(shows_yellow(&page) || !effects.is_empty(), "{what}: {page:?}");
        }
    }
}

/// Type with characters of its own colors, a 3D effect on its lower fill or stroke and a flat yellow fill
/// above it, for each kind of fill and stroke that builds faces: an extruded and a revolved fill, an
/// extruded stroke, and an extruded fill of type in perspective.
fn types_with_an_item_solid() -> Vec<(&'static str, Node)> {
    let filled = |effect: Effect| {
        let mut fill = FillLayer::new(red());
        fill.effects.push(effect);
        AppearanceItem::Fill(fill)
    };
    let mut stroke = StrokeLayer::new(red(), 2.0);
    stroke.effects.push(extrude());
    let object = |item: AppearanceItem| {
        let mut n = two_run_type(102);
        let yellow = FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
        n.appearance = Appearance { items: vec![item, AppearanceItem::Fill(yellow)], ..Default::default() }.into();
        n
    };
    let mut receding = object(filled(extrude()));
    let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    receding.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..Default::default() }));
    vec![
        ("an extruded fill", object(filled(extrude()))),
        ("a revolved fill", object(filled(fx(crate::REVOLVE, json!({ "segments": 8 }))))),
        ("an extruded stroke", object(AppearanceItem::Stroke(stroke))),
        ("an extruded fill in perspective", receding),
    ]
}

/// The one bent object that type with a 3D effect on a fill or stroke of its own is stays that object where
/// a geometry effect or an opacity mask evaluates the envelope: an effect on the envelope, on the canvas
/// and exported, on a group that holds it, also when that group is in another envelope, and in a mask, on
/// the canvas and in print artwork. The colors of its characters are left out in each.
#[test]
fn an_effect_around_bent_type_with_a_3d_fill_keeps_it_one_object() {
    let doc = Document::new(400.0, 400.0);
    let in_a_group = |n: Node| Node::group(NodeId(150), vec![Arc::new(n)]);
    for (what, object) in types_with_an_item_solid() {
        let one = as_one_object(&object);
        let plain = |n: &Node| colors(&expand_live_deep(Some(&doc), &bent_page(n.clone())));
        assert_same_faces(&plain(&object), &plain(&one), what);

        let effected = |n: &Node| with_effects(&bent_page(n.clone()), &[moved(40.0)]);
        let canvas = |n: &Node| colors(&reshape(Some(&doc), &effected(n), None).expect("the effect reshapes the envelope"));
        assert_same_faces(&canvas(&object), &canvas(&one), &format!("{what}, effect on the envelope"));
        let exported = |n: &Node| exported_colors(&doc, effected(n));
        assert_same_faces(&exported(&object), &exported(&one), &format!("{what}, effect on the envelope, exported"));

        let grouped = |n: &Node| colors(&in_moved_group(&doc, bent_page(n.clone())));
        assert_same_faces(&grouped(&object), &grouped(&one), &format!("{what}, effect on the group"));
        let nested = |n: &Node| {
            let group = with_effects(&in_a_group(bent_page(n.clone())), &[moved(1.0)]);
            colors(&expand_live_deep(Some(&doc), &squeezed(group, bending())))
        };
        assert_same_faces(&nested(&object), &nested(&one), &format!("{what}, effect on a group in an envelope"));

        let all = |_: usize| true;
        for reserve in [None, Some(&all as &dyn Fn(usize) -> bool)] {
            let masked = |n: &Node| colors(&crate::reshape::outlined_mask_art(Some(&doc), &in_a_group(bent_page(n.clone())), reserve));
            assert_same_faces(&masked(&object), &masked(&one), &format!("{what}, in a mask, reserving: {}", reserve.is_some()));
        }
    }
}

/// So it does in a symbol whose instance has an effect on its fill, on the canvas and in print artwork.
#[test]
fn a_fill_effect_of_an_instance_keeps_bent_type_with_a_3d_fill_one_object() {
    let row_art = |n: &Node, print: bool| {
        let mut doc = Document::new(400.0, 400.0);
        let mut art = bent_page(n.clone());
        doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
        let mut instance = Node::new(NodeId(108), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let mut fill = FillLayer::new(Paint::None);
        fill.effects.push(moved(3.0));
        instance.appearance.items.push(AppearanceItem::Fill(fill));
        if print {
            let symbols = doc.symbol_boxes().quick();
            let transfer = InstanceEffectTransfer::new(&symbols);
            transfer.transfer_instance(&instance, &mut art, &|_| true, &|_, _, _, _| None, &HashSet::new()).expect("print takes the art");
        } else {
            add_instance_row_effects(Some(&doc), &instance, &mut art);
        }
        colors(&art)
    };
    for (what, object) in types_with_an_item_solid() {
        let one = as_one_object(&object);
        for print in [false, true] {
            assert_same_faces(&row_art(&object, print), &row_art(&one, print), &format!("{what}, in print: {print}"));
        }
    }
}

/// A gradient on a flat fill beside the faces is placed on the path that bends where it is on the page.
#[test]
fn a_gradient_beside_the_faces_of_bent_type_keeps_its_place() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut extruded = FillLayer::new(red());
    extruded.effects.push(extrude());
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut object = two_run_type(102);
    let items = vec![AppearanceItem::Fill(extruded), AppearanceItem::Fill(FillLayer::new(gradient.clone()))];
    object.appearance = Appearance { items, ..Default::default() }.into();
    let gradients = |rows: Vec<(Rect, Paint)>| -> Vec<Paint> {
        rows.into_iter().map(|(_, paint)| paint).filter(|paint| matches!(paint, Paint::Gradient(_))).collect()
    };
    let page = gradients(face_colors(&Document::new(400.0, 400.0), &object));
    assert_eq!(page.len(), 1, "{page:?}");
    assert_ne!(page[0], gradient, "the page gives the gradient a place");
    assert_eq!(gradients(colors(&crate::solids::type_as_path(&object).expect("outlines"))), page);
}

/// The mesh of an extruded freeform gradient on bent type shows it as that of the type does outside an
/// envelope: as a picture, and in one color for type in perspective.
#[test]
fn a_freeform_gradient_on_the_mesh_of_bent_type_shows_as_on_the_page() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    let doc = Document::new(400.0, 400.0);
    let in_one_color = |n: &Node| -> Vec<bool> { crate::three_d_meshes(n).expect("meshes").iter().map(|mesh| mesh.averaged).collect() };
    for in_perspective in [false, true] {
        let mut gradient = GradientPaint::new(Gradient::default());
        gradient.gradient.kind = GradientKind::Freeform;
        let mut fill = FillLayer::new(Paint::Gradient(Box::new(gradient)));
        fill.effects.push(extrude());
        let mut object = two_run_type(102);
        object.appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }.into();
        if in_perspective {
            let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
            object.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..Default::default() }));
        }
        let mut bent = vec![];
        expand_live_deep(Some(&doc), &squeezed(on_a_page(object.clone()), EnvelopeOptions::default())).walk(&mut |n| {
            if crate::has_solid(n) {
                bent.extend(in_one_color(n));
            }
        });
        assert_eq!((in_one_color(&object), bent), (vec![in_perspective], vec![in_perspective]));
    }
}

/// Where something takes the shapes of type with a 3D effect on a fill or stroke of its own, as a group with
/// a Pathfinder effect does, the type gives its outlines and not the one object that builds the faces.
#[test]
fn type_with_a_3d_fill_gives_its_outlines_where_its_shapes_are_taken() {
    let doc = Document::new(400.0, 400.0);
    for (what, object) in types_with_an_item_solid() {
        let whole = || crate::live::type_with_item_solid(Some(&doc), &object).map(|n| matches!(n.kind, NodeKind::Path { .. }));
        let alone = whole();
        let shapes = crate::reshape::PathShapes::enter();
        let taken = whole();
        drop(shapes);
        assert_eq!((alone, taken, whole()), (Some(true), None, Some(true)), "{what}");
    }
}

/// A 3D effect on a group or a symbol instance that holds the type in the envelope builds them once too.
#[test]
fn a_3d_effect_around_type_in_an_envelope_builds_its_faces_once() {
    let object = type_painted(102, true, false);
    let doc = Document::new(400.0, 400.0);
    let drawn = |n: Node| {
        let group = extruded(&Node::group(NodeId(150), vec![Arc::new(n)]), false);
        expand_live_deep(Some(&doc), &squeezed(on_a_page(group), EnvelopeOptions::default()))
    };
    let (art, expected) = (drawn(object.clone()), face_colors(&doc, &drawn(as_one_object(&object))));
    assert_same_faces(&face_colors(&doc, &art), &expected, "a group");
    assert_same_faces(&face_colors(&doc, &settled(&doc, &art)), &expected, "a group, expanded");

    let in_symbol = |art: Node| {
        let (mut doc, instance) = with_instance();
        doc.symbols[0].art = Arc::new(Node::group(NodeId(120), vec![Arc::new(art)]));
        let envelope = squeezed(on_a_page(extruded(&instance, false)), EnvelopeOptions::default());
        let art = expand_live_deep(Some(&doc), &envelope);
        face_colors(&doc, &art)
    };
    assert_same_faces(&in_symbol(object.clone()), &in_symbol(as_one_object(&object)), "a symbol instance");
}

/// `n` over a page ([`on_a_page`]) in an envelope.
fn bent_page(n: Node) -> Node {
    squeezed(on_a_page(n), EnvelopeOptions::default())
}

/// The faces of the 3D effect on a live envelope, and on an object that holds one, are those of the
/// type as one bent object, on the canvas and exported: the envelope, with Distort Appearance too, a
/// group, a repeat, a blend and a symbol instance.
#[test]
fn a_3d_effect_on_or_around_a_live_envelope_builds_the_faces_of_its_type_once() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    type Holder = fn(Node) -> Node;
    let holders: [(&str, Holder); 5] = [
        ("the envelope", bent_page),
        ("with Distort Appearance", |n| squeezed(on_a_page(n), bending())),
        ("a group", |n| Node::group(NodeId(150), vec![Arc::new(bent_page(n))])),
        ("a repeat", |n| Node::new(NodeId(150), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(bent_page(n))], 10.0, 10.0)))),
        ("a blend", |n| {
            let key = Arc::new(bent_page(n));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            Node::new(NodeId(150), NodeKind::Blend { children: vec![key.clone(), key], spec: Box::new(spec) })
        }),
    ];
    let object = type_painted(102, true, false);
    let one = as_one_object(&object);
    let doc = Document::new(400.0, 400.0);
    for (what, holder) in holders {
        let (live, expected) = (extruded(&holder(object.clone()), false), extruded(&holder(one.clone()), false));
        assert_same_faces(&face_colors(&doc, &live), &face_colors(&doc, &expected), what);
        assert_same_faces(&exported_colors(&doc, live), &exported_colors(&doc, expected), &format!("{what}, exported"));
    }

    let (mut doc, instance) = with_instance();
    let instance = extruded(&instance, false);
    let mut drawn = |n: &Node| {
        doc.symbols[0].art = Arc::new(Node::group(NodeId(120), vec![Arc::new(bent_page(n.clone()))]));
        (face_colors(&doc, &instance), exported_colors(&doc, instance.clone()))
    };
    let ((canvas, exported), (one_canvas, one_exported)) = (drawn(&object), drawn(&one));
    assert_same_faces(&canvas, &one_canvas, "a symbol instance");
    assert_same_faces(&exported, &one_exported, "a symbol instance, exported");
}

/// An envelope expanded with its own 3D effect draws the faces that it draws live.
#[test]
fn an_expanded_envelope_keeps_the_faces_of_its_3d_effect() {
    let doc = Document::new(400.0, 400.0);
    let envelope = extruded(&bent_page(type_painted(102, true, false)), false);
    let mut art = expand_live_deep(Some(&doc), &envelope);
    art.appearance.effects.extend(envelope.effects_as_group());
    assert_same_faces(&face_colors(&doc, &settled(&doc, &art)), &face_colors(&doc, &envelope), "expanded");
}

/// A 3D effect on an envelope paints the faces of type in the type's own stroke alone, also in a
/// blend, in a repeat and on a path in the envelope: none has the blue or the green of its
/// characters.
#[test]
fn a_3d_effect_on_an_envelope_takes_the_own_stroke_of_type_at_any_depth() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    let object = |id| type_painted(id, false, true);
    let mut on_path = object(102);
    let NodeKind::Text(t) = &mut on_path.kind else { panic!("type") };
    let line = PathData::single(SubPath::polyline(&[Point::new(5.0, 60.0), Point::new(305.0, 60.0)], false));
    t.kind = vectorcraft_doc::TextKind::OnPath { path: line, start: 0.0, end: None };
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    let blend = NodeKind::Blend { children: vec![Arc::new(object(102)), Arc::new(object(103))], spec: Box::new(spec) };
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(object(102))], 10.0, 10.0));
    let doc = Document::new(400.0, 400.0);
    for (what, content) in
        [("type", object(102)), ("type on a path", on_path), ("a blend", Node::new(NodeId(150), blend)), ("a repeat", Node::new(NodeId(150), repeat))]
    {
        let faces = face_colors(&doc, &extruded(&squeezed(content, EnvelopeOptions::default()), false));
        assert!(!faces.is_empty(), "{what}");
        for (_, paint) in &faces {
            let Paint::Solid { color, .. } = paint else { panic!("{what}: {paint:?}") };
            let [r, g, b] = color.to_rgb();
            assert!(r >= g && r >= b, "{what}: {r} {g} {b}");
        }
    }
}

/// An envelope expanded in a group with a 3D effect leaves the faces of the group as they are.
#[test]
fn expanding_an_envelope_in_a_3d_group_keeps_the_faces_of_its_type() {
    let mut doc = Document::new(400.0, 400.0);
    let layer = doc.layers[0].id;
    let envelope = squeezed(on_a_page(type_painted(102, true, false)), EnvelopeOptions::default());
    let group = extruded(&Node::group(NodeId(150), vec![Arc::new(envelope.clone())]), false);
    doc.insert(Some(layer), 0, group.clone()).unwrap();
    let canvas = face_colors(&doc, &group);

    let art = settled(&doc, &expand_live_deep(Some(&doc), &envelope));
    assert_eq!(art.id, envelope.id);
    let mut expanded = group;
    *expanded.children_mut().unwrap() = vec![Arc::new(art)];
    assert_same_faces(&face_colors(&doc, &expanded), &canvas, "expanded in the group");
}

/// A flat envelope draws the faces that its type has without one: they cover the same area in shades
/// of the same color, the red of its own fill or the blue of its first characters.
#[test]
fn a_flat_envelope_keeps_the_faces_of_its_type() {
    let doc = Document::new(400.0, 400.0);
    for (what, object, hue) in [("its own fill", type_painted(102, true, false), 0), ("the fills of its characters", two_run_type(102), 2)] {
        let object = extruded(&object, false);
        let mut envelope = squeezed(on_a_page(object.clone()), EnvelopeOptions::default());
        let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
        **kind = EnvelopeKind::Warp { style: "squeeze".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
        let (flat, plain) = (face_colors(&doc, &expand_live_deep(Some(&doc), &envelope)), face_colors(&doc, &object));
        let area = |rows: &[(Rect, Paint)]| rows.iter().map(|(b, _)| *b).reduce(|a, b| a.union(b)).expect("faces");
        let (a, b) = (area(&flat), area(&plain));
        let edges = [a.x0 - b.x0, a.x1 - b.x1, a.y0 - b.y0, a.y1 - b.y1];
        assert!(edges.iter().all(|e| e.abs() < 1e-3), "{what}: {a:?} and {b:?}");
        // The envelope adds anchors to straight edges, which adds faces but no other hue.
        for (_, paint) in flat.iter().chain(&plain) {
            let Paint::Solid { color, .. } = paint else { panic!("{what}: {paint:?}") };
            let [r, g, b] = color.to_rgb();
            let most = [r, g, b][hue];
            assert!(r <= most && g <= most && b <= most, "{what}: {r} {g} {b}");
        }
    }
}

/// The type's own fill is told from its frame when both have the same paint, and from characters
/// that have it too.
#[test]
fn bent_type_marks_its_frame_and_its_own_fill() {
    use vectorcraft_doc::BentType;
    let doc = Document::new(400.0, 400.0);
    let mut n = framed_type(102, false);
    n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0).into();
    for (below, own) in [(2, 1), (0, 3)] {
        n.appearance.set_contents_at(below);
        let art = expand_live_deep(Some(&doc), &squeezed(n.clone(), EnvelopeOptions::default()));
        let mut marks = vec![];
        art.walk(&mut |g| {
            if matches!(g.extras().bent_type, Some(BentType::Outlines { own_paint: 1 })) {
                marks.extend(g.children().into_iter().flatten().map(|c| c.extras().bent_type));
            }
        });
        let mut expected = vec![Some(BentType::Frame), None, None, None];
        expected[own] = Some(BentType::OwnPaint);
        assert_eq!(marks, expected, "{below} below the characters");
    }
}

/// The type's own fill and stroke stay on the one marked path where the letters of two fonts run
/// against each other, so a 3D effect takes the type as one object.
#[test]
fn bent_type_marks_its_own_fill_and_stroke_together() {
    use vectorcraft_doc::BentType;
    let doc = Document::new(400.0, 400.0);
    let style = vectorcraft_doc::CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(Point::new(5.0, 100.0), true, style).unwrap();
    let mut n = Node::new(NodeId(102), NodeKind::Text(Box::new(t)));
    n.appearance = Appearance::basic(red(), red(), 4.0).into();
    let art = expand_live_deep(Some(&doc), &squeezed(n, EnvelopeOptions::default()));
    let mut marks = vec![];
    art.walk(&mut |g| {
        if matches!(g.extras().bent_type, Some(BentType::Outlines { own_paint: 1 })) {
            marks.extend(g.children().into_iter().flatten().map(|c| (c.extras().bent_type, c.appearance.items.len())));
        }
    });
    assert_eq!(marks, [(None, 1), (None, 1), (Some(BentType::OwnPaint), 2)]);
}

/// Without a 3D effect, the outlines of expanded type stay apart: the blue and green ones of its
/// characters, then the red one of the type's own fill over them.
#[test]
fn bent_type_without_a_3d_effect_keeps_its_outlines_apart() {
    let doc = Document::new(400.0, 400.0);
    let art = expand_live_deep(Some(&doc), &squeezed(type_painted(102, true, false), EnvelopeOptions::default()));
    let mut marks = 0;
    art.walk(&mut |n| marks += usize::from(n.extras().bent_type.is_some()));
    assert_eq!(marks, 2, "the group of the outlines and the one of its own fill");
    let paints: Vec<Paint> = colors(&settled(&doc, &art)).into_iter().map(|(_, paint)| paint).collect();
    assert_eq!(paints, [Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::solid(Color::rgb(0.0, 1.0, 0.0)), red()]);
}
