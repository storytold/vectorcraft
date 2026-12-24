//! The editing data in the form of version 14 files ([`AiVersion::V14`]), read back by the reader.

use super::*;

fn opts_14() -> AiEditingOptions {
    AiEditingOptions { version: AiVersion::V14, ..opts() }
}

/// `doc` written in version 14's form: the program with LF line ends, the document read back from
/// the private data alone, and what was left out.
fn written(doc: &Document) -> (String, Document, Vec<String>) {
    let (p, warnings) = private_data(doc, &opts_14()).unwrap();
    let program = String::from_utf8_lossy(&crate::decode_ai_private(p.data.as_slice()).unwrap()).replace("\r\n", "\n");
    (program, crate::ai_alone(&p.data).unwrap().0, warnings)
}

/// Does `nodes` hold an object that `is` names, groups' members included?
fn any(nodes: &[Arc<Node>], is: &dyn Fn(&Node) -> bool) -> bool {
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

/// Artboards too far apart for the canvas are refused, version 14 having no large canvas, and so
/// are more of them than it holds.
#[test]
fn artboards_version_14_cannot_hold_are_refused() {
    let mut many = Document::new(10.0, 10.0);
    while many.artboards.len() < 100 {
        let mut board = many.artboards[0].clone();
        board.id = many.artboards.len() as u32 + 1;
        many.artboards.push(board);
    }
    assert!(private_data(&many, &opts_14()).is_ok());
    many.artboards.push(many.artboards[0].clone());
    assert_eq!(private_data(&many, &opts_14()).unwrap_err(), CANVAS_14);
    let doc = Document::new(20_000.0, 100.0);
    assert!(private_data(&doc, &opts()).is_ok());
    assert_eq!(private_data(&doc, &opts_14()).unwrap_err(), CANVAS_14);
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
    live(symbols_document(), &|n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
    live(blend_doc(), &|n| matches!(n.kind, NodeKind::Blend { .. }));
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
    assert_eq!(warnings, [writer::LINKS_EMBEDDED_14]);
    let want: Vec<String> =
        images_of(&doc).iter().map(|i| i.replace(r#"Some(("/Users/someone/Job (1)/art/pic.png", Some("art/pic.png")))"#, "None")).collect();
    assert_eq!(images_of(&back), want);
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

/// An instance of a dynamic symbol that changes a member of a clipping group whose clipping path has a
/// gradient stroke is written as its art: the stroke is an object of its own in this form, which
/// moves the members after it.
#[test]
fn a_dynamic_instance_that_changes_clipped_art_under_a_gradient_stroke_is_written_as_its_art() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let doc = dynamic_instance_doc(
        |doc| {
            let mut clip = clipping(doc, shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 10.0)));
            let stroke = StrokeLayer::new(gradient_paint(sunset(), None, None), 2.0);
            clip.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() }.into();
            let a = square(doc, Rect::new(0.0, 0.0, 10.0, 10.0), LEAF);
            let b = square(doc, Rect::new(20.0, 0.0, 30.0, 10.0), LEAF);
            group(doc, vec![clip, a, b], true)
        },
        vec![vectorcraft_doc::SymbolOverride { path: vec![1], fill: Some(solid(red)), ..Default::default() }],
    );
    let (_, back, warnings) = written(&doc);
    assert!(warnings.iter().any(|w| w == writer::SYMBOL_ART), "{warnings:?}");
    assert!(!any(&back.layers, &|n| matches!(n.kind, NodeKind::SymbolInstance { .. })), "the instance stays live");
    for color in [LEAF, red] {
        assert!(any(&back.layers, &|n| n.appearance.fill_paint() == solid(color)), "no square is {color:?}");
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
