//! The editing data in the forms of version 15 and 16 files ([`AiVersion::V15`],
//! [`AiVersion::V16`]), read back by the reader: what they hold that version 14's doesn't.

use super::v14::{any, written_as};
use super::*;

/// Has an object of `doc` a stroke that paints?
fn stroked(doc: &Document) -> bool {
    any(&doc.layers, &|n| n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.width > 0.0))
}

/// Each version's numbers are its files' own: the `PieceInfo` entries, the creator line and the
/// file format.
#[test]
fn the_numbers_are_the_versions() {
    for (version, number, format) in [(AiVersion::V15, 15, "11.0"), (AiVersion::V16, 16, "12.0")] {
        let (p, _) = private_data(&sample(), &AiEditingOptions { version, ..opts() }).unwrap();
        assert_eq!((p.container_version, p.creator_version, p.roundtrip_version, p.roundtrip_stream_type), (11, number, number, 1));
        assert!(p.data.starts_with(b"%AI12_CompressedData"));
        let header = String::from_utf8(p.metadata).unwrap();
        assert!(header.contains(&format!("{CREATOR_TEXT} {number}.0\r\n%%AI8_CreatorVersion: {number}.0.0\r\n")), "{header}");
        assert!(header.contains(&format!("%AI5_FileFormat {format}\r\n")) && !header.contains("LargeCanvasScale"), "{header}");
    }
}

/// Artboards keep their names, with no warning that they are left out.
#[test]
fn artboards_keep_their_names() {
    let doc = sample();
    let (program, back, warnings) = written_as(&doc, AiVersion::V15);
    assert!(program.contains("(ArtboardArray)") && !program.contains("(CropAreaArray)"));
    let names = |d: &Document| d.artboards.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&back), names(&doc));
    assert!(!warnings.iter().any(|w| w == ARTBOARD_NAMES_14), "{warnings:?}");
}

/// Type and symbols stay live, written without the parts that only the newest files have.
#[test]
fn type_and_symbols_stay_live() {
    let live = |doc: Document, is: &dyn Fn(&Node) -> bool| {
        let (program, back, _) = written_as(&doc, AiVersion::V16);
        assert!(any(&back.layers, is), "{program}");
        for newest in ["%AI17_", "%AI24_", "%AI26_", "%AI28_", "0 Ae\n"] {
            assert!(!program.contains(newest), "{newest}");
        }
        program
    };
    assert!(live(typed(), &|n| matches!(n.kind, NodeKind::Text(_))).contains("/TextAntialiasing"));
    // Type with an art style is written by a path of its own.
    assert!(live(type_with_appearances(), &|n| matches!(n.kind, NodeKind::Text(_))).contains("/TextAntialiasing"));
    live(symbols_document(), &|n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
}

/// A linked image is embedded, as in version 14.
#[test]
fn linked_images_are_embedded() {
    let (program, _, warnings) = written_as(&images_doc(), AiVersion::V16);
    assert!(!program.contains("%AI5_BeginPlace"));
    assert_eq!(warnings, [writer::LINKS_EMBEDDED_OLDER]);
}

/// A gradient stroke stays a stroke in version 16; version 15 draws it with a fill and a warning.
#[test]
fn gradient_strokes_are_kept_from_version_16_on() {
    let line = shapes::line((20.0, 50.0).into(), (180.0, 50.0).into());
    let doc = one_object(line, vec![AppearanceItem::Stroke(StrokeLayer::new(gradient_paint(sunset(), None, None), 6.0))]);
    let (_, back, warnings) = written_as(&doc, AiVersion::V16);
    assert!(stroked(&back) && !warnings.iter().any(|w| w == writer::STROKES), "{warnings:?}");
    let (_, back, warnings) = written_as(&doc, AiVersion::V15);
    assert!(!stroked(&back) && warnings.iter().any(|w| w == writer::STROKES), "{warnings:?}");
}

/// An aligned stroke keeps its width profile or corner-aligned dashes from version 15 on, or its
/// gradient on type from version 16 on. Older versions keep the artwork as filled outlines and warn.
#[test]
fn aligned_strokes_with_newer_settings_stay_live_from_their_version_on() {
    use vectorcraft_doc::StrokeAlign;
    type Make = fn(StrokeAlign) -> Document;
    fn beside_a_centered_one(stroke: StrokeLayer) -> Document {
        let centered = AppearanceItem::Stroke(StrokeLayer::new(solid(Color::BLACK), 1.0));
        one_object(shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 60.0)), vec![AppearanceItem::Stroke(stroke), centered])
    }
    let cases: [(&str, AiVersion, &str, Make); _] = [
        ("a width profile", AiVersion::V15, writer::STROKES, |align| {
            let profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 0.5), (0.5, 0.25, 0.75), (1.0, 0.0, 1.0)] });
            beside_a_centered_one(StrokeLayer { align, profile, ..StrokeLayer::new(solid(Color::BLACK), 6.0) })
        }),
        ("dashes aligned to corners", AiVersion::V15, writer::STROKES, |align| {
            beside_a_centered_one(StrokeLayer { align, ..corner_dashes(3.0, &[6.0, 4.0]) })
        }),
        ("a gradient on type", AiVersion::V16, writer::TYPE, |align| {
            let mut doc = one_swatch_document(200.0, 100.0);
            let mut n = label(&mut doc, 20.0, 60.0, "Sides");
            let stroke = StrokeLayer { align, ..StrokeLayer::new(gradient_paint(sunset(), None, None), 2.0) };
            n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            put(&mut doc, n);
            doc
        }),
    ];
    for (what, first, warning, make) in cases {
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            let doc = make(align);
            let appearance = &doc.layers[0].children().unwrap()[0].appearance;
            let gradient = matches!(appearance.stroke_paint(), Paint::Gradient(_));
            for version in [AiVersion::V14, AiVersion::V15, AiVersion::V16] {
                let live = version == first || version == AiVersion::V16;
                let (_, back, warnings) = written_as(&doc, version);
                let what = format!("{what}, {align:?}, {version:?}: {warnings:?}");
                assert_eq!(any(&back.layers, &|n| stroke_sides(n).contains(&align)), live, "{what}");
                if !live {
                    assert!(any(&back.layers, &|n| n.appearance.has_visible_fill()), "{what}: missing filled artwork");
                } else if gradient {
                    let aligned_gradient = |item: &AppearanceItem| matches!(item, AppearanceItem::Stroke(s) if s.align == align && matches!(s.paint, Paint::Gradient(_)));
                    assert!(any(&back.layers, &|n| n.appearance.items.iter().any(aligned_gradient)), "{what}: missing aligned gradient stroke");
                } else {
                    assert!(any(&back.layers, &|n| writer::same_appearance(&n.appearance, appearance)), "{what}: appearance changed");
                }
                assert_eq!(warnings.iter().any(|w| w == warning), !live, "{what}");
            }
        }
    }
}

/// An unlinked panel style with an inside stroke and a width profile is kept from version 15 on.
#[test]
fn an_unlinked_graphic_style_keeps_an_inside_stroke_with_a_profile_from_version_15_on() {
    use vectorcraft_doc::StrokeAlign;
    let mut doc = one_swatch_document(200.0, 100.0);
    let profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 0.5), (0.5, 0.25, 0.75), (1.0, 0.0, 1.0)] });
    let inside = StrokeLayer { align: StrokeAlign::Inside, profile, ..StrokeLayer::new(solid(SKY), 4.0) };
    let ap = Appearance { items: vec![AppearanceItem::Stroke(inside)], ..Appearance::default() };
    let mut style = vectorcraft_doc::GraphicStyle::new("Profiled Inside Stroke", ap.clone());
    style.id = 7;
    doc.graphic_styles.push(style);

    let (_, back, warnings) = written_as(&doc, AiVersion::V14);
    assert!(back.graphic_style("Profiled Inside Stroke").is_none());
    assert!(warnings.iter().any(|w| w == writer::PANEL_STYLES), "{warnings:?}");

    let (_, back, warnings) = written_as(&doc, AiVersion::V15);
    let style = back.graphic_style("Profiled Inside Stroke").expect("the panel's style");
    assert!(writer::same_appearance(&style.appearance, &ap), "{:?}", style.appearance);
    assert!(!warnings.iter().any(|w| w == writer::PANEL_STYLES), "{warnings:?}");
}

/// An instance of a dynamic symbol that changes the fill of a part with a gradient stroke stays live
/// in version 16. Version 15 writes the stroke as its filled outline, and the instance as its art.
#[test]
fn dynamic_instances_with_gradient_strokes_stay_live_from_version_16_on() {
    // GUARDS: version 15 kept the instance live, with its change on a part written as a group.
    let red = solid(Color::rgb(1.0, 0.0, 0.0));
    let doc = dynamic_instance_doc(
        |doc| {
            let stroke = StrokeLayer::new(gradient_paint(sunset(), None, None), 2.0);
            let items = vec![clear_fill(solid(LEAF), 1.0, BlendMode::Normal), AppearanceItem::Stroke(stroke)];
            painted(doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), items)
        },
        vec![vectorcraft_doc::SymbolOverride { fill: Some(red.clone()), ..Default::default() }],
    );
    for (version, live) in [(AiVersion::V15, false), (AiVersion::V16, true)] {
        let (_, back, warnings) = written_as(&doc, version);
        let changed =
            |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.extras().symbol_overrides.iter().any(|o| o.fill == Some(red.clone()));
        assert_eq!(any(&back.layers, &changed), live, "{version:?}: {warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == writer::SYMBOL_ART), !live, "{version:?}: {warnings:?}");
        assert_eq!(any(&back.layers, &|n| n.appearance.fill_paint() == red), !live, "{version:?}: the changed fill");
    }
}

/// A stroke keeps its width profile.
#[test]
fn width_profiles_are_kept() {
    let mut varied = StrokeLayer::new(solid(Color::BLACK), 6.0);
    varied.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)] });
    let mut doc = one_object(shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), vec![AppearanceItem::Stroke(varied)]);
    let layer = Arc::make_mut(&mut doc.layers[0]);
    Arc::make_mut(&mut layer.children_mut().unwrap()[0]).appearance.effects = vec![drop_shadow()];
    let (_, back, warnings) = written_as(&doc, AiVersion::V15);
    assert!(any(&back.layers, &|n| n.appearance.stroke().is_some_and(|s| s.profile.is_some())), "{warnings:?}");
}

/// Art brushes come back with their settings, in parameters without the field that the newest files
/// have before the last two, and the strokes painted with them keep them.
#[test]
fn art_brushes_are_kept() {
    let (program, back, warnings) = written_as(&brushes_document(), AiVersion::V15);
    assert!(!warnings.iter().any(|w| w == writer::BRUSHES || w == writer::STROKES), "{warnings:?}");
    assert!(program.contains("/ / / / / 5 0 0 0 /") && !program.contains("/ 0 0/ 5 0 0 0 /"), "{program}");
    let brushes = vectorcraft_brush::library(&back);
    let ribbon = brushes.iter().find(|b| b.name == "Ribbon").expect("the Art brush");
    let vectorcraft_brush::BrushKind::Art(a) = &ribbon.kind else { panic!("{ribbon:?}") };
    assert_eq!(a.colorization, vectorcraft_brush::Colorization::Tints);
    assert!(any(&back.layers, &|n| n.appearance.stroke().is_some_and(|s| s.brush.as_deref() == Some("Ribbon"))));
}

/// A mesh with a see-through point stays a mesh, its opacity kept, and so does an envelope's grid.
#[test]
fn see_through_meshes_stay_live() {
    let mut mesh = grid_mesh(Rect::new(20.0, 20.0, 200.0, 120.0), 2, 2, |r, c| Color::rgb(0.25 * r as f32, 0.25 * c as f32, 0.5));
    mesh.points[4].opacity = 0.5;
    let doc = mesh_document(|doc| mesh_node(doc, mesh.clone()));
    let (_, back, warnings) = written_as(&doc, AiVersion::V15);
    assert!(warnings.is_empty(), "{warnings:?}");
    let read = meshes_in(&back);
    assert_eq!(read.len(), 1);
    assert_mesh_exact(mesh_of(&read[0]), &mesh, "see-through");

    let (_, kind) = live_envelope_kinds().swap_remove(0);
    let (program, back, _) = written_as(&envelope_doc(kind, 50.0, false, vectorcraft_doc::live::EnvelopeOptions::NEW), AiVersion::V15);
    assert!(program.contains("2 /Version X#") && !program.contains("1 /Version X#"));
    assert!(any(&back.layers, &|n| matches!(n.kind, NodeKind::Envelope { .. })));
}
