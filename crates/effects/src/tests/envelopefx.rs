//! Envelopes with a geometry effect of their own, or in a group or linked opacity mask that is
//! evaluated for one: Distort Appearance and Distort Pattern Fills bend what they bend without it.

use std::sync::Arc;

use craft_geom::{Affine, Homography, Rect, Shape, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeId, NodeKind, OpacityMask};

use crate::{
    bake_document, evaluate_container, expand_live_deep, member_leaves, member_shapes, project_leaves, project_leaves_reserving, reshape, shape_art,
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

/// Flatten Transparency requires complete outlines. A stroke too complex to outline in an envelope
/// in a group with an effect stops it, and one at 0% opacity, which does not draw, does not.
#[test]
fn a_clear_stroke_too_complex_to_outline_does_not_stop_flattening() {
    let mut path = craft_geom::BezPath::new();
    for _ in 0..2048 {
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 0.0));
        path.line_to((1.0, 1.0));
    }
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
    for (opacity, completes) in [(1.0, false), (0.0, true)] {
        let mut complex = Node::path(NodeId(102), craft_geom::PathData::from_bezpath(&path), look.clone());
        let stroke = complex.appearance.stroke_mut().unwrap();
        stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        stroke.opacity = opacity;
        let group = effected_group(103, vec![squeezed(complex, bending())]);
        let art = crate::try_live_outlines(|| crate::bake_container_appearance(None, &group, true));
        assert_eq!(art.is_ok(), completes, "{opacity}");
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

/// A live object in an envelope draws with the effects it draws with outside one: no 3D effect but
/// a blend's, no Pathfinder effect, and no geometry effect on an Intertwine.
#[test]
fn a_live_object_in_an_envelope_draws_the_effects_it_draws_outside_one() {
    let children = || vec![Arc::new(stroked()), Arc::new(stroked())];
    let kinds: [(&str, NodeKind, &[&str]); 3] = [
        ("blend", NodeKind::Blend { children: children(), spec: Default::default() }, &[crate::EXTRUDE, "distort.transform", "stylize.dropShadow"]),
        ("repeat", NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(children(), 2.0, 2.0)), &["distort.transform", "stylize.dropShadow"]),
        ("intertwine", NodeKind::Intertwine { children: children() }, &["stylize.dropShadow"]),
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

        // The outer envelope makes the stroke gradient meshes, which lie where the stroke is.
        let meshes = |by: f64| {
            let mut bounds = vec![];
            bent_in(&doc, &group(by)).walk(&mut |n| {
                if matches!(n.kind, NodeKind::Mesh(_)) {
                    bounds.push(n.geometric_bounds().expect("a mesh"));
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
