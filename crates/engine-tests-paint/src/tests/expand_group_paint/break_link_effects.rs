//! The art that Break Link and Delete Symbol put in the place of a symbol instance draws as the instance did:
//! with the effects on the instance's own fill and stroke, in perspective, and with Random on.

use vectorcraft_doc::{ImageBlob, LinkInfo, OpacityMask, PerspectiveAttachment, PlacedDocument, placed_document};
use vectorcraft_flatten::symbols::expand_drawn_instance;

use super::*;

const ROW_EFFECTS_LEFT_OUT: &str = "an object that shows a placed document or makes too many objects stays without the effects on the fill and \
     stroke of its symbol instance";

/// Instance 100 of `Dot`, half as large again as the symbol, with the effects `fill` on its fill and `stroke` on
/// its stroke. Neither has a paint.
fn instance(fill: Vec<Effect>, stroke: Vec<Effect>) -> Node {
    let xf = Affine::translate((60.0, 50.0)) * Affine::scale(1.5);
    let mut n = Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
    let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
    for (item, effects) in look.items.iter_mut().zip([fill, stroke]) {
        *item.effects_mut() = effects;
    }
    n.appearance = look.into();
    n
}

fn offset(by: f64) -> Effect {
    effect("path.offsetPath", json!({"offset": by}))
}

/// `n` in perspective on the plane `right`, 12 pt deep.
fn in_perspective(mut n: Node) -> Node {
    let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
    n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..PerspectiveAttachment::new("right", 12.0) }));
    n
}

/// A document that shows `object`, which is or holds instance 100, with `art` in the symbol `Dot`. The symbol
/// `Inner` is a blue square.
fn placing(art: &Node, object: &Node) -> Session {
    let mut s = holding(vec![object.clone()], &[object.id.0]);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.symbols[0].art = Arc::new(art.clone());
    doc.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: square(950, 0.0, 0.0) });
    doc.fix_next_id();
    s
}

/// How many pixels the effects on the fill and stroke of instance 100 change.
fn changed_by_effects(art: &Node, object: &Node) -> usize {
    let mut bare = placing(art, object);
    let n = Arc::make_mut(&mut bare.doc_mut().unwrap().doc).node_mut(NodeId(100)).unwrap();
    n.appearance.items.iter_mut().for_each(|item| item.effects_mut().clear());
    differing(&render(&bare), &render(&placing(art, object)), 32)
}

/// The commands that put art in the place of instance 100.
fn commands() -> [(&'static str, Value); 2] {
    [("symbol.breakLink", json!({"ids": [100]})), ("symbol.delete", json!({"name": "Dot"}))]
}

/// The art that each of [`commands`] makes of `instance`, which leaves the drawing as it was.
fn art_made(art: &Node, instance: &Node, what: &str) -> Vec<Node> {
    let make = |(command, params): (&str, Value)| {
        let mut s = placing(art, instance);
        command_keeps_look(&mut s, command, params, what);
        Node::clone(&s.doc().unwrap().doc.layers[0].children().unwrap()[0])
    };
    commands().into_iter().map(make).collect()
}

/// The effects on the fills and strokes of the objects in `n`.
fn row_effects(n: &Node) -> Vec<&Effect> {
    let mut found = vec![];
    n.walk(&mut |c| found.extend(c.appearance.items.iter().flat_map(|item| item.effects())));
    found
}

#[test]
fn the_fills_and_strokes_of_the_art_take_the_effects_of_the_instance() {
    let fill = vec![offset(4.0), effect("stylize.dropShadow", json!({"x": 6, "y": 0, "blur": 0}))];
    let stroke = vec![effect("distort.transform", json!({"moveV": 12}))];
    let mut stroked = Node::clone(&square(912, 40.0, 0.0));
    stroked.appearance = red_stroke().into();
    let inner = Node::new(NodeId(913), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::translate((0.0, 40.0)) });
    let art = Node::group(NodeId(910), vec![square(911, 0.0, 0.0), Arc::new(stroked), Arc::new(inner)]);
    let both = instance(fill.clone(), stroke.clone());
    assert!(changed_by_effects(&art, &both) > 200, "the instance draws the effects");

    let none: &[Effect] = &[];
    for made in art_made(&art, &both, "paths and an instance") {
        let members = made.children().unwrap();
        let taken: Vec<Vec<&[Effect]>> = members.iter().map(|m| m.appearance.items.iter().map(|i| i.effects().as_slice()).collect()).collect();
        assert_eq!(taken, [[&fill[..], none], [none, &stroke[..]], [&fill[..], &stroke[..]]]);
        assert!(matches!(members[2].kind, NodeKind::SymbolInstance { .. }), "the instance in the art stays one");
    }
}

/// Type and a blend become the art drawn for them when they take some of the effects, and stay live otherwise.
#[test]
fn type_and_a_blend_become_art_only_when_they_take_an_effect() {
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 40.0, ..CharStyle::default() };
    let text = Node::new(NodeId(911), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 30.0), "HE", style))));
    let steps = blend(912, vec![square(913, 0.0, 40.0), square(914, 50.0, 40.0)]);
    let art = Node::group(NodeId(910), vec![Arc::new(text), Arc::new(steps)]);
    let on_fill = instance(vec![offset(4.0)], vec![]);
    assert!(changed_by_effects(&art, &on_fill) > 200, "the instance draws the effect");

    for (what, n, stay) in [("an effect on the fill", on_fill, 0), ("an effect on the stroke", instance(vec![], vec![offset(4.0)]), 2)] {
        for (command, params) in commands() {
            let mut s = placing(&art, &n);
            command_keeps_shapes(&mut s, command, params, &[], what);
            let mut live = 0;
            s.doc().unwrap().doc.walk(|c| live += usize::from(matches!(c.kind, NodeKind::Text(_) | NodeKind::Blend { .. })));
            assert_eq!(live, stay, "{what}: {command}");
        }
    }
}

#[test]
fn a_blend_that_makes_too_many_objects_stays_one() {
    let art = blend(912, vec![square(913, 0.0, 40.0), square(914, 50.0, 40.0)]);
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 40.0, ..CharStyle::default() };
    let mut text = TextObject::point(Point::new(0.0, 30.0), "HE", style.clone());
    let graphic = vectorcraft_doc::InlineArt { bounds: art.geometric_bounds(), ..vectorcraft_doc::InlineArt::new("Inner") };
    text.runs.push(vectorcraft_doc::TextRun::inline(graphic, style));
    let text = Node::new(NodeId(911), NodeKind::Text(Box::new(text)));
    let shown = instance(vec![offset(4.0)], vec![]);
    for (what, source) in [("blend", &art), ("inline blend", &text)] {
        for (command, params) in commands() {
            let mut s = placing(source, &shown);
            if matches!(source.kind, NodeKind::Text(_)) {
                let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                d.symbols[1].art = Arc::new(art.clone());
            }
            let reply = vectorcraft_doc::live::with_generation_budget(0, || run(&mut s, command, params));
            let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            match (&source.kind, &made.kind) {
                (NodeKind::Blend { .. }, NodeKind::Blend { .. }) => {}
                (NodeKind::Text(_), NodeKind::Text(t)) => assert!(t.runs.iter().any(|run| run.inline.is_some()), "{command}"),
                _ => panic!("{what}: {command} changed the kind of art"),
            }
            assert!(row_effects(made).is_empty(), "{what}: {command}");
            assert_eq!(reply["warning"].as_str(), Some(ROW_EFFECTS_LEFT_OUT), "{what}: {command}");
            assert_eq!(reply["warningDetails"], json!([ROW_EFFECTS_LEFT_OUT]), "{what}: {command}");
        }
    }
}

#[test]
fn an_instance_in_perspective_becomes_art_on_its_plane() {
    let plane = PerspectiveAttachment::new("right", 12.0);
    let art = square(911, 0.0, 0.0);
    for (what, effects) in [("without effects", vec![]), ("with an effect on the fill", vec![offset(4.0)])] {
        let flat = instance(effects, vec![]);
        let projected = in_perspective(flat.clone());
        let changed = differing(&render(&placing(&art, &flat)), &render(&placing(&art, &projected)), 32);
        assert!(changed > 200, "{what}: the projection changed {changed} pixels");
        for made in art_made(&art, &projected, what) {
            assert!(!matches!(made.kind, NodeKind::SymbolInstance { .. }), "{what}");
            assert_eq!(made.extras().perspective.as_deref(), Some(&plane), "{what}");
        }
    }
}

/// The offset of the whole instance runs before the scale on its fill. The other order draws a larger square.
#[test]
fn shape_effects_on_the_instance_run_before_those_of_its_fill() {
    let mut both = instance(vec![effect("distort.transform", json!({"scaleH": 50, "scaleV": 50}))], vec![]);
    both.appearance.effects.push(offset(8.0));
    let art = square(911, 0.0, 0.0);
    assert!(changed_by_effects(&art, &both) > 200, "the instance draws the effect on its fill");
    for made in art_made(&art, &both, "shape effects on the instance and its fill") {
        assert!(!matches!(made.kind, NodeKind::SymbolInstance { .. }));
    }
}

/// Reset Bounding Box made the box of a turned instance upright. The boxes of a path and of a nested instance in its
/// art stand at the angle that they have in the symbol, also when the art is drawn.
#[test]
fn the_art_keeps_the_boxes_of_an_instance_whose_box_was_reset() {
    check_boxes_after_reset(12.0, craft_geom::rotate_deg(30.0));
}

/// The instance turns its art by 30°, which makes the boxes of objects turned by -30° in the symbol upright.
#[test]
fn the_art_keeps_boxes_that_the_turn_of_the_instance_makes_upright() {
    check_boxes_after_reset(-30.0, craft_geom::rotate_deg(30.0));
}

/// A shear turns boxes at different angles by different amounts.
#[test]
fn the_art_keeps_the_boxes_of_a_sheared_instance_whose_box_was_reset() {
    check_boxes_after_reset(12.0, Affine::skew(0.5, 0.0));
}

/// Check the boxes in the art of an instance placed by `placed` whose box was reset. The symbol holds a path
/// and a nested instance, both turned by `by` degrees.
fn check_boxes_after_reset(by: f64, placed: Affine) {
    let inner = NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY };
    let mut members = [Node::clone(&square(911, 0.0, 0.0)), Node::new(NodeId(912), inner)];
    for member in &mut members {
        member.transform(craft_geom::rotate_deg(by), false);
    }
    let angle = members[0].bbox_angle;
    assert!((angle.abs() - by.abs()).abs() < 1e-6, "{angle}");
    assert!((members[1].bbox_angle - angle).abs() < 1e-6, "the nested instance stands as the path does");
    let art = Node::group(NodeId(910), members.into_iter().map(Arc::new).collect());
    let mut bare = instance(vec![], vec![]);
    let NodeKind::SymbolInstance { xf, .. } = &mut bare.kind else { panic!("symbol instance") };
    *xf *= placed;
    let mut shaped = bare.clone();
    shaped.appearance.items[0].effects_mut().push(offset(4.0));
    shaped.appearance.effects.push(offset(8.0));

    for (what, n) in [("the symbol's art", bare), ("drawn art", shaped)] {
        for (command, params) in commands() {
            let mut s = placing(&art, &n);
            run(&mut s, command, params);
            let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            assert_eq!(made.bbox_angle, 0.0, "{what}: {command}");
            let mut angles = vec![];
            made.walk(&mut |c| {
                if matches!(c.kind, NodeKind::Path { .. } | NodeKind::SymbolInstance { .. }) {
                    angles.push(c.bbox_angle);
                }
            });
            assert!(angles.len() >= 2 && angles.iter().all(|a| (a - angle).abs() < 1e-6), "{what}: {command}: {angles:?}, not {angle}");
        }
    }
}

#[test]
fn a_color_adjustment_on_the_fill_changes_the_color_that_stains_the_art() {
    let mut stained = instance(vec![effect("adjust.hueSaturation", json!({"hue": 120}))], vec![]);
    stained.appearance.set_fill(Paint::solid(Color::rgb8(255, 0, 0)));
    let art = square(911, 0.0, 0.0);
    assert!(changed_by_effects(&art, &stained) > 200, "the instance draws the adjusted color");
    for made in art_made(&art, &stained, "an adjusted stain") {
        assert!(row_effects(&made).is_empty(), "the color of the art is the adjusted one");
    }
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];

/// The color adjustment that turns [`RED`] to [`GREEN`].
fn hue() -> Effect {
    effect("adjust.hueSaturation", json!({"hue": 120}))
}

/// Instance 100 with a fill of `color` that has `effects`.
fn filled([r, g, b]: [u8; 3], effects: Vec<Effect>) -> Node {
    let mut n = instance(effects, vec![]);
    n.appearance.set_fill(Paint::solid(Color::rgb8(r, g, b)));
    n
}

/// A document that shows `object`, which is or holds instance 100, with a square in the symbol `Dot`.
fn shown(object: Node) -> Session {
    placing(&square(911, 0.0, 0.0), &object)
}

/// [`shown`] for `object` with the effect `own` on all of it.
fn shown_with(mut object: Node, own: Effect) -> Session {
    object.appearance.effects.push(own);
    shown(object)
}

fn halftone() -> Effect {
    effect("addon.color.halftone", json!({}))
}

/// A document that shows `n`. The symbol `Dot` holds an image that an effect turns.
fn of_turned_image(n: Node) -> Session {
    let mut art = Node::clone(&square(911, 0.0, 0.0));
    art.appearance.effects = vec![effect("rasterize", json!({"addAround": 4})), effect("distort.transform", json!({"rotate": 30}))];
    placing(&art, &n)
}

/// [`in_card`] for `n`, with an offset on the instance of `Card`.
fn in_shaped_card(n: Node) -> Session {
    let mut s = in_card(n);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(200)).unwrap().appearance.effects.push(offset(2.0));
    s
}

/// [`in_card`] for `n` with an offset on its fill, with a shadow on the fill of the instance of `Card`.
fn in_shadowed_card(mut n: Node) -> Session {
    n.appearance.fill_mut().unwrap().effects.push(offset(2.0));
    let mut s = in_card(n);
    let shadow = effect("stylize.dropShadow", json!({"x": 30, "y": 0, "blur": 0}));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(200)).unwrap().appearance = instance(vec![shadow], vec![]).appearance;
    s
}

/// A document that shows type with an offset and the symbol `Card`, whose art is `n`, among its characters.
fn in_type(n: Node) -> Session {
    let mut s = in_card(n);
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 40.0, ..CharStyle::default() };
    let mut text = TextObject::point(Point::new(10.0, 150.0), "H", style.clone());
    let graphic = vectorcraft_doc::InlineArt { bounds: Some(Rect::new(60.0, 50.0, 105.0, 95.0)), ..vectorcraft_doc::InlineArt::new("Card") };
    text.runs.push(vectorcraft_doc::TextRun::inline(graphic, style));
    let mut text = Node::new(NodeId(200), NodeKind::Text(Box::new(text)));
    text.appearance.effects.push(offset(2.0));
    *Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(200)).unwrap() = text;
    s
}

/// Makes a document that shows an instance.
type Place = fn(Node) -> Session;

/// The places of instance 100, with whether Expand Appearance expands the object that is selected there.
const PLACES: &[(&str, bool, Place)] = &[
    ("alone", true, shown),
    ("with an offset", true, |n| shown_with(n, offset(2.0))),
    ("with an adjustment", true, |n| shown_with(n, hue())),
    ("with a shadow", true, |n| shown_with(n, effect("stylize.dropShadow", json!({"x": 30, "y": 0, "blur": 0})))),
    ("with a halftone", true, |n| shown_with(n, halftone())),
    ("in a group with a halftone", true, |n| shown_with(Node::group(NodeId(102), vec![Arc::new(n)]), halftone())),
    ("with a depth", true, |n| shown_with(n, effect("threeD.extrude", json!({"depth": 10})))),
    ("of a turned image", true, of_turned_image),
    ("with an adjustment, of a turned image", true, |mut n| {
        n.appearance.effects.push(hue());
        of_turned_image(n)
    }),
    ("in perspective", true, |n| shown(in_perspective(n))),
    ("in an envelope", false, |n| shown(in_envelope(n))),
    ("in the faces of a 3D effect", true, |n| shown(in_3d_faces(n))),
    ("in another symbol", false, in_card),
    ("in another symbol with an offset", true, in_shaped_card),
    ("with an offset on the fill, in another symbol with a shadow on the fill", true, in_shadowed_card),
    ("in type with an offset", true, in_type),
    ("in the opacity mask of an object in an envelope", false, |n| masking(true, n)),
];

/// `s` exported with `params` and opened again.
fn reopened(s: &mut Session, params: &Value) -> Session {
    let made = run(s, "document.export", params.clone());
    let bytes = vectorcraft_format::base64_decode(made["dataBase64"].as_str().unwrap()).unwrap();
    let doc = if params["format"] == "svg" {
        vectorcraft_svg::import(std::str::from_utf8(&bytes).unwrap()).unwrap()
    } else {
        vectorcraft_pdf::import(&bytes).unwrap()
    };
    let mut back = session();
    back.doc_mut().unwrap().doc = Arc::new(doc);
    back
}

/// A red fill that an adjustment turns green gives the art the stain of a green fill, on the canvas and in files.
#[test]
fn an_adjusted_fill_stains_the_art_as_a_fill_of_its_new_color_does() {
    let files = [json!({"format": "svg"}), json!({"format": "pdf", "compatibility": "1.3", "preserveEditing": false})];
    for (what, _, place) in PLACES {
        let [red, mut adjusted, green] = [(RED, vec![]), (RED, vec![hue()]), (GREEN, vec![])].map(|(color, effects)| place(filled(color, effects)));
        let canvas = render(&adjusted);
        assert!(differing(&canvas, &render(&red), 32) > 200, "{what}: the stain shows");
        assert_eq!(differing(&canvas, &render(&green), 0), 0, "{what}: the canvas");
        for params in &files {
            let changed = differing(&canvas, &render(&reopened(&mut adjusted, params)), 64);
            assert!(changed < 100, "{what}: {changed} pixels differ in the file of {params}");
        }
    }
}

#[test]
fn commands_that_make_art_keep_the_stain_of_an_adjusted_fill() {
    for (what, expands, place) in PLACES {
        let mut commands = vec![("symbol.delete", json!({"name": "Dot"})), ("object.flattenTransparency", json!({}))];
        if *expands {
            commands.push(("effect.expandAppearance", json!({})));
        }
        for (command, params) in commands {
            command_keeps_shapes(&mut place(filled(RED, vec![hue()])), command, params, &[], what);
        }
    }
}

/// Expand Appearance gives the fill of an instance the color that an adjustment of the fill makes. The instance stays.
#[test]
fn expand_appearance_keeps_an_instance_whose_fill_alone_is_adjusted() {
    let mut s = shown(filled(RED, vec![hue()]));
    command_keeps_look(&mut s, "effect.expandAppearance", json!({}), "an adjusted fill");
    let n = node(&s, NodeId(100));
    assert!(matches!(n.kind, NodeKind::SymbolInstance { .. }), "{:?}", n.kind);
    let fill = n.appearance.fill().unwrap();
    assert_eq!((fill.paint.color().unwrap().to_hex().as_str(), fill.effects.len()), ("#00ff00", 0));
}

fn turned() -> Effect {
    effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}))
}

fn in_envelope(member: Node) -> Node {
    let mut around = envelope_around(102, instance(vec![], vec![]));
    around.children_mut().unwrap()[0] = Arc::new(member);
    around
}

fn in_3d_faces(member: Node) -> Node {
    let mut around = Node::group(NodeId(102), vec![Arc::new(member), square(103, 20.0, 150.0)]);
    around.appearance.effects.push(turned());
    around
}

fn with_3d_faces(mut member: Node) -> Node {
    member.appearance.effects.push(turned());
    member
}

/// An envelope and the faces of a 3D effect take the art of an instance without the effects on its fill and
/// stroke, except for the color adjustments of the stain, so the art that takes its place has none. The same goes
/// for an instance in an opened file.
#[test]
fn art_in_an_envelope_or_in_3d_faces_has_no_effects_of_the_instance() {
    let art = square(911, 0.0, 0.0);
    let shown = || instance(vec![offset(6.0)], vec![]);
    let objects = [
        ("an envelope", in_envelope(shown())),
        ("a 3D effect on the group", in_3d_faces(shown())),
        ("a 3D effect on the instance", with_3d_faces(shown())),
    ];
    for (what, object) in objects {
        assert_eq!(changed_by_effects(&art, &object), 0, "{what} leaves the effect out");
        let check = |s: &Session, command: &str| {
            assert_eq!(live_objects(s).0, 0, "{what}: {command} makes art of the instance");
            assert!(row_effects(&s.doc().unwrap().doc.layers[0]).is_empty(), "{what}: {command} leaves the effect out");
        };
        for (command, params) in commands() {
            let mut s = placing(&art, &object);
            command_keeps_shapes(&mut s, command, params, &[], what);
            check(&s, command);
        }

        let mut s = placing(&art, &object);
        let before = render(&s);
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let made = doc.keep_envelope_sources(&[NodeId(100)], |d| expand_drawn_instance(d, NodeId(100), &mut 1_000, None));
        assert_eq!(made.unwrap(), Some(true), "{what}");
        check(&s, "opening a file");
        assert!(differing(&before, &render(&s), 64) < 100, "{what}: opening a file changes the drawing");
    }
}

/// A Transform effect with Random on takes its values by the id of an object, and the art has other ids. One on
/// the fill of an instance takes those of the objects in the instance's symbol, which keep their ids.
#[test]
fn random_transforms_keep_their_values_in_the_art() {
    let random = || effect("distort.transform", json!({"moveH": 30, "moveV": 20, "random": true}));
    let plain = Node::clone(&square(911, 0.0, 0.0));
    let mut moved = plain.clone();
    moved.appearance.effects.push(random());
    let inner = Node::new(NodeId(911), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
    let whole = |mut n: Node| {
        n.appearance.effects.push(random());
        n
    };
    let (bare, on_fill) = (instance(vec![], vec![]), instance(vec![random()], vec![]));
    // Whether Random stays on in the art.
    for (what, art, n, stays) in [
        ("Random in the symbol", &moved, bare.clone(), false),
        ("Random on the instance", &plain, whole(bare.clone()), false),
        ("Random on the fill of the instance", &plain, on_fill.clone(), false),
        ("Random on the fill, and an instance in the symbol", &inner, on_fill, true),
        ("Random on the instance, and an instance in the symbol", &inner, whole(bare), false),
    ] {
        for made in art_made(art, &n, what) {
            let mut found = vec![];
            made.walk(&mut |c| found.extend(c.appearance.effects.iter().map(|e| e.params["random"].clone())));
            found.extend(row_effects(&made).into_iter().map(|e| e.params["random"].clone()));
            assert_eq!(found, [json!(stays)], "{what}");
        }
    }
}

/// A document that shows an instance of `Card`, a symbol with the art `card`, which is or holds instance 100.
fn in_card(card: Node) -> Session {
    let shown = Node::new(NodeId(200), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
    let mut s = holding(vec![shown], &[200]);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.symbols.push(Symbol { dynamic: false, name: "Card".into(), art: Arc::new(card) });
    doc.fix_next_id();
    s
}

/// The art drawn for an instance, or for type in it, would lose an effect that cannot be applied in full. Type
/// that takes none of the effects of the instance stays type, with its own.
#[test]
fn an_effect_that_cannot_be_applied_in_full_keeps_the_symbol_instance() {
    let missing = || effect("plugin.test.engine.breaklinkabsent", json!({}));
    let plain = square(911, 0.0, 0.0);
    let (on_fill, on_stroke) = (instance(vec![offset(4.0)], vec![]), instance(vec![], vec![offset(4.0)]));
    let mut whole = on_fill.clone();
    whole.appearance.effects.push(missing());
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 40.0, ..CharStyle::default() };
    let mut text = Node::new(NodeId(911), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 30.0), "HE", style))));
    text.appearance.effects.push(missing());

    let [unlink, delete] = commands();
    for (what, mut s, (command, params)) in [
        ("an effect on the instance", placing(&plain, &whole), unlink.clone()),
        ("an effect on the instance", placing(&plain, &whole), delete.clone()),
        ("an effect on type in the symbol", placing(&text, &on_fill), unlink),
        ("an effect on type in the symbol", placing(&text, &on_fill), delete.clone()),
        ("an effect on an instance in another symbol", in_card(whole), delete),
    ] {
        let (doc, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert_eq!(error, "a geometry effect of a symbol instance could not be applied in full", "{what}: {command}");
        assert!(s.doc().unwrap().doc == doc, "{what}: {command} leaves the document as it was");
        assert_eq!(undo_steps(&s), steps, "{what}: {command}");
    }

    for (command, params) in commands() {
        let mut s = placing(&text, &on_stroke);
        command_keeps_shapes(&mut s, command, params, &[], "type without a stroke");
        let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
        assert!(matches!(made.kind, NodeKind::Text(_)), "{command}");
        assert_eq!(made.appearance.effects, [missing()], "{command}");
    }
}

/// Delete Symbol also makes art of the instances in other symbols, in a group and in an envelope there.
#[test]
fn delete_symbol_keeps_the_look_of_an_instance_in_another_symbol() {
    let member = || instance(vec![offset(6.0)], vec![]);
    let group = Node::group(NodeId(102), vec![Arc::new(member()), square(103, 20.0, 150.0)]);
    for (what, card, taken) in [("a group", group, 1), ("an envelope", in_envelope(member()), 0)] {
        let mut s = in_card(card);
        command_keeps_shapes(&mut s, "symbol.delete", json!({"name": "Dot"}), &[], what);
        let [card] = &s.doc().unwrap().doc.symbols[..] else { panic!("{what}: one symbol is left") };
        assert_eq!((card.name.as_str(), row_effects(&card.art).len()), ("Card", taken), "{what}");
    }
}

/// An envelope around a red square with the opacity mask `mask`, an instance of `Dot`, which is a white square. The
/// envelope bends a `linked` mask too.
fn masking(linked: bool, mask: Node) -> Session {
    let shown = Node::path(NodeId(103), shapes::rectangle(Rect::new(30.0, 30.0, 170.0, 170.0)), red_fill());
    let mut around = envelope_around(102, shown);
    let mask = OpacityMask { linked, ..OpacityMask::new(mask, true) };
    Arc::make_mut(&mut around.children_mut().unwrap()[0]).extras_mut().mask = Some(Box::new(mask));
    let mut s = holding(vec![around], &[102]);
    // White art shows all of what it covers.
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)), white);
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols[0].art = Arc::new(art);
    s
}

/// An envelope bends the linked opacity mask of an object in it, and draws an instance in that mask without the
/// effects on its fill. An unlinked mask stays as it is, with them.
#[test]
fn delete_symbol_keeps_the_look_of_an_instance_in_an_opacity_mask() {
    let masked = |linked: bool, effects: Vec<Effect>| masking(linked, instance(effects, vec![]));
    for linked in [true, false] {
        let mut s = masked(linked, vec![offset(6.0)]);
        let changed = differing(&render(&masked(linked, vec![])), &render(&s), 32);
        assert!(if linked { changed == 0 } else { changed > 200 }, "linked {linked}: the effect changes {changed} pixels");
        command_keeps_shapes(&mut s, "symbol.delete", json!({"name": "Dot"}), &[], "an opacity mask");
        let shown = node(&s, NodeId(103));
        let art = &shown.extras().mask.as_deref().unwrap().art;
        assert!(!matches!(art.kind, NodeKind::SymbolInstance { .. }), "linked {linked}");
        assert_eq!(row_effects(art).len(), usize::from(!linked), "linked {linked}");
    }
}

/// A document that shows `instance` of `Dot`, a symbol with a square and a placed document in its art. The file
/// of the placed document is read under `key`, one for each test.
fn placing_document(key: &str, instance: &Node) -> Session {
    let placed = PlacedDocument {
        link: LinkInfo::new("/art/card.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 40.0,
        height: 30.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let file = (Document::new(40.0, 30.0), Node::group(NodeId(0), vec![square(1, 0.0, 0.0)]), Rect::new(0.0, 0.0, 40.0, 30.0));
    placed_document::prime(&placed, Default::default(), file);
    let card = Node::new(NodeId(912), NodeKind::PlacedDocument(Box::new(placed)));
    let mut s = placing(&Node::group(NodeId(910), vec![square(911, 50.0, 0.0), Arc::new(card)]), instance);
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.insert(key.into(), ImageBlob::new("application/json", vec![]));
    s
}

/// The art of a placed document uses colors and images of its own file. An instance that is drawn as art stays,
/// in perspective and with shape effects both on it and on its fill.
#[test]
fn an_instance_drawn_with_a_placed_document_is_kept() {
    let mut shaped = instance(vec![offset(4.0)], vec![]);
    shaped.appearance.effects.push(offset(8.0));
    for n in [in_perspective(instance(vec![], vec![])), shaped] {
        for (command, params) in commands() {
            let mut s = placing_document("break-link-drawn-card", &n);
            let (doc, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
            let error = s.execute(command, &params).unwrap_err().to_string();
            assert!(error.ends_with("shows a placed document: expand the placed document in the symbol first"), "{command}: {error}");
            assert!(s.doc().unwrap().doc == doc, "{command} leaves the document as it was");
            assert_eq!(undo_steps(&s), steps, "{command}");
        }
    }
}

#[test]
fn an_instance_in_perspective_keeps_a_hidden_placed_document_in_its_art() {
    for (command, params) in commands() {
        let mut s = placing_document("break-link-hidden-card", &in_perspective(instance(vec![], vec![])));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let members = Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap();
        Arc::make_mut(&mut members[1]).visible = false;

        run(&mut s, command, params);
        let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
        let mut placed = vec![];
        made.walk(&mut |n| {
            if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                placed.push(n.visible);
            }
        });
        assert_eq!(placed, [false], "{command}");
    }
}

/// The opacity mask of such an instance goes on its art as it is, so a placed document in the mask stays one.
#[test]
fn an_instance_masked_by_a_placed_document_becomes_art_with_that_mask() {
    for (command, params) in commands() {
        for linked in [false, true] {
            let mut s = placing_document("break-link-mask-card", &in_perspective(instance(vec![], vec![])));
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let card = doc.symbols[0].art.children().unwrap()[1].clone();
            doc.symbols[0].art = square(911, 0.0, 0.0);
            let mask = OpacityMask { linked, ..OpacityMask::new(Node::clone(&card), true) };
            doc.node_mut(NodeId(100)).unwrap().extras_mut().mask = Some(Box::new(mask));

            run(&mut s, command, params.clone());
            let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            assert!(!matches!(made.kind, NodeKind::SymbolInstance { .. }), "{command}, linked {linked}");
            let mask = made.extras().mask.as_deref().unwrap();
            assert!(mask.linked == linked && mask.art.kind == card.kind, "{command}, linked {linked}: {mask:?}");
        }
    }
}

/// In the art of an instance that is not drawn, the object stays as it is, without the effects. The command warns
/// when a fill or stroke in the file takes one of them.
#[test]
fn a_placed_document_in_the_art_stays_one() {
    for (command, params) in commands() {
        let on_fill = instance(vec![offset(4.0)], vec![]);
        let on_stroke = instance(vec![], vec![offset(4.0)]);
        for (n, taken, warning) in [(on_fill, [1, 0], Some(ROW_EFFECTS_LEFT_OUT)), (on_stroke, [0, 0], None)] {
            let mut s = placing_document("break-link-member-card", &n);
            let reply = run(&mut s, command, params.clone());
            let members = s.doc().unwrap().doc.layers[0].children().unwrap()[0].children().unwrap();
            assert_eq!([0, 1].map(|i| row_effects(&members[i]).len()), taken, "{command}: only the square takes an effect");
            assert!(matches!(members[1].kind, NodeKind::PlacedDocument(_)), "{command}");
            assert_eq!(reply["warning"].as_str(), warning, "{command}");
            let details = reply["warningDetails"].as_array().into_iter().flatten().filter_map(Value::as_str);
            assert!(details.eq(warning), "{command}: {reply}");
        }
    }
}
