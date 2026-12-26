use super::*;
use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_doc::{CharStyle, FillLayer, ImageObject, NodeId, PatternDef, StrokeLayer, Symbol, SymbolOverride, TextKind, TextObject};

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

/// Whether the fill of the art that instance `n` of `d` shows overprints.
fn shown_overprint(d: &Document, n: &Node) -> bool {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { panic!("an instance") };
    let art = vectorcraft_doc::symbol_overrides::instance_art(&d.symbol(symbol).unwrap().art, n);
    let AppearanceItem::Fill(fill) = &art.appearance.items[0] else { panic!("a fill") };
    fill.overprint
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
        (black.clone(), ink(), Some(0.5), [false, false]),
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
