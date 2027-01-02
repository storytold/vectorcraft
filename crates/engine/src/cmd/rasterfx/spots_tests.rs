use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use craft_image_codecs::{ChannelLayout, SampleType};
use serde_json::json;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::overprint::DiscardWhite;
use vectorcraft_doc::separated::{InkPlate, MAX_NAME, Separated};
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpacing, BlendSpec, CharStyle, ColorMode, Document, Effect, FillLayer, ImageBlob, ImageObject, InlineArt, Node,
    NodeId, NodeKind, OpacityMask, PatternDef, StrokeLayer, Symbol, SymbolOverride, TextKind, TextObject, TextRun,
};
use vectorcraft_flatten::inks::InkPixels;
use vectorcraft_flatten::spots::{FlattenedSpots, Process, SpotPlate, SpotPlates, Spots, coverage, group, other_plates, uncolor};

fn document() -> Document {
    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    (*s.doc().unwrap().doc).clone()
}

fn square(paint: Paint) -> Node {
    let appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Default::default() };
    Node::path(NodeId(100), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), appearance)
}

fn ink() -> Paint {
    Paint::Solid { color: Color::rgb(0.8, 0.0, 0.4), swatch: Some("Ink".into()), tint: 1.0 }
}

fn pattern() -> Paint {
    Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }
}

fn coverage_at(d: &Document, art: Node) -> u8 {
    let mut d = d.clone();
    d.layers = vec![Arc::new(art)];
    let pixels = vectorcraft_render::Renderer::new().render_region(&d, Rect::new(0.0, 0.0, 40.0, 40.0), 1.0, true).pixels;
    coverage(&pixels)[20 * 40 + 20]
}

/// Registration in an image of flattened art prints on each spot plate of the job, on none when the
/// output does not separate, and not on more plates than an image can hold.
#[test]
fn an_image_of_flattened_registration_has_the_spot_plates_of_the_job() {
    let mut d = document();
    let mut names = vec!["Ink".to_owned()];
    let kind = |d: &Document, names: &[String]| {
        let inks = names.iter().map(|name| SpotPlate { name: name.clone(), plate: name.clone(), color: Color::BLACK }).collect();
        FlattenedSpots::for_plates(d, &square(Paint::registration()), &BTreeSet::new(), &SpotPlates { inks, conflict: false }).0
    };
    assert!(matches!(kind(&d, &[]), FlattenedSpots::None));
    for k in 0..28 {
        let FlattenedSpots::Kept(spots) = kind(&d, &names) else { panic!("{} plates", names.len()) };
        assert_eq!(spots.inks().collect::<Vec<_>>(), names);
        let (plate, art) = spots.plate(&d, &square(Paint::registration()), &names[k]);
        assert!(coverage_at(&plate, art) > 250, "{}", names[k]);
        let mut next = d.swatch("Ink").unwrap().clone();
        next.name = format!("Ink {k}");
        names.push(next.name.clone());
        d.swatches.push(next);
    }
    assert!(matches!(kind(&d, &names), FlattenedSpots::Mixed));
}

#[test]
fn a_spot_text_frame_uses_process_colors_when_its_paints_blend_channels() {
    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
    let id = s.execute("text.create", &json!({"x": 0, "y": 0, "text": "Text", "area": {"width": 40, "height": 40}})).unwrap();
    let mut art = s.doc().unwrap().doc.node(NodeId(id["id"].as_u64().unwrap())).unwrap().clone();
    let set_frame = |art: &mut Node, spot| {
        let NodeKind::Text(t) = &mut art.kind else { panic!("expected area text") };
        t.type_path_paint = Some(Box::new(Appearance {
            items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))), AppearanceItem::Fill(spot)],
            ..Default::default()
        }));
        assert!(art.type_path_shape().is_some());
    };
    let d = document();
    let mut spot = FillLayer::new(ink());
    set_frame(&mut art, spot.clone());
    assert!(Spots::of(&d, &art).unwrap().inks().any(|name| name == "Ink"));
    spot.blend = BlendMode::Screen;
    set_frame(&mut art, spot);
    assert!(Spots::of(&d, &art).is_none(), "Screen blends the frame's spot and process fills");
}

fn check_text_frame_effect(effect: Effect, on_fill: bool) {
    let d = document();
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(5.0, 10.0, 19.0, 30.0)) };
    let mut frame = Appearance::basic(ink(), Paint::None, 0.0);
    if on_fill {
        frame.items[0].effects_mut().push(effect);
    } else {
        frame.effects.push(effect);
    }
    text.type_path_paint = Some(Box::new(frame));
    let art = Node::new(NodeId(100), NodeKind::Text(Box::new(text)));
    let spots = Spots::of(&d, &art).expect("the frame's spot ink can be separated");

    // The sample at (20, 20) is outside the frame but covered by its effect.
    let (process, process_art) = spots.process(&d, &art);
    assert!(coverage_at(&process, process_art) > 0, "the frame effect draws in the process image");
    let (plate, plate_art) = spots.plate(&d, &art, "Ink");
    assert_eq!(coverage_at(&plate, plate_art), 0, "the frame effect adds no spot ink");
}

/// The process colors of a mesh piece between CMYK corners and corners in a spot ink are the CMYK
/// corners' inks alone, by their share of the piece.
#[test]
fn a_mesh_piece_beside_a_spot_corner_keeps_its_process_inks() {
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance, mesh_quad_nodes};
    let mut d = document();
    let mut mesh =
        GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), 1, 1, Color::cmyk(1.0, 0.2, 0.0, 0.0), MeshAppearance::Flat, 0.0)
            .unwrap();
    for r in 0..=1 {
        let i = mesh.idx(r, 0);
        mesh.points[i].set_paint(&ink());
    }
    let pieces = vectorcraft_doc::with_mesh_inks(|name| name == "Ink", || mesh_quad_nodes(&mesh, 4));
    assert_eq!(pieces.len(), 16);
    let art = Node::new(d.alloc_id(), NodeKind::Group { children: pieces.into_iter().map(Arc::new).collect(), clip: false });
    let (_, process) = Spots::of(&d, &art).unwrap().process(&d, &art);
    let children = process.children().unwrap();
    assert_eq!(children.len(), 16);
    for (i, piece) in children.iter().enumerate() {
        let Some(Paint::Solid { color: Color::Cmyk { c, m, y, k }, .. }) = piece.appearance.fill().map(|f| &f.paint) else {
            panic!("piece {i}: {:?}", piece.appearance.items)
        };
        let share = ((i % 4) as f32 + 0.5) / 4.0;
        for (got, want) in [(*c, share), (*m, 0.2 * share), (*y, 0.0), (*k, 0.0)] {
            assert!((got - want).abs() < 1e-5, "piece {i}: {got}, not {want}");
        }
    }
}

#[test]
fn a_text_frame_shadow_stays_in_process_colors() {
    check_text_frame_effect(
        Effect {
            id: "stylize.dropShadow".into(),
            params: json!({"mode": "normal", "color": "#000000", "opacity": 100, "x": 7, "y": 0, "blur": 1}),
            visible: true,
        },
        false,
    );
}

#[test]
fn a_text_frame_fill_glow_stays_in_process_colors() {
    check_text_frame_effect(
        Effect { id: "stylize.outerGlow".into(), params: json!({"mode": "normal", "color": "#000000", "opacity": 100, "blur": 5}), visible: true },
        true,
    );
}

/// Characters overprint on the plate of a spot ink they have none of and, when they have no process
/// ink, in the process colors, except paper white under Discard White Overprint.
#[test]
fn overprinting_characters_keep_the_colors_below_them_in_separations() {
    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let (black, white) = (Paint::solid(Color::BLACK), Paint::solid(Color::WHITE));
    for (discard, fill, on_plate, on_process) in
        [(true, black, true, false), (true, white.clone(), false, false), (false, white, true, true), (true, ink(), false, true)]
    {
        d.setup.discard_white_overprint = discard;
        let style = CharStyle { fill, overprint_fill: true, ..Default::default() };
        let text = Node::new(NodeId(101), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Text", style))));
        let art = Node::group(NodeId(102), vec![Arc::new(square(ink())), Arc::new(text)]);
        assert!(!Spots::of(&d, &art).unwrap().overprints(), "only separations show overprints");
        let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        assert!(found.overprints());
        for ((out, art), kept) in [(found.plate(&d, &art, "Ink"), on_plate), (found.process(&d, &art), on_process)] {
            let NodeKind::Text(t) = &art.children().unwrap()[1].kind else { panic!("type") };
            assert_eq!(t.runs.len(), 1);
            assert_eq!(t.runs[0].style.overprint_fill, kept);
            assert!(!out.setup.discard_white_overprint, "the white of an absent ink overprints");
        }
    }
}

/// Whether the fill of the art that instance `n` of `d` shows overprints: for type, that of its frame.
fn shown_overprint(d: &Document, n: &Node) -> bool {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { panic!("an instance") };
    let art = vectorcraft_doc::symbol_overrides::instance_art(&d.symbol(symbol).unwrap().art, n);
    let items = if let NodeKind::Text(t) = &art.kind { &t.type_path_paint.as_deref().unwrap().items } else { &art.appearance.items };
    let AppearanceItem::Fill(fill) = &items[0] else { panic!("a fill") };
    fill.overprint
}

/// The frame of area type in a stained instance overprints as the color that the stain gives it does.
#[test]
fn a_type_frame_in_a_stained_instance_overprints_as_its_stained_color_does() {
    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let (black, white) = (Paint::solid(Color::BLACK), Paint::solid(Color::WHITE));
    // The stain's opacity, then what the plate and the process colors keep.
    for (source, paint, opacity, right) in [
        (black.clone(), white.clone(), 1.0, [false, false]),
        (white.clone(), black.clone(), 1.0, [true, false]),
        (black.clone(), white.clone(), 0.5, [true, false]),
        (black.clone(), ink(), 0.5, [true, false]),
        (black.clone(), ink(), 1.0, [false, true]),
    ] {
        let mut frame = Appearance::basic(source.clone(), Paint::None, 0.0);
        *frame.items[0].overprint_mut() = true;
        let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)) };
        text.type_path_paint = Some(Box::new(frame));
        let art = Node::new(NodeId(100), NodeKind::Text(Box::new(text)));
        d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: false }];
        let mut stained = Node::new(NodeId(101), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut fill = FillLayer::new(paint.clone());
        fill.opacity = opacity;
        stained.appearance.items.push(AppearanceItem::Fill(fill));
        let art = Node::group(NodeId(103), vec![Arc::new(square(ink())), Arc::new(stained)]);
        let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        for (i, (out, art)) in [found.plate(&d, &art, "Ink"), found.process(&d, &art)].into_iter().enumerate() {
            let shown = shown_overprint(&out, &art.children().unwrap()[1]);
            assert_eq!(shown, right[i], "{paint:?} on {source:?}, stain {opacity}, image {i}");
        }
    }
}

/// An instance that repaints its symbol's overprinting art, with an override or a stain, overprints
/// as its own paint does. An instance without paints of its own keeps the overprints of the symbol.
#[test]
fn repainted_symbol_instances_overprint_as_their_own_paint_does() {
    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let (black, white) = (Paint::solid(Color::BLACK), Paint::solid(Color::WHITE));
    // The stain's opacity, or `None` for an override; then what the plate and the process colors keep.
    for (source, paint, stain, right) in [
        (black.clone(), white.clone(), None, [false, false]),
        (white.clone(), black.clone(), None, [true, false]),
        (black.clone(), ink(), None, [false, true]),
        (black.clone(), white.clone(), Some(1.0), [false, false]),
        (white.clone(), black.clone(), Some(1.0), [true, false]),
        (black.clone(), white.clone(), Some(0.5), [true, false]),
        (black.clone(), ink(), Some(0.5), [true, false]),
        (black.clone(), ink(), Some(1.0), [false, true]),
    ] {
        let mut art = square(source.clone());
        *art.appearance.items[0].overprint_mut() = true;
        d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: true }];
        let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut repainted = instance(101);
        if let Some(opacity) = stain {
            let mut fill = FillLayer::new(paint.clone());
            fill.opacity = opacity;
            repainted.appearance.items.push(AppearanceItem::Fill(fill));
        } else {
            repainted.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(paint.clone()), ..Default::default() });
        }
        let members = vec![Arc::new(square(ink())), Arc::new(repainted), Arc::new(instance(102))];
        let art = Node::group(NodeId(103), members);
        let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        // Black has process ink, and the white overprint is discarded.
        let plain = [source == black, false];
        for (i, (out, art)) in [found.plate(&d, &art, "Ink"), found.process(&d, &art)].into_iter().enumerate() {
            let members = art.children().unwrap();
            let what = format!("{paint:?} on {source:?}, stain {stain:?}, image {i}");
            assert_eq!(shown_overprint(&out, &members[1]), right[i], "{what}");
            assert_eq!(shown_overprint(&out, &members[2]), plain[i], "{what}: the symbol's own paint");
        }
    }
}

/// The image of a spot ink holds what a stained instance prints in that ink: all of a full stain in
/// it, and nothing of a half stain, which mixes the art into process colors. The process image shows
/// that mix. An instance around the stained one passes its own full stain on to it.
#[test]
fn a_stained_instance_is_in_the_image_of_the_ink_it_prints_in() {
    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let black = Paint::solid(Color::BLACK);
    let stained = |id, symbol: &str, paint: &Paint, opacity: f32| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut fill = FillLayer::new(paint.clone());
        fill.opacity = opacity;
        n.appearance.items.push(AppearanceItem::Fill(fill));
        n
    };
    for (source, paint, opacity, around, covered) in [
        (ink(), black.clone(), 0.5, [].as_slice(), false),
        (black.clone(), ink(), 0.5, &[], false),
        (black.clone(), ink(), 1.0, &[], true),
        (ink(), black.clone(), 1.0, &[], false),
        // The outer stain gives the half stain Ink to mix with the black mark.
        (black.clone(), black.clone(), 0.5, &[ink()], false),
        (black.clone(), black.clone(), 1.0, &[ink()], true),
        // Both nested fills take Ink, so the half stain mixes Ink with itself.
        (ink(), black.clone(), 0.5, &[black.clone(), ink()], true),
    ] {
        let what = format!("{paint:?} at {opacity} on {source:?} in {around:?}");
        let mut shown = stained(101, "Mark", &paint, opacity);
        d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(square(source)), dynamic: false }];
        for ((id, name), paint) in [(102, "Card"), (105, "Envelope")].into_iter().zip(around) {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(shown), dynamic: false });
            shown = stained(id, name, paint, 1.0);
        }
        // A corner in the ink keeps its image in every case.
        let corner = Node::path(NodeId(104), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::basic(ink(), Paint::None, 0.0));
        let art = Node::group(NodeId(103), vec![Arc::new(corner), Arc::new(shown)]);
        let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        let (plate, plate_art) = found.plate(&d, &art, "Ink");
        let coverage = coverage_at(&plate, plate_art);
        assert!(if covered { coverage > 250 } else { coverage < 5 }, "{what}: the ink covers {coverage}");
        // White where the art is in the ink. The mix of black and the ink, or black, is darker than the ink.
        let (process, process_art) = found.process(&d, &art);
        let dark = coverage_at(&process, process_art);
        assert_eq!(dark > 100, !covered, "{what}: the process image is {dark} dark");
    }
}

/// The stain of a blend's key reaches a half stain in its symbol. An instance and an inline graphic of the
/// symbol in the same art draw a copy with the mix of that half stain in its own color.
#[test]
fn a_blend_key_stains_the_half_stain_in_a_symbol_that_other_art_shows_too() {
    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let instance = |id, symbol: &str, stain: Option<(Paint, f32)>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        if let Some((paint, opacity)) = stain {
            n.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(paint) }));
        }
        n
    };
    let nested = instance(101, "Mark", Some((Paint::solid(Color::BLACK), 0.5)));
    d.symbols = vec![
        Symbol { name: "Mark".into(), art: Arc::new(square(ink())), dynamic: false },
        Symbol { name: "Card".into(), art: Arc::new(nested), dynamic: false },
    ];
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    text.runs = vec![TextRun::inline(InlineArt::new("Card"), CharStyle::default())];
    let children = [105, 106].map(|id| Arc::new(instance(id, "Card", Some((ink(), 1.0))))).to_vec();
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
    let members = vec![
        Node::new(NodeId(102), NodeKind::Text(Box::new(text))),
        instance(103, "Card", None),
        Node::new(NodeId(104), NodeKind::Blend { children, spec: Box::new(spec) }),
    ];
    let art = Node::group(NodeId(107), members.into_iter().map(Arc::new).collect());
    let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
    let (plate, plate_art) = found.plate(&d, &art, "Ink");
    let members = plate_art.children().unwrap();
    let NodeKind::Text(t) = &members[0].kind else { panic!("type") };
    let NodeKind::SymbolInstance { symbol, .. } = &members[1].kind else { panic!("an instance") };
    assert_eq!(&t.runs[0].inline.as_ref().unwrap().symbol, symbol, "one copy for both");
    let shown = coverage_at(&plate, (*members[1]).clone());
    assert!(shown < 5, "the mix of black and the ink is in process colors: {shown}");
    let blended = coverage_at(&plate, (*members[2]).clone());
    assert!(blended > 250, "the stain of the keys puts the art in the ink: {blended}");
}

/// A hidden instance needs no copy of its symbol, nor does one whose paints a Repeater replaces with
/// the color each copy samples.
#[test]
fn instances_that_do_not_show_their_own_paints_keep_their_symbol() {
    use vectorcraft_doc::repeater::{BackdropMode, RepeaterGrid};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let mut mark = square(Paint::solid(Color::BLACK));
    *mark.appearance.items[0].overprint_mut() = true;
    d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false }];
    let mut shown = Node::new(NodeId(101), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    shown.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::WHITE))));
    let mut hidden = shown.clone();
    hidden.visible = false;
    let repeated = |colorizer| {
        let mut grid = RepeaterGrid::for_source(Rect::new(0.0, 0.0, 40.0, 40.0));
        grid.backdrop.colorizer = colorizer;
        let source = vec![Arc::new(shown.clone()), Arc::new(square(Paint::None))];
        Node::new(NodeId(102), NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source }))
    };
    let members = [square(ink()), shown.clone(), hidden, repeated(BackdropMode::None), repeated(BackdropMode::BackdropContent)];
    let art = Node::group(NodeId(103), members.into_iter().map(Arc::new).collect());
    let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
    let (_, art) = found.plate(&d, &art, "Ink");
    let members = art.children().unwrap();
    let keeps = |n: &Node| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Mark");
    let source = |n: &Node| if let NodeKind::Repeat(spec) = &n.kind { keeps(&spec.source[0]) } else { panic!("a repeat") };
    assert!(!keeps(&members[1]), "the shown instance takes a copy");
    assert!(keeps(&members[2]), "the hidden instance");
    assert!(!source(&members[3]), "a Repeater that keeps the colors");
    assert!(source(&members[4]), "a Repeater that samples colors");
}

/// The keys and steps of a blend print in the ink that they show: a stain in the ink covers black art, and
/// the mix of the two prints in process colors, also where a symbol holds the blend.
#[test]
fn the_steps_of_a_stained_blend_are_in_the_image_of_the_ink_they_print_in() {
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let tile = |id, x: f64, paint: Paint| {
        let shape = shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0));
        Node::path(NodeId(id), shape, Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Default::default() })
    };
    let black = || Paint::solid(Color::BLACK);
    // The step is at the origin, between keys that are 60 pt to its sides.
    let key = |id, x: f64, stain: Option<f32>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((x, 0.0)) });
        n.appearance.items.extend(stain.map(|opacity| AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(ink()) })));
        n
    };
    for (what, keys, covered) in [
        ("half stains", [key(101, -60.0, Some(0.5)), key(102, 60.0, Some(0.5))], false),
        ("no stain and a full one", [key(101, -60.0, Some(0.0)), key(102, 60.0, Some(1.0))], false),
        ("full stains", [key(101, -60.0, Some(1.0)), key(102, 60.0, Some(1.0))], true),
        ("a half filled path and an instance", [faint(tile(101, -60.0, ink())), key(102, 60.0, None)], false),
    ] {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
        let blend = Node::new(NodeId(103), NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Box::new(spec) });
        for in_symbol in [false, true] {
            let mut d = document();
            d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(square(black())), dynamic: false }];
            let mut shown = blend.clone();
            if in_symbol {
                d.symbols.push(Symbol { name: "Card".into(), art: Arc::new(shown), dynamic: false });
                shown = Node::new(NodeId(104), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
            }
            // Art in the ink, away from the step, keeps its image in every case.
            let art = Node::group(NodeId(105), vec![Arc::new(tile(106, 200.0, ink())), Arc::new(shown)]);
            let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
            let (plate, plate_art) = found.plate(&d, &art, "Ink");
            let coverage = coverage_at(&plate, plate_art);
            assert!(if covered { coverage > 250 } else { coverage < 5 }, "{what}, in a symbol: {in_symbol}: the ink covers {coverage}");
            let (process, process_art) = found.process(&d, &art);
            let dark = coverage_at(&process, process_art);
            assert_eq!(dark > 100, !covered, "{what}, in a symbol: {in_symbol}: the process image is {dark} dark");
        }
    }
}

/// The images of art mix a partial stain by the amounts of each ink when the limit on copied objects keeps
/// the symbol of the stained instance, or the blend that it is in, and the stain and the art are in two
/// inks. Within the limit they do not.
#[test]
fn stains_of_instances_that_keep_their_symbol_mix_the_amounts_of_two_inks() {
    use vectorcraft_doc::repeater::{BackdropMode, RepeaterGrid};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    use vectorcraft_flatten::testing::with_copied_objects;

    let separate = BTreeSet::from(["Ink".to_owned()]);
    let instance = |id, symbol: &str, stain: Option<(Paint, f32)>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        if let Some((paint, opacity)) = stain {
            n.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(paint) }));
        }
        n
    };
    // Whether the images mix two inks without room for copies, and with it.
    let mixes = |mark: Node, card: Option<Node>, art: Node, converted: &BTreeSet<String>| {
        let mut d = document();
        d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false }];
        d.symbols.extend(card.map(|art| Symbol { name: "Card".into(), art: Arc::new(art), dynamic: false }));
        let art = Node::group(NodeId(107), vec![Arc::new(square(ink())), Arc::new(art)]);
        let spots = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        let found = || spots.mixes_ink_amounts(&d, &art, converted);
        (with_copied_objects(0, found), found())
    };
    let blended = |a: Node, b: Node| {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
        Node::new(NodeId(104), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec) })
    };
    let keys =
        |paint: &Paint, a: f32, b: f32| blended(instance(102, "Mark", Some((paint.clone(), a))), instance(103, "Mark", Some((paint.clone(), b))));
    let black = Paint::solid(Color::BLACK);
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    // A compound path in the ink, whose member has paints of its own.
    let compound = |member: Node| {
        let kind = NodeKind::Compound { children: vec![Arc::new(member)], rule: craft_geom::FillRule::NonZero };
        let mut n = Node::new(NodeId(109), kind);
        n.appearance = Appearance::basic(ink(), Paint::None, 0.0).into();
        n
    };
    for (what, mark, art, mixed) in [
        ("a blend in a compound path", &black, compound(keys(&ink(), 0.5, 0.5)), false),
        ("an instance alone", &black, instance(102, "Mark", Some((ink(), 0.5))), true),
        ("half stains", &black, keys(&ink(), 0.5, 0.5), true),
        ("a process stain on the ink", &ink(), keys(&black, 0.5, 0.5), true),
        ("a step between no stain and a full one", &black, keys(&ink(), 0.0, 1.0), true),
        ("full stains", &black, keys(&ink(), 1.0, 1.0), false),
        ("no stains", &black, keys(&ink(), 0.0, 0.0), false),
        ("stains in the ink of the art", &ink(), keys(&ink(), 0.5, 0.5), false),
        ("process colors", &black, keys(&blue, 0.5, 0.5), false),
        ("a step of a half filled path", &black, blended(faint(square(ink())), instance(103, "Mark", None)), true),
    ] {
        assert_eq!(mixes(square(mark.clone()), None, art, &BTreeSet::new()), (mixed, false), "{what}");
    }
    let converted = mixes(square(black.clone()), None, keys(&ink(), 0.5, 0.5), &separate);
    assert_eq!(converted, (false, false), "a job that prints the ink in process colors");

    // The steps near the shown fill have a part of its opacity.
    let mut hidden = instance(103, "Mark", Some((ink(), 0.0)));
    hidden.appearance.fill_mut().unwrap().visible = false;
    let faded = blended(instance(102, "Mark", Some((ink(), 1.0))), hidden);
    assert_eq!(mixes(square(black.clone()), None, faded, &BTreeSet::new()), (true, false), "a hidden fill");

    // The members of groups blend in pairs.
    let key = |id| {
        let members = vec![Arc::new(faint(square(blue.clone()))), Arc::new(instance(id, "Mark", Some((ink(), 1.0))))];
        Node::group(NodeId(id + 10), members)
    };
    let beside_faint = mixes(square(black.clone()), None, blended(key(102), key(103)), &BTreeSet::new());
    assert_eq!(beside_faint, (false, false), "a faint path beside full stains");

    // A stain reaches the paints that the art of the symbol draws, and the stain of an instance in it but
    // not the art of that instance.
    let beside = Node::group(NodeId(108), vec![Arc::new(square(ink())), Arc::new(instance(101, "Mark", None))]);
    let cards = |stain: f32| blended(instance(102, "Card", Some((ink(), stain))), instance(103, "Card", Some((ink(), stain))));
    let mut unstroked = square(ink());
    unstroked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black.clone(), 0.0)));
    for (what, card, art, mixed) in [
        ("a full stain in the symbol", instance(101, "Mark", Some((ink(), 1.0))), cards(0.5), false),
        ("a stroke of no width in the symbol", unstroked, cards(0.5), false),
        ("a black member of a compound path in the ink", compound(square(black.clone())), cards(0.5), false),
        ("a half stain in the symbol of the keys", instance(101, "Mark", Some((ink(), 0.5))), cards(0.0), true),
        ("a half stain in black that full ones put in the ink", instance(101, "Mark", Some((black.clone(), 0.5))), cards(1.0), true),
        ("an unstained instance beside art in the ink", beside, cards(0.5), false),
        ("a blend in the symbol of a plain instance", blended(faint(square(ink())), instance(101, "Mark", None)), instance(102, "Card", None), true),
    ] {
        assert_eq!(mixes(square(black.clone()), Some(card), art, &BTreeSet::new()), (mixed, false), "{what}");
    }

    // A tint of the whole art mixes with the paints that no other change of the instance replaces, in the
    // objects without a tint of their own.
    let change = |path: &[u32], paint: Paint| SymbolOverride { path: path.to_vec(), fill: Some(paint), ..Default::default() };
    let tint = |path: &[u32], amount: f32| SymbolOverride { tint: Some(amount), ..change(path, ink()) };
    let stroke = SymbolOverride { path: vec![0], stroke: Some(ink()), ..Default::default() };
    let mut stroked = square(ink());
    stroked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black.clone(), 1.0)));
    for (what, member, changes, mixed) in [
        ("a tint alone", square(black.clone()), vec![tint(&[], 0.5)], true),
        ("a fill in the ink of the tint", square(black.clone()), vec![tint(&[], 0.5), change(&[0], ink())], false),
        ("a fill given before the tint", square(black.clone()), vec![change(&[0], ink()), tint(&[], 0.5)], false),
        ("a fill beside a black stroke", stroked.clone(), vec![tint(&[], 0.5), change(&[0], ink())], true),
        ("a stroke in the ink of the tint", stroked, vec![tint(&[], 0.5), stroke], false),
        ("an object kept out of the tint", square(black.clone()), vec![tint(&[], 0.5), tint(&[0], 0.0)], false),
        ("an object with a full tint", square(black.clone()), vec![tint(&[], 0.5), tint(&[0], 1.0)], false),
        ("an object with a half tint", square(black.clone()), vec![tint(&[], 0.5), tint(&[0], 0.5)], true),
    ] {
        let mut changed = instance(102, "Mark", None);
        changed.extras_mut().symbol_overrides = changes;
        let mark = Node::group(NodeId(108), vec![Arc::new(member)]);
        assert_eq!(mixes(mark, None, changed.clone(), &BTreeSet::new()), (mixed, false), "{what}");
        // A full stain covers the tint, and a faint one leaves it.
        for (opacity, mixed) in [(1.0, false), (0.01, true)] {
            let mut stained = changed.clone();
            stained.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(ink()) }));
            let mark = Node::group(NodeId(108), vec![Arc::new(square(black.clone()))]);
            if what == "a tint alone" {
                assert_eq!(mixes(mark, None, stained, &BTreeSet::new()), (mixed, false), "{what} under a stain of {opacity}");
            }
        }
    }

    // The color that each copy samples replaces the stain.
    let mut grid = RepeaterGrid::for_source(Rect::new(0.0, 0.0, 40.0, 40.0));
    grid.backdrop.colorizer = BackdropMode::BackdropContent;
    let source = vec![Arc::new(instance(102, "Mark", Some((ink(), 0.5)))), Arc::new(square(Paint::None))];
    let sampled = Node::new(NodeId(105), NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source }));
    assert_eq!(mixes(square(black.clone()), None, sampled, &BTreeSet::new()), (false, false), "a Repeater that samples colors");

    // A symbol with more objects than all copies hold.
    let member = Arc::new(square(black));
    let large = Node::group(NodeId(106), vec![member; 200_000]);
    let past_limit = mixes(large, None, instance(102, "Mark", Some((ink(), 0.5))), &BTreeSet::new());
    assert_eq!(past_limit, (true, true), "a symbol past the limit");
}

/// `n` with half of the opacity of its fill.
fn faint(mut n: Node) -> Node {
    n.appearance.fill_mut().unwrap().opacity = 0.5;
    n
}

/// A stain reaches the instances inside the symbol that have a stain of their own.
#[test]
fn a_stain_around_a_stained_instance_decides_its_overprint() {
    let mut d = document();
    let separate = BTreeSet::from(["Ink".to_owned()]);
    let mut mark = square(Paint::solid(Color::BLACK));
    *mark.appearance.items[0].overprint_mut() = true;
    let stained = |id, symbol: &str, paint: Paint| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(paint)));
        n
    };
    let nested = stained(101, "Mark", Paint::solid(Color::BLACK));
    d.symbols = vec![
        Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false },
        Symbol { name: "Nest".into(), art: Arc::new(nested), dynamic: false },
    ];
    for (paint, kept) in [(Paint::solid(Color::WHITE), false), (Paint::solid(Color::BLACK), true)] {
        let art = Node::group(NodeId(103), vec![Arc::new(square(ink())), Arc::new(stained(102, "Nest", paint))]);
        let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        let (out, art) = found.plate(&d, &art, "Ink");
        let NodeKind::SymbolInstance { symbol, .. } = &art.children().unwrap()[1].kind else { panic!("an instance") };
        assert_eq!(shown_overprint(&out, &out.symbol(symbol).unwrap().art), kept);
    }
}

/// Registration beside spot art in a job with more spot inks than one image has plates for prints on all of
/// them, in several images, and the art keeps the plate of its own ink.
#[test]
fn registration_prints_on_more_spot_plates_than_one_image_holds() {
    let mut d = document();
    let mut separate = BTreeSet::from(["Ink".to_owned(), REGISTRATION.to_owned()]);
    for i in 0..61 {
        let name = format!("Other {i}");
        let paint = Paint::solid(Color::rgb(0.0, 0.4, 0.8));
        d.swatches.push(Swatch { name: name.clone(), paint, global: true, spot: true });
        separate.insert(name);
    }
    let art = Node::group(NodeId(103), vec![Arc::new(square(Paint::registration())), Arc::new(square(ink()))]);
    let found = Spots::for_plates(&d, &art, Some(&separate)).expect("the art keeps its inks");
    assert_eq!(found.inks().collect::<Vec<_>>(), ["Ink"]);
    assert_eq!(found.images(|| 4), 5, "the ink, the process colors, the mask and two images with the other plates");
    // A large image holds fewer plates.
    assert_eq!((other_plates(4), other_plates(3000 * 3000)), (60, 55));
    assert!(Separated::fits(3000, 3000, 4 + 55) && !Separated::fits(3000, 3000, 4 + 56));
    assert!(Separated::fits(8192, 8192, 4 + other_plates(8192 * 8192)), "the most pixels");
    assert_eq!(found.images(|| 8192 * 8192), 19, "sixteen images with the other plates");
    let printed = plates_of_images(&mut d, &found, &art);
    separate.retain(|name| name.starts_with("Other"));
    assert_eq!(printed, separate);
}

/// The names of the spot plates in the images that print `art`, whose inks are `found`, 2 × 2 pixels large.
fn plates_of_images(d: &mut Document, found: &Spots, art: &Node) -> BTreeSet<String> {
    let plates = found.plates(d, art, &mut |_| Some(vec![255; 4])).unwrap();
    let pixels = InkPixels::new(2, 2, vec![0; 16], vec![255; 4]);
    let place = |d: &mut Document, blob: ImageBlob| {
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        let image = ImageObject { key, width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
    };
    let images = group(d, Process::Inks(pixels), plates, true, &place).expect("the images of the art");
    let mut printed = BTreeSet::new();
    images.walk(&mut |n| {
        let NodeKind::Image(im) = &n.kind else { return };
        for (name, _) in d.images[&im.key].spot_plates() {
            assert!(printed.insert(name), "one image holds each plate");
        }
    });
    printed
}

/// A name of the longest length for a plate of an image, and one that is a byte longer.
fn names_around_the_limit() -> [String; 2] {
    let names = ["é".repeat(127) + "x", "é".repeat(128)];
    assert_eq!(names.each_ref().map(String::len), [MAX_NAME, MAX_NAME + 1]);
    names
}

/// Art in Registration keeps its own ink and the plates of the job in a job with a spot ink whose name is too
/// long for a plate. Only that ink has no plate.
#[test]
fn a_name_too_long_for_a_plate_leaves_registration_the_other_plates() {
    let mut d = document();
    let [longest, too_long] = names_around_the_limit();
    let mut separate = BTreeSet::from(["Ink".to_owned(), REGISTRATION.to_owned()]);
    for name in [&longest, &too_long] {
        let paint = Paint::solid(Color::rgb(0.0, 0.4, 0.8));
        d.swatches.push(Swatch { name: name.clone(), paint, global: true, spot: true });
        separate.insert(name.clone());
    }
    let art = Node::group(NodeId(103), vec![Arc::new(square(Paint::registration())), Arc::new(square(ink()))]);
    let found = Spots::for_plates(&d, &art, Some(&separate)).expect("the art keeps its inks");
    assert_eq!(found.inks().collect::<Vec<_>>(), ["Ink"]);
    assert_eq!(found.lacked_plates, [too_long.as_str()]);
    assert_eq!(plates_of_images(&mut d, &found, &art), BTreeSet::from([longest]));
    separate.remove(&too_long);
    assert!(Spots::for_plates(&d, &art, Some(&separate)).unwrap().lacked_plates.is_empty());
}

/// The same for an image of flattened art, and the plate that goes without the Registration is told.
#[test]
fn flattened_registration_goes_without_a_plate_whose_name_is_too_long() {
    let d = document();
    let [longest, too_long] = names_around_the_limit();
    let found = |names: &[&str]| {
        let inks = names.iter().map(|name| SpotPlate { name: (*name).into(), plate: (*name).into(), color: Color::BLACK }).collect();
        FlattenedSpots::for_plates(&d, &square(Paint::registration()), &BTreeSet::new(), &SpotPlates { inks, conflict: false })
    };
    for (names, told) in [(vec!["Ink", &longest], false), (vec!["Ink", &longest, &too_long], true)] {
        let (kept, missed) = found(&names);
        let FlattenedSpots::Kept(kept) = kept else { panic!("the plates of {} inks", names.len()) };
        assert_eq!(kept.inks().collect::<Vec<_>>(), ["Ink", &longest]);
        let missed = if let FlattenedSpots::Kept(missed) = &missed { missed.inks().collect() } else { vec![] };
        assert_eq!(missed, if told { vec![REGISTRATION] } else { vec![] }, "{} inks", names.len());
    }
}

/// A stain or an override in a swatch named like a process ink overprints with the objects of the symbol
/// that overprint and knocks out with the others. A translucent object that knocks out therefore adds its
/// amount to the process ink left below it.
#[test]
fn a_repainted_symbol_overprints_only_with_its_overprinting_objects() {
    let mut d = document();
    let separate = BTreeSet::from(["Cyan".to_owned(), "Ink".to_owned()]);
    let cyan = || Paint::Solid { color: Color::cmyk(1.0, 0.0, 0.0, 0.0), swatch: Some("Cyan".into()), tint: 1.0 };
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    let half = |id, x| {
        let appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(ink()))], ..Default::default() };
        Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 40.0)), appearance)
    };
    let mut overprinting = half(110, 0.0);
    *overprinting.appearance.items[0].overprint_mut() = true;
    let mut knockout = half(111, 20.0);
    knockout.opacity = 0.5;
    let mark = Node::group(NodeId(112), vec![Arc::new(overprinting), Arc::new(knockout)]);
    let instance = |id, symbol: &str, stain: Option<Paint>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        n.appearance.items.extend(stain.map(|paint| AppearanceItem::Fill(FillLayer::new(paint))));
        n
    };
    let mut overridden = instance(104, "Mark", None);
    overridden.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![1], fill: Some(cyan()), ..Default::default() });
    // The instance in the symbol `Card`, the one in the art, and whether the left half overprints in cyan.
    for (what, nested, shown, left) in [
        ("a stain", instance(101, "Mark", None), instance(102, "Mark", Some(cyan())), true),
        ("a stain in a symbol", instance(101, "Mark", Some(cyan())), instance(102, "Card", None), true),
        ("a stain around a stain", instance(101, "Mark", Some(ink())), instance(102, "Card", Some(cyan())), true),
        ("an override", instance(101, "Mark", None), overridden, false),
    ] {
        d.symbols = vec![
            Symbol { name: "Mark".into(), art: Arc::new(mark.clone()), dynamic: true },
            Symbol { name: "Card".into(), art: Arc::new(nested), dynamic: false },
        ];
        // 40% of the process ink is below both halves.
        let art = Node::group(NodeId(103), vec![Arc::new(square(Paint::solid(Color::cmyk(0.4, 0.0, 0.0, 0.0)))), Arc::new(shown)]);
        let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
        let halves = |(mut doc, art): (Document, Node)| {
            doc.layers = vec![Arc::new(art)];
            let cover = coverage(&vectorcraft_render::Renderer::new().render_region(&doc, page, 1.0, true).pixels);
            [cover[20 * 40 + 10], cover[20 * 40 + 30]]
        };
        let [over, under] = halves(found.plate(&d, &art, "Cyan"));
        assert_eq!(over > 250, left, "{what}: {over} on the left of the plate");
        assert!(under.abs_diff(128) < 5, "{what}: {under} on the right of the plate");
        let [over, under] = halves(found.overprinting_plate(&d, &art, "Cyan").expect("the right half knocks out"));
        assert_eq!(over > 250, left, "{what}: {over} overprints on the left");
        assert!(under < 5, "{what}: {under} overprints on the right");

        // The images print one over the other: half of the ink, and 40% in the half it leaves.
        let mut out = d.clone();
        let look = out.raster_effects.clone();
        let frame = (page, 1.0, vectorcraft_render::AntiAlias::Art);
        let images = super::effect_images_in_spots(&mut out, &art, &found, frame, &look, false, super::SpotJob::default()).unwrap();
        let mut amounts = vec![];
        images.walk(&mut |n| {
            let NodeKind::Image(im) = &n.kind else { return };
            // The image of the spot ink holds no ink amounts.
            amounts.extend(out.images[&im.key].cmyk().map(|inks| f32::from(inks.data[(20 * 40 + 30) * 4]) / 255.0));
        });
        assert_eq!(amounts.len(), 2, "{what}: the process colors and the plates");
        let printed = 1.0 - amounts.iter().map(|amount| 1.0 - amount).product::<f32>();
        assert!((printed - 0.7).abs() < 0.03, "{what}: {printed} from {amounts:?}");
    }
}

/// The plate of a swatch named like a process ink takes overprints only from art in that swatch. Another
/// object that overprints leaves it as it is.
#[test]
fn a_process_plate_overprints_only_with_art_in_its_own_swatch() {
    let mut d = document();
    let separate = BTreeSet::from(["Cyan".to_owned(), "Ink".to_owned()]);
    let cyan = || Paint::Solid { color: Color::cmyk(1.0, 0.0, 0.0, 0.0), swatch: Some("Cyan".into()), tint: 1.0 };
    let plates = |d: &Document, members: Vec<Node>| {
        let art = Node::group(NodeId(103), members.into_iter().map(Arc::new).collect());
        let found = Spots::for_plates(d, &art, Some(&separate)).unwrap();
        assert!(found.overprints() && found.process_plates.contains("Cyan"));
        found.overprinting_plates
    };
    let overprinting = |paint| {
        let mut n = square(paint);
        *n.appearance.items[0].overprint_mut() = true;
        n
    };
    assert!(plates(&d, vec![square(cyan()), overprinting(ink())]).is_empty());
    assert_eq!(plates(&d, vec![overprinting(cyan()), square(ink())]), BTreeSet::from(["Cyan".to_owned()]));

    // Beside art that knocks out, only the overprinting art is on the part of the plate that overprints.
    let art = Node::group(NodeId(103), vec![Arc::new(square(cyan())), Arc::new(overprinting(cyan()))]);
    let found = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
    let (plate, art) = found.overprinting_plate(&d, &art, "Cyan").expect("one square knocks out");
    let covers: Vec<bool> = art.children().unwrap().iter().map(|n| coverage_at(&plate, (**n).clone()) > 200).collect();
    assert_eq!(covers, [false, true]);
    assert!(found.overprinting_plate(&d, &overprinting(cyan()), "Cyan").is_none());

    // An instance gives its fill to the overprinting art of its symbol.
    d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(overprinting(ink())), dynamic: false }];
    let mut instance = Node::new(NodeId(102), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    instance.appearance.items.push(AppearanceItem::Fill(FillLayer::new(cyan())));
    assert_eq!(plates(&d, vec![instance.clone()]), BTreeSet::from(["Cyan".to_owned()]));
    // So does one of a symbol that shows it.
    let shown = Node::new(NodeId(104), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(shown), dynamic: false });
    let mut outer = instance.clone();
    outer.kind = NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY };
    assert_eq!(plates(&d, vec![outer.clone()]), BTreeSet::from(["Cyan".to_owned()]));
    // Art of the symbol that does not overprint gives none, also beside another object that does.
    d.symbols[0].art = Arc::new(square(ink()));
    for n in [instance, outer] {
        assert!(plates(&d, vec![n, overprinting(ink())]).is_empty());
    }
}

#[test]
fn override_patterns_discover_and_recolor_their_inks() {
    let mut d = document();
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(ink()))]));
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(square(Paint::solid(Color::WHITE))), dynamic: true });
    for stroke in [false, true] {
        let mut instance = Node::new(NodeId(101), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        instance.extras_mut().symbol_overrides.push(SymbolOverride {
            fill: (!stroke).then(pattern),
            stroke: stroke.then(pattern),
            ..Default::default()
        });
        let found = Spots::of(&d, &instance).expect("the override's pattern holds the only ink");
        assert!(found.inks().any(|name| name == "Ink"));
        let (plate, _) = found.plate(&d, &instance, "Ink");
        let (process, _) = found.process(&d, &instance);
        assert!(coverage_at(&plate, (*plate.patterns[0].art[0]).clone()) > 200);
        assert_eq!(coverage_at(&process, (*process.patterns[0].art[0]).clone()), 0);
        // A forbidden effect in the override's resource must reject the whole spot path.
        Arc::make_mut(&mut d.patterns[0].art[0]).appearance.effects.push(Effect {
            id: "blur.gaussian".into(),
            params: json!({"linear": true}),
            visible: true,
        });
        assert!(Spots::of(&d, &instance).is_none());
        Arc::make_mut(&mut d.patterns[0].art[0]).appearance.effects.clear();
    }
    // Processing a plain override must still discover the definition's ink.
    Arc::make_mut(&mut d.symbols[0].art).appearance.items[0] = AppearanceItem::Fill(FillLayer::new(ink()));
    let mut instance = Node::new(NodeId(102), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    instance.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(Paint::solid(Color::WHITE)), ..Default::default() });
    assert!(Spots::of(&d, &instance).is_some());
}

fn check_mask_resources(nested: bool, resource: &str) {
    let d = document();
    let mut mask = square(Paint::solid(Color::WHITE));
    match resource {
        "pattern" => mask.appearance.items[0] = AppearanceItem::Fill(FillLayer::new(pattern())),
        "brush" => {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::WHITE), 5.0);
            stroke.brush = Some("Scatter".into());
            mask.appearance.items.push(AppearanceItem::Stroke(stroke));
        }
        _ => mask.extras_mut().colorize = Some(Box::new(pattern())),
    }
    if nested {
        let mut outer = square(Paint::solid(Color::WHITE));
        outer.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        mask = outer;
    }
    let mut art = square(ink());
    assert!(Spots::of(&d, &art).is_some());
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(square(Paint::solid(Color::WHITE)), true)));
    assert!(Spots::of(&d, &art).is_some(), "a plain mask keeps the ink");
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    assert!(Spots::of(&d, &art).is_none(), "{nested} {resource}: unsafe masks fall back");
}

#[test]
fn brushed_masks_fall_back_to_process_colors() {
    check_mask_resources(false, "brush");
    check_mask_resources(true, "brush");
}

#[test]
fn nested_pattern_masks_fall_back_to_process_colors() {
    check_mask_resources(true, "pattern");
    check_mask_resources(false, "pattern");
    check_mask_resources(true, "colorize");
}

#[test]
fn only_blends_compatible_with_white_plate_replacement_keep_inks() {
    let d = document();
    for mode in BlendMode::ALL {
        let allowed = matches!(mode, BlendMode::Normal | BlendMode::Multiply | BlendMode::Darken | BlendMode::ColorBurn);
        for level in ["node", "fill", "override", "glow"] {
            let mut art = square(ink());
            match level {
                "node" => art.blend = mode,
                "fill" => {
                    let AppearanceItem::Fill(fill) = &mut art.appearance.items[0] else { panic!("a fill") };
                    fill.blend = mode;
                }
                "override" => {
                    art.kind = NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::IDENTITY };
                    art.extras_mut().symbol_overrides.push(SymbolOverride { blend: Some(mode), ..Default::default() });
                }
                _ => art.appearance.effects.push(Effect { id: "stylize.outerGlow".into(), params: json!({"mode": mode.label()}), visible: true }),
            }
            assert_eq!(Spots::of(&d, &art).is_some(), allowed, "{mode:?} {level}");
        }
    }
}

/// A mode that mixes inks or changes the ink below needs every ink of the art on a plate of its own,
/// also in a symbol the art shows.
#[test]
fn a_blend_that_changes_ink_needs_a_plate_for_every_ink() {
    let mut d = document();
    let gold = Paint::Solid { color: Color::rgb(0.7, 0.5, 0.2), swatch: Some("Gold".into()), tint: 1.0 };
    d.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: gold.clone(), global: true, spot: true });
    let mut above = square(gold);
    above.blend = BlendMode::Exclusion;
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(above), dynamic: false });
    let mark = Node::new(NodeId(101), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let art = Node::group(NodeId(102), vec![Arc::new(square(ink())), Arc::new(mark)]);
    let kept = |names: &[&str]| Spots::for_plates(&d, &art, Some(&names.iter().map(|n| (*n).to_string()).collect()));
    assert!(kept(&[]).is_none());
    assert!(kept(&["Ink"]).is_none(), "Gold prints as process");
    let found = kept(&["Gold", "Ink"]).unwrap();
    let modes = |(d, _): (Document, Node)| d.symbols.iter().find(|s| s.name == "Mark").unwrap().art.blend;
    assert_eq!(modes(found.plate(&d, &art, "Ink")), BlendMode::Normal);
    assert_eq!(modes(found.process(&d, &art)), BlendMode::Exclusion);
}

/// Art whose inks can't be told apart counts as spot art when only a definition it draws, or a
/// file placed in it, is painted in a spot ink that isn't converted.
#[test]
fn flattened_art_finds_the_spot_inks_of_what_it_draws() {
    let mut d = document();
    let all = BTreeSet::new();
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(Paint::solid(Color::WHITE)))]));
    let mut mixing = square(Paint::solid(Color::BLACK));
    mixing.blend = BlendMode::Screen;
    let art = Node::group(NodeId(107), vec![Arc::new(mixing), Arc::new(square(pattern()))]);
    assert!(matches!(FlattenedSpots::of(&d, &art, &all), FlattenedSpots::None), "a tile in process colors");
    Arc::make_mut(&mut d.patterns[0].art[0]).appearance.items[0] = AppearanceItem::Fill(FillLayer::new(ink()));
    assert!(matches!(FlattenedSpots::of(&d, &art, &all), FlattenedSpots::Mixed), "a tile in a spot ink");
    assert!(matches!(FlattenedSpots::of(&d, &art, &["Ink".to_owned()].into()), FlattenedSpots::None), "a converted ink");

    let dir = crate::tests_links::Folder::new("spots-of-placed-files");
    for (name, spot) in [("spot.vectorcraft", true), ("process.vectorcraft", false)] {
        let mut file = crate::tests_links::session();
        file.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": spot})).unwrap();
        file.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap();
        file.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        crate::tests_links::save(&mut file, &dir.file(name));
        let mut s = crate::tests_links::session();
        let id = crate::tests_links::place(&mut s, &dir.file(name));
        let host = &s.doc().unwrap().doc;
        let found = FlattenedSpots::of(host, host.node(id).unwrap(), &all);
        assert!(if spot { matches!(found, FlattenedSpots::Mixed) } else { matches!(found, FlattenedSpots::None) }, "{name}");
    }
}

/// Flattened art keeps as many spot inks as one color space of the files holds beside the four
/// process inks.
#[test]
fn flattened_art_keeps_as_many_inks_as_a_color_space_holds() {
    let mut d = document();
    for (count, keeps) in [(28, true), (29, false)] {
        let members = (0..count).map(|i| {
            let name = format!("Ink {i}");
            if d.swatch(&name).is_none() {
                d.swatches.push(vectorcraft_color::Swatch { name: name.clone(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
            }
            Arc::new(square(Paint::Solid { color: Color::BLACK, swatch: Some(name), tint: 1.0 }))
        });
        let art = Node::group(NodeId(107), members.collect());
        let found = FlattenedSpots::of(&d, &art, &BTreeSet::new());
        assert!(if keeps { matches!(found, FlattenedSpots::Kept(_)) } else { matches!(found, FlattenedSpots::Mixed) }, "{count} inks");
    }
}

/// The art of two placed files that define the same spot ink blends on one plate: two half-opaque
/// squares, the upper one multiplied, leave a quarter of the paper there.
#[test]
fn placed_files_that_define_the_same_ink_blend_on_one_plate() {
    let dir = crate::tests_links::Folder::new("one-ink-of-two-files");
    for (color, one_ink) in [("#cc0066", true), ("#0066cc", false)] {
        let mut s = crate::tests_links::session();
        let mut placed = vec![];
        for (name, color, side) in [("first", "#cc0066", 40), ("second", color, 30)] {
            let mut file = crate::tests_links::session();
            file.execute("swatch.new", &json!({"name": "Ink", "color": color, "spot": true})).unwrap();
            file.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": side, "height": side})).unwrap();
            file.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
            let path = dir.file(&format!("{name}-{one_ink}.vectorcraft"));
            crate::tests_links::save(&mut file, &path);
            let id = crate::tests_links::place(&mut s, &path);
            let NodeKind::PlacedDocument(p) = s.doc().unwrap().doc.node(id).unwrap().kind.clone() else { panic!("a placed document") };
            placed.push(*p);
        }
        let mut d = (*s.doc().unwrap().doc).clone();
        d.separate_placed_swatches();
        d.mount_placed_resources(placed);
        let names: Vec<String> = d.private_placed_swatches().iter().filter(|(_, w)| w.name == "Ink").map(|(key, _)| key.clone()).collect();
        assert_eq!(names.len(), 2, "each file's art names its own swatch");
        let mut art: Vec<Node> =
            names.iter().map(|name| square(Paint::Solid { color: Color::BLACK, swatch: Some(name.clone()), tint: 1.0 })).collect();
        art.iter_mut().for_each(|n| n.opacity = 0.5);
        art[1].blend = BlendMode::Multiply;
        let art = Node::group(NodeId(107), art.into_iter().map(Arc::new).collect());
        let FlattenedSpots::Kept(found) = FlattenedSpots::of(&d, &art, &BTreeSet::new()) else { panic!("{color}: art in spot inks alone") };
        let covers: Vec<u8> = found
            .inks()
            .map(|ink| {
                let (plate, art) = found.plate(&d, &art, ink);
                coverage_at(&plate, art)
            })
            .collect();
        let want: &[u8] = if one_ink { &[191] } else { &[128, 128] };
        assert!(covers.len() == want.len() && covers.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 2), "{color}: {covers:?}, not {want:?}");
        let (process, process_art) = found.process(&d, &art);
        assert_eq!(coverage_at(&process, process_art), 0, "{color}: no process ink");

        // A tint that overprints the first file's ink replaces it when it is the same ink.
        let tint = |name: &String, tint| square(Paint::Solid { color: Color::BLACK, swatch: Some(name.clone()), tint });
        let (solid, mut over) = (tint(&names[0], 1.0), tint(&names[1], 0.3));
        *over.appearance.items[0].overprint_mut() = true;
        let art = Node::group(NodeId(107), vec![Arc::new(solid), Arc::new(over)]);
        let found = FlattenedSpots::of(&d, &art, &BTreeSet::new()).overprinting(Some(DiscardWhite::of(&d)));
        let FlattenedSpots::Kept(found) = found else { panic!("{color}: art in spot inks alone") };
        let (_, plate) = found.plate(&d, &art, found.inks().next().unwrap());
        assert_eq!(plate.children().unwrap()[1].appearance.items[0].overprint(), !one_ink, "{color}: the tint over the first ink");
    }
}

/// The colors around the hue wheel between two colors are no mixes of their inks, so a gradient that
/// goes through them from a spot ink leaves it. A freeform gradient ignores the method, and a hard
/// edge between two colors goes through none.
#[test]
fn a_spot_gradient_around_the_hue_wheel_leaves_its_ink() {
    let d = document();
    let linked = GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(0.0, Color::rgb(0.8, 0.0, 0.4)) };
    let blue = GradientStop::new(1.0, Color::rgb(0.0, 0.2, 0.9));
    let clear = GradientStop { offset: 1.0, opacity: 0.0, ..linked.clone() };
    let art = |kind, method, last: &GradientStop| {
        let gradient = Gradient { method, ..Gradient::new(kind, vec![linked.clone(), last.clone()]) };
        square(Paint::Gradient(Box::new(GradientPaint::new(gradient))))
    };
    let (linear, hue) = (GradientKind::Linear, GradientMethod::HueClockwise);
    let all = BTreeSet::new();
    let mixed = art(linear, hue, &blue);
    assert!(matches!(FlattenedSpots::of(&d, &mixed, &all), FlattenedSpots::Mixed));
    assert!(Spots::of(&d, &mixed).is_none(), "raster effects");
    assert!(matches!(FlattenedSpots::of(&d, &mixed, &["Ink".to_owned()].into()), FlattenedSpots::None), "a converted ink");
    let edge = GradientStop { offset: 0.0, ..blue.clone() };
    for (kind, method, last) in
        [(linear, GradientMethod::Classic, &blue), (linear, hue, &clear), (linear, hue, &edge), (GradientKind::Freeform, hue, &blue)]
    {
        let art = art(kind, method, last);
        assert!(matches!(FlattenedSpots::of(&d, &art, &all), FlattenedSpots::Kept(_)), "{kind:?} {method:?}");
        assert!(Spots::of(&d, &art).is_some(), "{kind:?} {method:?}: raster effects");
    }
}

#[test]
fn a_hue_gradient_between_black_ink_tints_keeps_its_plate() {
    let mut d = document();
    d.swatch_mut("Ink").unwrap().paint = Paint::solid(Color::BLACK);
    let stop = |offset, color, tint| GradientStop { swatch: Some("Ink".into()), tint, ..GradientStop::new(offset, color) };
    let gradient = Gradient {
        method: GradientMethod::HueCounterclockwise,
        ..Gradient::new(GradientKind::Linear, vec![stop(0.0, Color::WHITE, 0.0), stop(1.0, Color::BLACK, 1.0)])
    };
    let art = square(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
    assert!(matches!(FlattenedSpots::of(&d, &art, &BTreeSet::new()), FlattenedSpots::Kept(_)));
    let (plate, plate_art) = Spots::of(&d, &art).unwrap().plate(&d, &art, "Ink");
    assert!((110..145).contains(&coverage_at(&plate, plate_art)));
}

/// An image that shows separated image `blob` over the whole document.
fn separated_image(d: &mut Document, blob: ImageBlob) -> Node {
    d.images.insert("Plates".into(), blob);
    let image =
        ImageObject { key: "Plates".into(), width: 1, height: 1, xf: Affine::scale(40.0), link: None, placement: Default::default(), pixels: None };
    Node::new(NodeId(108), NodeKind::Image(Box::new(image)))
}

fn plates(ink: u8) -> ImageBlob {
    let plate = |name: &str, cmyk, amount| InkPlate { name: name.into(), cmyk, data: vec![amount] };
    let plates = vec![
        plate("Cyan", [0.0; 4], 51),
        plate("Ink", [0.0, 1.0, 0.0, 0.0], ink),
        // It has no swatch, so it prints in black.
        plate("Unknown", [0.0, 0.0, 0.0, 1.0], 102),
    ];
    ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap()
}

/// The images of raster effects keep the spot plate of such an image on its ink, out of the process
/// colors. In an RGB document those hold ink amounts for a job that separates them, as the image's
/// process plates do, and stay RGB for any other.
#[test]
fn raster_effects_keep_the_spot_plates_of_separated_images() {
    let mut d = document();
    let image = separated_image(&mut d, plates(128));
    let separate = BTreeSet::from(["Ink".to_owned()]);
    for (job, mode) in [(None, ColorMode::Rgb), (Some(&separate), ColorMode::Cmyk)] {
        let found = Spots::for_plates(&d, &image, job).unwrap();
        assert_eq!(found.inks().collect::<Vec<_>>(), ["Ink"]);
        let (plate, plate_art) = found.plate(&d, &image, "Ink");
        assert!(coverage_at(&plate, plate_art).abs_diff(128) <= 2);
        let (process, process_art) = found.process(&d, &image);
        let NodeKind::Image(im) = &process_art.kind else { panic!("an image") };
        assert_eq!(process.image_blob(im).unwrap().cmyk().unwrap().data, [51, 0, 0, 102]);
        assert_eq!((process.color_mode, found.holds_inks()), (mode, mode == ColorMode::Cmyk));
    }
    let blank = separated_image(&mut d, plates(0));
    assert!(Spots::of(&d, &blank).is_none(), "a plate without ink");
}

/// The images of raster effects show an image whose spot plates can't be read in its composite colors,
/// beside art in their ink.
#[test]
fn raster_effects_show_an_image_with_damaged_spot_plates_in_its_composite_colors() {
    let mut d = document();
    // The file holds the composite first, then the plates of Cyan, Ink and Unknown.
    let damaged = vectorcraft_testkit::tiff::with_damaged_strips(&plates(128).bytes, &[2]);
    let image = separated_image(&mut d, ImageBlob::new("image/tiff", damaged));
    assert!(Spots::of(&d, &image).is_none());
    let art = Node::group(NodeId(110), vec![Arc::new(square(ink())), Arc::new(image.clone())]);
    let found = Spots::of(&d, &art).unwrap();
    let (_, process) = found.process(&d, &art);
    assert_eq!(*process.children().unwrap()[1], image);
    let (plate, plate_art) = found.plate(&d, &art, "Ink");
    assert_eq!(coverage_at(&plate, (*plate_art.children().unwrap()[1]).clone()), 0, "no ink on the plate");
}

/// Whether each image in `art` is colored in an ink, and its center pixel.
fn raster_image_pixels(d: &Document, art: &Node) -> Vec<(bool, [u8; 4])> {
    let mut found = vec![];
    art.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            let (width, height, pixels) = d.image_blob(im).unwrap().rgba().unwrap();
            let center = (height / 2 * width + width / 2) as usize;
            found.push((n.extras().colorize.is_some(), pixels.as_chunks::<4>().0[center]));
        }
    });
    found
}

/// An opacity mask masks by the brightness of its art, so a raster effect in it makes one image of the
/// composite colors of such an image, also in a symbol that the page shows with the spot plate.
#[test]
fn raster_effects_in_an_opacity_mask_show_images_in_their_composite_colors() {
    let instance = |id: u64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Shown".into(), xf: Affine::IDENTITY });
    let masked = |id: u64, mask: Node| {
        let mut n = Node { id: NodeId(id), ..square(Paint::solid(Color::BLACK)) };
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        n
    };
    let images = |d: &Document, n: &Node| {
        let art: &Node = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => &d.symbols.iter().find(|s| s.name == *symbol).unwrap().art,
            _ => n,
        };
        raster_image_pixels(d, art)
    };
    let flattened = |blob: ImageBlob| {
        let mut d = document();
        let mut art = separated_image(&mut d, blob);
        art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        d.symbols.push(Symbol { name: "Shown".into(), art: Arc::new(Node { id: NodeId(121), ..art.clone() }), dynamic: false });
        let layer = d.layers[0].id;
        for n in [masked(122, art), masked(123, instance(124)), instance(125)] {
            d.insert(Some(layer), 0, n).unwrap();
        }
        let flat = super::flatten_raster_effects(&d).unwrap();
        let in_masks = [122, 123].map(|id| images(&flat, &flat.node(NodeId(id)).unwrap().extras().mask.as_ref().unwrap().art));
        (in_masks, images(&flat, flat.node(NodeId(125)).unwrap()))
    };
    let separated = plates(128);
    let composite = ImageBlob::cmyk_tiff(&separated.separated().unwrap().composite()).unwrap();
    let (in_masks, shown) = flattened(separated);
    let [direct, in_symbol] = &in_masks;
    assert!(matches!((&direct[..], &in_symbol[..]), ([(false, _)], [(false, _)])), "one image in each mask: {in_masks:?}");
    assert_eq!(in_masks, flattened(composite).0);
    assert_eq!(shown.iter().filter(|(inked, _)| *inked).count(), 1, "the page shows the spot plate: {shown:?}");
}

/// The page keeps the spot plate of a placed file's blurred image, while an opacity mask gets
/// the same pixels as it would from the image's composite.
#[test]
fn raster_effects_in_a_masks_placed_file_show_the_composite_colors() {
    let flattened = |key: &str, bytes: u8, blob: ImageBlob| {
        let mut file = document();
        let mut image = separated_image(&mut file, blob);
        image.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        let (mut d, placed) = super::tests::placing(key, bytes, file, vec![image]);
        assert_eq!(d.images.len(), 1, "the image with the plates is in the file alone");
        let id = d.alloc_id();
        let masked = Node { id, ..square(Paint::solid(Color::BLACK)) }.with_mask(Some(Box::new(OpacityMask::new(placed, true))));
        d.insert(Some(d.layers[0].id), 0, masked).unwrap();

        let flat = super::flatten_raster_effects(&d).unwrap();
        let mask = flat.node(id).unwrap().extras().mask.as_ref().unwrap();
        let NodeKind::PlacedDocument(p) = &mask.art.kind else { panic!("a placed file in the mask") };
        let pixels = |key: &str| raster_image_pixels(&flat, &flat.placed_art_of(key).unwrap());
        (pixels(&p.key), pixels(key))
    };
    let separated = plates(128);
    let composite = ImageBlob::cmyk_tiff(&separated.separated().unwrap().composite()).unwrap();
    let (masked, shown) = flattened("masked-separated-file", 67, separated);
    assert!(matches!(&masked[..], [(false, _)]), "one composite image in the mask: {masked:?}");
    assert_eq!(masked, flattened("masked-composite-file", 68, composite).0);
    assert_eq!(shown.iter().filter(|(inked, _)| *inked).count(), 1, "the page shows the spot plate: {shown:?}");
}

/// A PDF file holds the image of the composite colors for an opacity mask that shows a symbol, beside the
/// images of the process plates and the spot plate that the page shows.
#[test]
fn a_pdf_holds_an_image_of_its_own_for_an_opacity_mask() {
    let mut d = document();
    let mut art = separated_image(&mut d, plates(128));
    art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
    d.symbols.push(Symbol { name: "Shown".into(), art: Arc::new(art), dynamic: false });
    let instance = |id: u64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Shown".into(), xf: Affine::IDENTITY });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance(125)).unwrap();
    let images = |d: &Document| {
        let pdf = super::export_pdf(d, &Default::default()).unwrap();
        String::from_utf8_lossy(&pdf).matches("/Subtype/Image").count()
    };
    let on_page = images(&d);
    let mask = OpacityMask::new(instance(124), true);
    let masked = Node { id: NodeId(122), ..square(Paint::solid(Color::BLACK)) }.with_mask(Some(Box::new(mask)));
    d.insert(Some(layer), 0, masked).unwrap();
    let with_mask = images(&d);
    assert!(with_mask > on_page, "{with_mask} images with the mask, {on_page} on the page alone");
}

/// The paint that stands in for the tiles of a pattern, where a file can't hold them, stays that of the
/// pattern's art when a raster effect makes an image of it.
#[test]
fn a_pattern_whose_art_has_a_raster_effect_keeps_the_paint_that_stands_in_for_it() {
    let mut d = document();
    let mut blurred = square(ink());
    blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(blurred)]));
    d.patterns.push(PatternDef::new("Plain", vec![Arc::new(square(ink()))]));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node { id: NodeId(111), ..square(pattern()) }).unwrap();

    let flat = super::flatten_raster_effects(&d).unwrap();
    let tile = flat.pattern("Tile").unwrap();
    let mut images = 0;
    tile.art[0].walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert!(images > 0, "the art is an image");
    assert_eq!(tile.stand_in_paint(false, &|_| false).unwrap().paint, ink());
    assert_eq!(flat.pattern("Plain"), d.pattern("Plain"), "the art has no raster effect");
}

/// The spot ink of the paint that stands in for a pattern's tiles is found where the art has no such ink,
/// and is on its plate, out of the process colors. The first stop of a gradient keeps its ink there, also
/// where the hues up to the next stop mix it.
#[test]
fn the_ink_that_stands_in_for_a_pattern_is_on_its_plate() {
    let mut d = document();
    let first = GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(0.0, Color::rgb(0.8, 0.0, 0.4)) };
    let stops = vec![first, GradientStop::new(1.0, Color::rgb(0.0, 0.2, 0.9))];
    let hues = Gradient { method: GradientMethod::HueClockwise, ..Gradient::new(GradientKind::Linear, stops) };
    let hues = Paint::Gradient(Box::new(GradientPaint::new(hues)));
    assert!(Spots::of(&d, &square(hues.clone())).is_none(), "drawn whole, the gradient mixes the ink");
    let painted = square(pattern());
    let brightness = |d: &Document| {
        let paint = d.pattern("Tile").unwrap().stand_in_paint(false, &|_| false).unwrap().paint;
        let Paint::Solid { color, swatch: None, .. } = paint else { panic!("a color without a swatch: {paint:?}") };
        let [r, g, b] = color.to_rgb();
        (r + g + b) / 3.0
    };
    for (case, paint) in [("a solid paint", ink()), ("a gradient", hues)] {
        let mut tile = PatternDef::new("Tile", vec![Arc::new(square(paint))]);
        tile.stand_in_art = tile.art_to_stand_in(&|_| false);
        tile.art = vec![Arc::new(square(Paint::solid(Color::WHITE)))];
        d.patterns = vec![tile];
        let found = Spots::of(&d, &painted).unwrap_or_else(|| panic!("{case}: the pattern shows the ink"));
        let (plate, _) = found.plate(&d, &painted, "Ink");
        let (process, _) = found.process(&d, &painted);
        let (plate, process) = (brightness(&plate), brightness(&process));
        assert!(plate < 0.01 && process > 0.99, "{case}: {plate} {process}");
    }
}

/// Flattening keeps the spot plate of an image on its ink, out of the process inks.
#[test]
fn flattened_images_keep_their_spot_plates() {
    let mut d = document();
    let all = BTreeSet::new();
    let art = separated_image(&mut d, plates(128));
    let FlattenedSpots::Kept(found) = FlattenedSpots::of(&d, &art, &all) else { panic!("the plate's ink is kept") };
    assert_eq!(found.inks().collect::<Vec<_>>(), ["Ink"]);
    let (plate, plate_art) = found.plate(&d, &art, "Ink");
    assert!(coverage_at(&plate, plate_art).abs_diff(128) <= 2);
    let (process, process_art) = found.process(&d, &art);
    let NodeKind::Image(im) = &process_art.kind else { panic!("an image") };
    assert_eq!(process.image_blob(im).unwrap().cmyk().unwrap().data, [51, 0, 0, 102]);

    assert!(matches!(FlattenedSpots::of(&d, &art, &["Ink".to_owned()].into()), FlattenedSpots::None), "a converted ink");
    let mut screen = art.clone();
    screen.blend = BlendMode::Screen;
    assert!(matches!(FlattenedSpots::of(&d, &screen, &all), FlattenedSpots::Mixed), "Screen mixes the inks");
    // An ink that is converted prints in the color of its swatch.
    let color = Color::cmyk(0.0, 0.0, 0.6, 0.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Unknown".into(), paint: Paint::solid(color), global: true, spot: true });
    let FlattenedSpots::Kept(found) = FlattenedSpots::of(&d, &art, &["Unknown".to_owned()].into()) else { panic!("Ink is kept") };
    let (process, process_art) = found.process(&d, &art);
    let NodeKind::Image(im) = &process_art.kind else { panic!("an image") };
    assert_eq!(process.image_blob(im).unwrap().cmyk().unwrap().data, [51, 0, 61, 0]);

    d.swatches.pop();
    let blank = separated_image(&mut d, plates(0));
    assert!(matches!(FlattenedSpots::of(&d, &blank, &all), FlattenedSpots::None), "a plate without ink");
}

#[test]
fn the_process_art_of_a_separated_image_keeps_its_cmyk_profile() {
    let mut d = document();
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Image CMYK");
    let source = plates(128).separated().unwrap();
    let inks = BTreeSet::from(["Ink".to_owned()]);
    // Without an equivalent recorded in the profile of the image, the black of the plate is converted to it.
    let cms = vectorcraft_color::cms::active();
    let black = cms.inks_in(&cms.with_cmyk_icc(&icc).unwrap(), &Color::cmyk(0.0, 0.0, 0.0, 1.0), cms.settings().intent);
    for (amount, equivalent) in [(0, None), (102, Some([0.0, 0.0, 0.0, 0.5])), (102, None)] {
        let mut plates = source.plates.clone();
        plates.iter_mut().find(|p| p.name == "Unknown").unwrap().data[0] = amount;
        let equivalents = equivalent.map(|inks| ("Unknown".to_owned(), inks)).into_iter().collect();
        let image = Separated::new(1, 1, plates).unwrap().with_psd_equivalents(equivalents);
        let blob = ImageBlob::psd_separated_tiff(&image, None, None, Some(&icc)).unwrap();
        let art = separated_image(&mut d, blob);
        let found = Spots::for_plates(&d, &art, Some(&inks)).unwrap();
        let (process, art) = found.process(&d, &art);
        let NodeKind::Image(im) = &art.kind else { panic!("an image") };
        let blob = process.image_blob(im).unwrap();
        assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(icc.as_slice()));
        let mut printed = Separated::new(1, 1, vec![source.plates[0].clone()]).unwrap().composite().data;
        for (printed, ink) in printed.iter_mut().zip(equivalent.unwrap_or(black)) {
            let clear = (1.0 - f32::from(*printed) / 255.0) * (1.0 - f32::from(amount) / 255.0 * ink.clamp(0.0, 1.0));
            *printed = ((1.0 - clear) * 255.0).round() as u8;
        }
        let shown = blob.cmyk().unwrap().data;
        assert_eq!(shown.len(), 4);
        assert_eq!(printed.len(), 4);
        assert!(shown.iter().zip(&printed).all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} for {printed:?}");
    }
}

#[test]
fn an_image_without_the_requested_ink_is_whitened_without_replacing_the_cached_plates() {
    let mut d = document();
    let mut art = separated_image(&mut d, plates(128));
    let other = plates(64);
    let cached = other.separated().unwrap();
    let found = Spots { inks: vec!["Absent".into()], image_plates: true, ..Default::default() };
    let (_, process_art) = found.process(&d, &art);
    assert_eq!(process_art, art);
    assert!(Arc::ptr_eq(&cached, &other.separated().unwrap()));

    let mut images = BTreeMap::new();
    uncolor(&d, &mut art, Some("Absent"), &mut images);
    let NodeKind::Image(im) = &art.kind else { panic!("an image") };
    assert_eq!(images[&im.key].rgba(), Some((1, 1, vec![255; 4])));
    assert!(Arc::ptr_eq(&cached, &other.separated().unwrap()));
}

/// An image whose spot plates can't be read prints its composite colors, in process inks.
#[test]
fn an_image_with_damaged_spot_plates_goes_into_process_inks() {
    use tiff::{decoder::Decoder, tags::Tag};
    let blob = plates(128);
    let mut decoder = Decoder::new(std::io::Cursor::new(blob.bytes.as_slice())).unwrap();
    decoder.next_image().unwrap();
    let [offset, length] = [Tag::StripOffsets, Tag::StripByteCounts].map(|tag| decoder.get_tag_u64_vec(tag).unwrap()[0] as usize);
    let mut bytes = (*blob.bytes).clone();
    bytes[offset..offset + length].fill(0);
    let mut d = document();
    let art = separated_image(&mut d, ImageBlob::new("image/tiff", bytes));
    assert!(matches!(FlattenedSpots::of(&d, &art, &BTreeSet::new()), FlattenedSpots::Mixed));
    // Art in another ink keeps it when the ink of the damaged plate is converted.
    d.swatches.push(vectorcraft_color::Swatch { name: "Other".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let other = square(Paint::Solid { color: Color::BLACK, swatch: Some("Other".into()), tint: 1.0 });
    let both = Node::group(NodeId(111), vec![Arc::new(other), Arc::new(art)]);
    assert!(matches!(FlattenedSpots::of(&d, &both, &["Ink".to_owned()].into()), FlattenedSpots::Kept(_)));
}

/// The art of a symbol that flows with text is on the plate of its own ink.
#[test]
fn symbols_in_text_keep_their_ink() {
    let mut d = document();
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(square(ink())), dynamic: false });
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    text.runs = vec![TextRun::inline(InlineArt::new("Mark"), CharStyle::default())];
    let art = Node::new(NodeId(109), NodeKind::Text(Box::new(text)));
    let found = Spots::of(&d, &art).expect("the symbol's ink");
    let (plate, _) = found.plate(&d, &art, "Ink");
    assert!(coverage_at(&plate, (*plate.symbols[0].art).clone()) > 240);
    let (process, _) = found.process(&d, &art);
    assert_eq!(coverage_at(&process, (*process.symbols[0].art).clone()), 0);
    // Recoloring the symbol would change an opacity mask that shows it.
    let mut masked = square(ink());
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    assert!(Spots::of(&d, &masked).is_none());
}

/// A live blend of `keys` with one step, which copies what it cannot interpolate from the second key.
fn one_step(keys: [Node; 2]) -> Node {
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
    Node::new(NodeId(120), NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Box::new(spec) })
}

/// The step between hidden keys or guides draws their symbols and patterns, which are on the plate of
/// their ink and leave the process colors empty.
#[test]
fn a_blend_step_keeps_the_ink_that_only_its_undrawn_keys_show() {
    let mut d = document();
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(square(ink())), dynamic: false });
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(ink()))]));
    let hidden = |mut n: Node| {
        n.visible = false;
        n
    };
    let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let guide = || {
        let mut n = square(pattern());
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("a path") };
        *guide = true;
        n
    };
    let grouped = |id| Node::group(NodeId(id), vec![Arc::new(hidden(instance(id + 1)))]);
    for (what, keys) in [
        ("hidden instances", [101, 102].map(|id| hidden(instance(id)))),
        ("hidden pattern fills", [hidden(square(pattern())), hidden(square(pattern()))]),
        ("hidden members of groups", [grouped(103), grouped(105)]),
        ("guides", [guide(), guide()]),
    ] {
        let art = one_step(keys);
        let found = Spots::of(&d, &art).unwrap_or_else(|| panic!("{what}: the ink of the step"));
        let (plate, plate_art) = found.plate(&d, &art, "Ink");
        assert!(coverage_at(&plate, plate_art) > 240, "{what}: the plate of the ink");
        let (process, process_art) = found.process(&d, &art);
        assert_eq!(coverage_at(&process, process_art), 0, "{what}: the process colors");
    }
}

/// A hidden key whose blending mode mixes the inks leaves them in process colors only when a step copies
/// that key.
#[test]
fn a_hidden_blend_key_counts_only_when_a_step_copies_it() {
    let d = document();
    let mixing = || {
        let mut n = square(ink());
        (n.blend, n.visible) = (BlendMode::Screen, false);
        n
    };
    let keeps = |keys: [Node; 2]| {
        let art = one_step(keys);
        [Spots::of(&d, &art).is_some(), matches!(FlattenedSpots::of(&d, &art, &BTreeSet::new()), FlattenedSpots::Kept(_))]
    };
    assert_eq!(keeps([mixing(), square(ink())]), [true, true], "the step copies the visible key");
    assert_eq!(keeps([square(ink()), mixing()]), [false, false], "the step copies the hidden key");
}

fn pixels(rgba: [u8; 4]) -> ImageBlob {
    let img = craft_image_codecs::Image::from_raw(1, 1, ChannelLayout::Rgba, SampleType::U8, rgba.to_vec()).unwrap();
    ImageBlob::png(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap())
}

#[test]
fn inactive_image_colorization_does_not_put_preview_pixels_on_a_plate() {
    for carried in [false, true] {
        for paint in [ink(), pattern()] {
            let mut d = document();
            let mut blob = pixels([200, 60, 60, 128]);
            blob.proxy = Some(blob.bytes.clone());
            let mut image = Node::new(
                NodeId(103),
                NodeKind::Image(Box::new(ImageObject {
                    key: "Preview".into(),
                    width: 1,
                    height: 1,
                    xf: Affine::scale(40.0),
                    link: None,
                    placement: Default::default(),
                    pixels: carried.then(|| Arc::new(blob.clone())),
                })),
            );
            if !carried {
                d.images.insert("Preview".into(), blob);
            }
            image.extras_mut().colorize = Some(Box::new(paint));
            let art = Node::group(NodeId(104), vec![Arc::new(square(ink())), Arc::new(image.clone())]);
            let spots = Spots::of(&d, &art).unwrap();
            let (_, process) = spots.process(&d, &art);
            assert!(process.children().unwrap()[1].extras().colorize.is_some());
            assert!(coverage_at(&d, image) > 0, "the original preview is still colored");
            let (plate, art) = spots.plate(&d, &art, "Ink");
            let image = &art.children().unwrap()[1];
            assert!(image.extras().colorize.is_none(), "the inactive paint is removed");
            let NodeKind::Image(im) = &image.kind else { panic!("an image") };
            let (_, _, rgba) = plate.image_blob(im).unwrap().rgba().unwrap();
            assert_eq!(rgba[3], 128, "whitening keeps alpha");
            assert_eq!(rgba[..3], [255; 3]);
            let cover = coverage_at(&plate, art);
            assert!(cover > 100 && cover < 150, "the preview only knocks out ink: {cover}");
        }
    }
}

#[test]
fn image_whitening_keeps_active_colorization_and_handles_unchanged_or_bad_pixels() {
    let mut d = document();
    let mut gray = pixels([0, 0, 0, 255]);
    // An embedded image accepts colorization even when encoded with RGB channels.
    gray.proxy = None;
    d.images.insert("Active".into(), gray);
    d.images.insert("Colored".into(), pixels([200, 60, 60, 128]));
    d.images.insert("White".into(), pixels([255; 4]));
    d.images.insert("Bad".into(), ImageBlob::png(vec![0]));
    for key in ["Active", "Colored", "White", "Bad", "Missing"] {
        let mut n = Node::new(
            NodeId(105),
            NodeKind::Image(Box::new(ImageObject {
                key: key.into(),
                width: 1,
                height: 1,
                xf: Affine::scale(40.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        if key == "Active" {
            n.extras_mut().colorize = Some(Box::new(ink()));
        }
        let art = Node::group(NodeId(106), vec![Arc::new(square(ink())), Arc::new(n.clone()), Arc::new(n)]);
        let found = Spots::of(&d, &art).unwrap();
        let (plate, art) = found.plate(&d, &art, "Ink");
        if key == "Active" {
            assert!(art.children().unwrap()[1].extras().colorize.is_some());
            assert!(coverage_at(&plate, art) > 240, "active colorization keeps its ink");
        } else if key == "Colored" {
            let NodeKind::Image(first) = &art.children().unwrap()[1].kind else { panic!("an image") };
            let NodeKind::Image(second) = &art.children().unwrap()[2].kind else { panic!("an image") };
            assert_eq!(first.key, second.key, "repeated pixels share their white image");
            assert_eq!(plate.images.len(), d.images.len() + 1);
            let (_, _, rgba) = plate.image_blob(first).unwrap().rgba().unwrap();
            assert_eq!(rgba, [255, 255, 255, 128]);
        } else {
            let NodeKind::Image(im) = &art.children().unwrap()[1].kind else { panic!("an image") };
            assert_eq!(im.key, key, "unchanged or unreadable pixels keep their key");
            assert_eq!(plate.images.len(), d.images.len(), "no unusable cache entry");
        }
    }
}
