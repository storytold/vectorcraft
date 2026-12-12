use super::*;
use craft_geom::{Affine, Rect};
use vectorcraft_doc::{Appearance, FillLayer, ImageObject, NodeId, PatternDef, StrokeLayer, Symbol, SymbolOverride};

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
