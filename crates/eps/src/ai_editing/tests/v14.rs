//! The editing data in the form of version 14 files ([`AiVersion::V14`]), read back by the reader.

use super::*;

fn opts_14() -> AiEditingOptions {
    AiEditingOptions { version: AiVersion::V14, ..opts() }
}

/// `doc` written in the form of `version`: the program with LF line ends, the document read back
/// from the private data alone, and what was left out.
pub(super) fn written_as(doc: &Document, version: AiVersion) -> (String, Document, Vec<String>) {
    let (p, warnings) = private_data(doc, &AiEditingOptions { version, ..opts() }).unwrap();
    let program = String::from_utf8_lossy(&crate::decode_ai_private(p.data.as_slice()).unwrap()).replace("\r\n", "\n");
    (program, crate::ai_alone(&p.data).unwrap().0, warnings)
}

/// [`written_as`] version 14.
fn written(doc: &Document) -> (String, Document, Vec<String>) {
    written_as(doc, AiVersion::V14)
}

/// Does `nodes` hold an object that `is` names, groups' members included?
pub(super) fn any(nodes: &[Arc<Node>], is: &dyn Fn(&Node) -> bool) -> bool {
    nodes.iter().any(|n| is(n) || n.children().is_some_and(|c| any(c, is)))
}

/// The artboards come back in place with their marks and pixel aspect ratios, on the active one;
/// the version 14 form holds no names, which a warning says only when one is lost.
#[test]
fn artboards_are_crop_areas_and_read_back() {
    let mut doc = Document::new(200.0, 100.0);
    let mut second = doc.artboards[0].clone();
    (second.id, second.name, second.rect) = (2, "Artboard 2".into(), Rect::new(250.25, -20.5, 450.75, 90.0));
    (second.show_center_mark, second.show_video_safe_areas, second.video_ruler_pixel_aspect_ratio) = (true, true, 1.2);
    doc.artboards.push(second);
    doc.artboards[0].show_cross_hairs = true;
    doc.opened_artboard = Some(2);
    let (_, back, warnings) = written(&doc);
    assert!(!warnings.iter().any(|w| w == ARTBOARD_NAMES_14), "{warnings:?}");
    assert_eq!(back.artboards.len(), 2);
    for (got, want) in back.artboards.iter().zip(&doc.artboards) {
        assert_eq!(got.name, want.name);
        assert!((got.rect.origin() - want.rect.origin()).hypot() < 1e-3 && (got.rect.size() - want.rect.size()).to_vec2().hypot() < 1e-3, "{got:?}");
        let marks = |a: &Artboard| (a.show_center_mark, a.show_cross_hairs, a.show_video_safe_areas);
        assert_eq!(marks(got), marks(want));
        assert!((got.video_ruler_pixel_aspect_ratio - want.video_ruler_pixel_aspect_ratio).abs() < 1e-6);
    }
    let active = back.opened_artboard.and_then(|id| back.artboards.iter().position(|a| a.id == id));
    assert_eq!(active, Some(1));
    // Beside the document a file carries, the copy names the active artboard too.
    let data = private_data(&doc, &opts_14()).unwrap().0.data;
    assert_eq!(crate::ai_opened_artboard(&data, &doc), Some(2));

    doc.artboards[0].name = "Cover".into();
    assert!(written(&doc).2.iter().any(|w| w == ARTBOARD_NAMES_14));
}

/// Artboards too far apart for the canvas are refused, the older versions having no large canvas,
/// and so are more of them than they hold. The error names the version asked for.
#[test]
fn artboards_an_older_version_cannot_hold_are_refused() {
    let refused = |doc: &Document, version| private_data(doc, &AiEditingOptions { version, ..opts() }).unwrap_err();
    let limit = |n: u32| format!("version {n} files hold at most 100 artboards, together within 16,381 pt by 16,381 pt");
    let mut many = Document::new(10.0, 10.0);
    while many.artboards.len() < 100 {
        let mut board = many.artboards[0].clone();
        board.id = many.artboards.len() as u32 + 1;
        many.artboards.push(board);
    }
    assert!(private_data(&many, &opts_14()).is_ok());
    many.artboards.push(many.artboards[0].clone());
    assert_eq!(refused(&many, AiVersion::V14), limit(14));
    let doc = Document::new(20_000.0, 100.0);
    assert!(private_data(&doc, &opts()).is_ok());
    assert_eq!(refused(&doc, AiVersion::V14), limit(14));
    assert_eq!(refused(&doc, AiVersion::V16), limit(16));
}

/// Type, symbols and blends stay live, written without the parts newer versions added.
#[test]
fn type_symbols_and_blends_stay_live() {
    let live = |doc: Document, is: &dyn Fn(&Node) -> bool| {
        let (program, back, _) = written(&doc);
        assert!(any(&back.layers, is), "{program}");
        for newer in ["%AI17_", "%AI24_", "%AI26_", "%AI28_", "/TextAntialiasing", "0 Ae\n", "(ArtboardArray)"] {
            assert!(!program.contains(newer), "{newer}");
        }
    };
    live(typed(), &|n| matches!(n.kind, NodeKind::Text(_)));
    live(type_with_appearances(), &|n| matches!(n.kind, NodeKind::Text(_)));
    live(symbols_document(), &|n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
    live(blend_doc(), &|n| matches!(n.kind, NodeKind::Blend { .. }));
}

/// Type with a gradient fill of its own stays type; type with a gradient stroke, which this form
/// writes as its filled outline, is written as its outlines.
#[test]
fn type_with_a_gradient_fill_stays_type_and_with_a_gradient_stroke_does_not() {
    for (item, typed) in [(graded_fill(sunset()), true), (graded_stroke(sunset(), 2.0), false)] {
        let mut doc = one_swatch_document(200.0, 100.0);
        let mut n = label(&mut doc, 20.0, 60.0, "Graded");
        n.appearance = Appearance { items: vec![item], ..Appearance::default() }.into();
        put(&mut doc, n);
        let (program, back, warnings) = written(&doc);
        assert_eq!(any(&back.layers, &|n| matches!(n.kind, NodeKind::Text(_))), typed, "{program}");
        assert_eq!(warnings.iter().any(|w| w == writer::TYPE), !typed, "{warnings:?}");
    }
}

/// Type with a pattern fill or a pattern stroke of its own stays type in this form too, with the
/// pattern where it was.
#[test]
fn type_with_a_pattern_fill_or_stroke_of_its_own_stays_type() {
    let at = Affine::translate((3.0, 4.0));
    let dots = || patterned("Dots", at);
    for item in [AppearanceItem::Fill(FillLayer::new(dots())), AppearanceItem::Stroke(StrokeLayer::new(dots(), 2.0))] {
        let mut doc = tiled_document(200.0, 100.0, &["Dots"]);
        let mut n = label(&mut doc, 20.0, 60.0, "Dotted");
        n.appearance = Appearance { items: vec![item], ..Appearance::default() }.into();
        put(&mut doc, n.clone());
        let (program, back, warnings) = written(&doc);
        assert!(!warnings.iter().any(|w| w == writer::TYPE), "{warnings:?}: {program}");
        let [got] = back.layers[0].children().unwrap().as_slice() else { panic!("{program}") };
        assert_type_appearance(got, &n, "version 14");
    }
}

/// Type with a Calligraphic brush on a stroke of its own stays type in this form too, and its brush
/// comes back at its settings.
#[test]
fn type_with_a_calligraphic_brush_stays_type() {
    let mut doc = one_swatch_document(200.0, 100.0);
    vectorcraft_brush::store(&mut doc, &nibs());
    let mut n = label(&mut doc, 20.0, 60.0, "Brushed");
    n.appearance = Appearance { items: vec![AppearanceItem::Stroke(brush_line("Nib", 1.0))], ..Appearance::default() }.into();
    put(&mut doc, n.clone());
    let (program, back, warnings) = written(&doc);
    assert!(!warnings.iter().any(|w| w == writer::TYPE), "{warnings:?}: {program}");
    let [got] = back.layers[0].children().unwrap().as_slice() else { panic!("{program}") };
    assert_type_appearance(got, &n, "version 14");
    assert_eq!(vectorcraft_brush::library(&back), nibs());
}

/// Type with a Warp on the whole object, or on a fill and a stroke of its own, stays type with its
/// Warps in this form too.
#[test]
fn type_with_a_warp_stays_type() {
    let arc = || fx("warp.arc", serde_json::json!({"bend": 40.0}));
    let rows = sky_over_type().items.into_iter().map(|i| with_effect(i, arc())).collect();
    for (what, items, effects) in [("on the object", vec![], vec![arc()]), ("on each row", rows, vec![])] {
        let mut doc = one_swatch_document(200.0, 100.0);
        let mut n = label(&mut doc, 50.0, 60.0, "Bent");
        n.appearance = Appearance { items, effects, ..Appearance::default() }.into();
        put(&mut doc, n.clone());
        let (program, back, warnings) = written(&doc);
        assert!(!warnings.iter().any(|w| w == writer::TYPE), "{what}: {warnings:?}: {program}");
        let [got] = back.layers[0].children().unwrap().as_slice() else { panic!("{what}: {program}") };
        assert!(matches!(got.kind, NodeKind::Text(_)), "{what}: {got:?}");
        assert_type_appearance(got, &n, what);
    }
}

/// Type with an Art brush, which this form leaves out, is written as its outlines and the brush's art.
#[test]
fn type_with_an_art_brush_is_written_as_its_outlines() {
    let mut doc = one_swatch_document(200.0, 100.0);
    vectorcraft_brush::store(&mut doc, &brush_library());
    let mut n = label(&mut doc, 20.0, 60.0, "Brushed");
    n.appearance = Appearance { items: vec![AppearanceItem::Stroke(brush_line("Ribbon", 1.0))], ..Appearance::default() }.into();
    put(&mut doc, n);
    let (program, back, warnings) = written(&doc);
    assert!(warnings.iter().any(|w| w == writer::TYPE), "{warnings:?}: {program}");
    assert!(!any(&back.layers, &|n| matches!(n.kind, NodeKind::Text(_))), "{program}");
    assert!(any(&back.layers, &|n| !n.appearance.fill_paint().is_none()), "{program}");
}

/// Version 14 data is older than dashes aligned to corners: type with them is written as its outlines,
/// with a warning.
#[test]
fn type_with_dashes_aligned_to_corners_is_written_as_its_outlines() {
    let mut doc = one_swatch_document(200.0, 100.0);
    let mut n = label(&mut doc, 20.0, 60.0, "Dashed");
    n.appearance = Appearance { items: vec![AppearanceItem::Stroke(corner_dashes(1.5, &[3.0, 2.0]))], ..Appearance::default() }.into();
    put(&mut doc, n);
    let (program, back, warnings) = written(&doc);
    assert!(warnings.iter().any(|w| w == writer::TYPE), "{warnings:?}: {program}");
    assert!(!program.contains("BSDashAdj") && !program.contains("/AI11Text :"), "{program}");
    assert!(!any(&back.layers, &|n| matches!(n.kind, NodeKind::Text(_))), "{program}");
}

/// A path with dashes aligned to corners is written as its fill and the filled outline of the stroke in
/// this form, with a warning.
#[test]
fn paths_with_dashes_aligned_to_corners_are_written_as_outlines() {
    let mut doc = one_swatch_document(200.0, 100.0);
    let mut n = square(&mut doc, Rect::new(60.0, 30.0, 120.0, 70.0), SKY);
    n.appearance.items.push(AppearanceItem::Stroke(corner_dashes(2.0, &[6.0, 4.0])));
    put(&mut doc, n);
    let (program, back, warnings) = written(&doc);
    assert!(warnings.iter().any(|w| w == writer::STROKES), "{warnings:?}: {program}");
    assert!(!program.contains("BSDashAdj"), "{program}");
    assert_eq!(corner_dashed(&back), 0, "{program}");
}

/// An envelope's grid is a mesh without opacities, in the dictionary or before it, and the envelope
/// comes back live with its shape.
#[test]
fn envelopes_stay_live_on_a_grid_without_opacities() {
    use vectorcraft_doc::live::EnvelopeOptions;
    for (name, kind) in live_envelope_kinds() {
        for editing in [false, true] {
            let (program, back, warnings) = written(&envelope_doc(kind.clone(), 50.0, editing, EnvelopeOptions::NEW));
            assert!(!warnings.iter().any(|w| w == writer::ENVELOPES), "{name}: {warnings:?}");
            assert!(program.contains("1 /Version X#") && !program.contains("2 /Version X#"), "{name}");
            let NodeKind::Envelope { kind: got, .. } = &back.layers[0].children().unwrap()[0].kind else { panic!("{name}: {:#?}", back.layers) };
            assert!(same_envelope_kind(&kind, got), "{name}: {got:?}");
        }
    }
}

/// A linked image is embedded, with a warning: every image comes back with its pixels and its place,
/// and none as a link.
#[test]
fn linked_images_are_embedded() {
    let doc = images_doc();
    let (program, back, warnings) = written(&doc);
    assert!(!program.contains("%AI5_BeginPlace") && !program.contains("%AI17_"));
    assert_eq!(warnings, [writer::LINKS_EMBEDDED_OLDER]);
    let want: Vec<String> =
        images_of(&doc).iter().map(|i| i.replace(r#"Some(("/Users/someone/Job (1)/art/pic.png", Some("art/pic.png")))"#, "None")).collect();
    assert_eq!(images_of(&back), want);
}

/// A linked image with a live Warp is embedded too, so it is a copy of the same linked image written
/// before it: past the image data limit it is left out whole, as an embedded one is.
#[test]
fn a_linked_warped_image_past_the_image_data_limit_is_left_out() {
    // GUARDS: the copy was looked for among placed files, which the data of versions 14 to 16 has
    // none of, and was written past the limit.
    let mut doc = photo_doc(|d| linked_warped_photo(d, vec![]));
    let warped = linked_warped_photo(&mut doc, vec![fx("warp.arc", serde_json::json!({"bend": 40.0}))]);
    put(&mut doc, warped);
    for version in AiVersion::OLDER {
        let (_, back, warnings) = written_as(&doc, version);
        assert_eq!(back.layers[0].children().unwrap().len(), 2, "{version:?}: {warnings:?}");
        // Room for the first image's 8 × 8 pixels of three bytes.
        let was = writer::IMAGE_DATA_LIMIT.with(|l| l.replace(8 * 8 * 3));
        let (_, back, warnings) = written_as(&doc, version);
        writer::IMAGE_DATA_LIMIT.with(|l| l.set(was));
        assert!(warnings.iter().any(|w| w == writer::IMAGE_DATA), "{version:?}: {warnings:?}");
        let art = back.layers[0].children().unwrap();
        assert_eq!(art.len(), 1, "{version:?}");
        assert!(matches!(art[0].kind, NodeKind::Image(_)), "{version:?}: {:?}", art[0].kind);
    }
}

/// A stroke's gradient, width profile and Art brush are newer than version 14 or have another form
/// in it: the stroke is drawn with fills instead, where the newest form keeps it.
#[test]
fn strokes_newer_than_the_version_are_drawn() {
    let line = || shapes::line((20.0, 50.0).into(), (180.0, 50.0).into());
    let gradient = StrokeLayer::new(gradient_paint(sunset(), None, None), 6.0);
    let mut varied = StrokeLayer::new(solid(Color::BLACK), 6.0);
    varied.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)] });
    let mut shaped = one_object(line(), vec![AppearanceItem::Stroke(varied)]);
    let layer = Arc::make_mut(&mut shaped.layers[0]);
    let node = Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
    node.appearance.effects = vec![drop_shadow()];
    let mut brushed_doc = Document::new(300.0, 200.0);
    vectorcraft_brush::store(&mut brushed_doc, &brush_library());
    brushed(&mut brushed_doc, "Ribbon", (20.0, 120.0), (280.0, 150.0), 1.5);
    let stroked = |d: &Document| any(&d.layers, &|n| n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.width > 0.0));
    let filled = |d: &Document| any(&d.layers, &|n| !n.appearance.fill_paint().is_none());
    for doc in [one_object(line(), vec![AppearanceItem::Stroke(gradient)]), shaped, brushed_doc] {
        assert!(stroked(&read_back(&doc)));
        let (_, back, warnings) = written(&doc);
        assert!(!stroked(&back) && filled(&back), "{warnings:?}");
        assert!(warnings.iter().any(|w| w == writer::STROKES), "{warnings:?}");
    }
}

/// A gradient stroke is written as its filled outline in this form. An instance of a dynamic symbol
/// that changes a member of a clipping group whose clipping path has one stays live, as the outline
/// comes after the members; one that changes that clipping path, or the fill of a part with such a
/// stroke, is written as its art.
#[test]
fn dynamic_instances_around_a_gradient_stroke_keep_their_changes() {
    let stroke = || StrokeLayer::new(gradient_paint(sunset(), None, None), 2.0);
    let red = solid(Color::rgb(1.0, 0.0, 0.0));
    assert_changes_the_first_square(&written(&dynamic_clip_with_a_stroke(stroke(), 1)).1);
    let part = dynamic_instance_doc(
        |doc| {
            let items = vec![clear_fill(solid(LEAF), 1.0, BlendMode::Normal), AppearanceItem::Stroke(stroke())];
            painted(doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), items)
        },
        vec![vectorcraft_doc::SymbolOverride { fill: Some(red.clone()), ..Default::default() }],
    );
    for (what, doc) in [("the clipping path", dynamic_clip_with_a_stroke(stroke(), 0)), ("a part", part)] {
        let (_, back, warnings) = written(&doc);
        assert!(warnings.iter().any(|w| w == writer::SYMBOL_ART), "{what}: {warnings:?}");
        assert!(!any(&back.layers, &|n| matches!(n.kind, NodeKind::SymbolInstance { .. })), "{what}: the instance stays live");
        assert!(any(&back.layers, &|n| n.appearance.fill_paint() == red), "{what}: the changed fill is missing");
    }
}

/// A freeform gradient on a stroke that overprints, or that has a see-through point in version 14, is
/// written as its average color, on the path itself: an instance of a dynamic symbol that changes the
/// fill of such a part stays live. Other freeform gradients on strokes and gradients along strokes are
/// art of their own, and the instance is written as its art.
#[test]
fn a_dynamic_instance_that_changes_a_part_with_a_stroke_gradient_is_live_only_where_it_is_averaged() {
    let mut along = StrokeLayer::new(gradient_paint(sunset(), None, None), 2.0);
    along.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    let free = |opacity| {
        let free = ramp(GradientKind::Freeform, &[(0.0, Color::rgb(1.0, 1.0, 1.0), 1.0, 0.5), (1.0, Color::BLACK, opacity, 0.5)]);
        let mut paint = gradient_paint(free, None, None);
        if let Paint::Gradient(g) = &mut paint {
            g.seed_freeform(Rect::new(0.0, 0.0, 10.0, 10.0), &|_| true);
        }
        StrokeLayer::new(paint, 2.0)
    };
    let red = solid(Color::rgb(1.0, 0.0, 0.0));
    // Whether the instance is live in version 14, and in version 15 and the current form.
    for (what, stroke, live_in_14, live_now) in [
        ("a gradient along the stroke", along, false, false),
        ("a freeform gradient", free(1.0), false, false),
        ("one that overprints", StrokeLayer { overprint: true, ..free(1.0) }, true, true),
        ("one with a see-through point", free(0.5), true, false),
    ] {
        let doc = dynamic_instance_doc(
            |doc| {
                let items = vec![clear_fill(solid(LEAF), 1.0, BlendMode::Normal), AppearanceItem::Stroke(stroke)];
                painted(doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), items)
            },
            vec![vectorcraft_doc::SymbolOverride { fill: Some(red.clone()), ..Default::default() }],
        );
        for (form, back, live) in [
            ("version 14", written(&doc).1, live_in_14),
            ("version 15", written_as(&doc, AiVersion::V15).1, live_now),
            ("the current form", read_back(&doc), live_now),
        ] {
            let got = &back.layers[0].children().unwrap()[0];
            assert_eq!(matches!(got.kind, NodeKind::SymbolInstance { .. }), live, "{what}, {form}: {got:?}");
            if !live {
                assert!(any(&back.layers, &|n| n.appearance.fill_paint() == red), "{what}, {form}: the changed fill is missing");
                continue;
            }
            let [change] = got.extras().symbol_overrides.as_slice() else { panic!("{what}, {form}: {got:?}") };
            assert_eq!(change.fill, Some(red.clone()), "{what}, {form}");
            let part = vectorcraft_doc::symbol_overrides::part(&back.symbols[0].art, &change.path).unwrap();
            assert_eq!(part.appearance.fill_paint(), solid(LEAF), "{what}, {form}: {part:?}");
        }
    }
}

/// Calligraphic and Scatter brushes are written; Art brushes, which hold fewer settings in version
/// 14, are left out with the warning.
#[test]
fn art_brushes_are_left_out() {
    let (program, back, warnings) = written(&brushes_document());
    let names: Vec<String> = vectorcraft_brush::library(&back).iter().map(|b| b.name.clone()).collect();
    assert!(names.iter().any(|n| n == "Nib") && names.iter().any(|n| n == "Spray"), "{names:?}\n{program}");
    assert!(!names.iter().any(|n| n.contains("ibbon")), "{names:?}");
    assert!(warnings.iter().any(|w| w == writer::BRUSHES), "{warnings:?}");
}

/// An opaque mesh reads back as it is; one with a see-through point, which version 14 can't hold,
/// is written as its drawn look with a warning.
#[test]
fn meshes_stay_live_only_when_opaque() {
    let mesh = grid_mesh(Rect::new(20.0, 20.0, 200.0, 120.0), 2, 2, |r, c| Color::rgb(0.25 * r as f32, 0.25 * c as f32, 0.5));
    let opaque = mesh_document(|doc| mesh_node(doc, mesh.clone()));
    let (_, back, warnings) = written(&opaque);
    assert!(warnings.is_empty(), "{warnings:?}");
    let read = meshes_in(&back);
    assert_eq!(read.len(), 1);
    assert_mesh_exact(mesh_of(&read[0]), &mesh, "opaque");

    let mut clear = mesh;
    clear.points[4].opacity = 0.5;
    let clear = mesh_document(|doc| mesh_node(doc, clear));
    assert!(holds_a_mesh(&read_back(&clear)));
    let (_, back, warnings) = written(&clear);
    assert!(!holds_a_mesh(&back) && any(&back.layers, &|n| !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })));
    assert!(warnings.iter().any(|w| w.contains("see-through point")), "{warnings:?}");
}

/// An EPS's editing data has the newest form whatever version is asked for.
#[test]
fn an_eps_keeps_the_newest_form() {
    let doc = sample();
    let page = doc.artboards[0].rect;
    let of = |o: &AiEditingOptions| eps_editing_data(&doc, o, page).unwrap().0;
    assert_eq!(format!("{:?}", of(&opts_14())), format!("{:?}", of(&opts())));
}
