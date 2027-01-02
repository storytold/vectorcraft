//! Gradient meshes written as PDF Type 6 (Coons patch) shadings (ISO 32000-1, 8.7.4.5.7): the
//! viewer blends each patch's corner colours smoothly, instead of the mesh being cut into small
//! flat-coloured paths that band, show seams and make the file large.

use craft::pdf::syntax::content::{TypedIter, ops::TypedInstruction};
use craft::pdf::syntax::object::{Array, Name, Object};
use craft_geom::{Rect, shapes};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::{ColorMode, Document, Node, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_testkit::raster::{assert_similar, render_artboard};

use super::import_fidelity::stream;
use crate::*;

/// A 200 × 200 pt document with a 2 × 2 mesh over (20, 20)–(180, 180), its nine points coloured
/// by `color(row, col)` and made `opacity` opaque.
fn doc(color: impl Fn(usize, usize) -> Color, opacity: f32) -> Document {
    let mut m = GradientMesh::for_path(&shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), 2, 2, Color::BLACK, MeshAppearance::Flat, 0.0)
        .expect("a mesh");
    for r in 0..=2 {
        for c in 0..=2 {
            let i = m.idx(r, c);
            m.points[i].color = color(r, c);
            m.points[i].opacity = opacity;
        }
    }
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(m))).unwrap();
    d
}

fn rgb(r: usize, c: usize) -> Color {
    Color::rgb(r as f32 / 2.0, c as f32 / 2.0, 1.0 - (r + c) as f32 / 4.0)
}

/// How many meshes and paths `d` holds.
fn kinds(d: &Document) -> (usize, usize) {
    let (mut meshes, mut paths) = (0, 0);
    d.walk(|n| match n.kind {
        NodeKind::Mesh(_) => meshes += 1,
        NodeKind::Path { .. } => paths += 1,
        _ => {}
    });
    (meshes, paths)
}

/// Count flat pieces whose written fill still names the spot plate.
fn gold_paths(bytes: &[u8]) -> usize {
    let back = import(bytes).unwrap();
    let mut count = 0;
    back.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. })
            && n.appearance.fill().is_some_and(|f| matches!(&f.paint, Paint::Solid { swatch: Some(name), .. } if name == "Gold"))
        {
            count += 1;
        }
    });
    count
}

fn import_patches(boundaries: &[[(u8, u8); 12]]) -> Document {
    use std::fmt::Write as _;
    let mut data = String::new();
    for boundary in boundaries {
        data.push_str("00"); // Every patch supplies all its vertices.
        for (x, y) in boundary {
            write!(data, "{x:02X}{y:02X}").unwrap();
        }
        data.push_str(&"28465A".repeat(4));
    }
    data.push('>');
    let shading = stream(
        "/ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 \
         /Decode [0 255 0 255 0 1 0 1 0 1] /Filter /ASCIIHexDecode",
        &data,
    );
    let page = PdfPage {
        resources: format!("/Shading << /Mesh {} 0 R >>", first_extra(1)),
        ..PdfPage::new(100.0, 100.0, "q 0.8 0 0 0.8 10 10 cm /Mesh sh Q")
    };
    let imported = import(&pdf_with(&[page], &[&shading], None)).unwrap();
    assert_eq!(kinds(&imported).0, boundaries.len());
    imported
}

fn has_curved_outline(bytes: &[u8]) -> bool {
    let output = crate::pages::open(bytes, None).unwrap();
    let pages = output.pages();
    let has_curve = |content: &[u8]| {
        let mut ops = TypedIter::new(content);
        while let Some(op) = ops.next() {
            if matches!(op, TypedInstruction::CubicTo(_) | TypedInstruction::CubicStartTo(_) | TypedInstruction::CubicEndTo(_)) {
                return true;
            }
        }
        false
    };
    if has_curve(pages.iter().next().unwrap().page_stream().unwrap()) {
        return true;
    }
    output.objects().into_iter().any(|object| match object {
        Object::Stream(form) if form.dict().get::<Name<'_>>(b"Subtype").is_some_and(|name| name.as_ref() == b"Form") => {
            has_curve(&form.decoded().unwrap())
        }
        _ => false,
    })
}

#[test]
fn joined_opaque_pdf_meshes_keep_their_shading_edges_on_export() {
    // The same cubic, in opposite directions, is the two patches' inner edge.
    let imported = import_patches(&[
        [(10, 95), (10, 65), (10, 35), (10, 5), (25, 5), (40, 5), (55, 5), (61, 30), (41, 70), (45, 95), (35, 95), (22, 95)],
        [(45, 95), (41, 70), (61, 30), (55, 5), (68, 5), (82, 5), (90, 5), (90, 35), (90, 65), (90, 95), (75, 95), (60, 95)],
    ]);
    let bytes = export(&imported, &PdfOptions::default()).unwrap();
    assert!(!has_curved_outline(&bytes), "the writer must leave the shared curved edge to the shading itself");
    let reimported = import(&bytes).unwrap();
    assert_eq!(kinds(&reimported).0, 2, "both patches still export as vector shadings");
    assert_similar(&render_artboard(&imported), &render_artboard(&reimported), 6.0, 0.01);
}

#[test]
fn folded_pdf_mesh_still_uses_its_outline() {
    let imported =
        import_patches(&[[(10, 95), (92, 65), (93, 35), (10, 5), (25, 5), (40, 5), (90, 5), (4, 30), (3, 70), (90, 95), (65, 95), (42, 95)]]);
    let bytes = export(&imported, &PdfOptions::default()).unwrap();
    assert!(has_curved_outline(&bytes), "a rectangle would expose folded paint outside the intended outline");
}

#[test]
fn a_gradient_mesh_is_written_as_a_smooth_patch_shading() {
    let d = doc(rgb, 1.0);
    let bytes = export(&d, &PdfOptions::default()).unwrap();
    let back = import(&bytes).unwrap();
    // The shading comes back as a mesh, not as the 256 flat quads 8 × 8 a patch made.
    let (meshes, paths) = kinds(&back);
    assert!(meshes >= 1 && paths <= 4, "meshes {meshes}, paths {paths}");
    let mut corners = vec![];
    back.walk(|n| {
        if let NodeKind::Mesh(m) = &n.kind {
            corners.extend(m.points.iter().map(|p| p.color.to_rgb()));
        }
    });
    for want in [rgb(0, 0), rgb(2, 2), rgb(1, 1)] {
        let want = want.to_rgb();
        // test-lint: allow all-unguarded each corner and want are [f32; 3]
        assert!(corners.iter().any(|c| c.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.02)), "{want:?} in {corners:?}");
    }
    assert_similar(&render_artboard(&d), &render_artboard(&back), 6.0, 0.01);
}

/// A mesh of Registration tints and paper white prints on every plate, and stays a shading.
#[test]
fn a_registration_mesh_is_written_on_every_plate() {
    let mut d = doc(|_, _| Color::WHITE, 1.0);
    d.color_mode = ColorMode::Cmyk;
    let l = d.layers[0].id;
    let id = d.node(l).unwrap().children().unwrap()[0].id;
    let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
    for p in &mut m.points[1..] {
        p.set_paint(&vectorcraft_color::Paint::registration());
    }
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let text = String::from_utf8_lossy(&report.bytes).into_owned();
    assert!(text.contains("/Separation/All") || text.contains("/Separation /All"));
    assert!(text.contains("/ShadingType 6"));

    let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
    m.points[0].color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
    // Beside a process color it prints on the process plates, all there are.
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let text = String::from_utf8_lossy(&report.bytes).into_owned();
    assert!(!text.contains("/DeviceN") && text.contains("/ShadingType 6"));

    // And on the plate of each spot ink of the document, while one space holds them all.
    let spot = |i: usize| vectorcraft_color::Swatch {
        name: format!("Spot{i}"),
        paint: vectorcraft_color::Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)),
        global: true,
        spot: true,
    };
    d.swatches.push(spot(0));
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let text = String::from_utf8_lossy(&report.bytes).into_owned();
    assert!(text.contains("/DeviceN[/Cyan/Magenta/Yellow/Black/Spot0]") && text.contains("/ShadingType 6"));

    d.swatches.extend((1..29).map(spot));
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(!String::from_utf8_lossy(&report.bytes).contains("/DeviceN"));
    assert!(report.warnings.iter().any(|w| w.contains("with a Registration color are exported without it")), "{:?}", report.warnings);
}

#[test]
fn a_cmyk_mesh_is_written_smooth_in_its_inks() {
    let cmyk = |r: usize, c: usize| Color::Cmyk { c: r as f32 / 2.0, m: c as f32 / 2.0, y: 0.2, k: 0.0 };
    let mut d = doc(cmyk, 1.0);
    d.color_mode = ColorMode::Cmyk;
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let (meshes, paths) = kinds(&back);
    assert!(meshes >= 1 && paths <= 4, "meshes {meshes}, paths {paths}");
    let mut points = vec![];
    back.walk(|n| {
        if let NodeKind::Mesh(m) = &n.kind {
            points.extend(m.points.iter().map(|p| p.color));
        }
    });
    assert!(!points.is_empty(), "the meshes have points");
    assert!(points.iter().all(|c| matches!(c, Color::Cmyk { .. })), "{points:?}");
    assert_similar(&render_artboard(&d), &render_artboard(&back), 6.0, 0.02);
}

#[test]
fn a_see_through_mesh_is_still_written_as_quads() {
    // Its opacities would need a soft mask of a second patch shading; the quads carry their own.
    let d = doc(rgb, 0.5);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    assert_eq!(kinds(&back).0, 0);
    // The seams between quads, as before.
    assert_similar(&render_artboard(&d), &render_artboard(&back), 6.0, 0.05);
}

#[test]
fn a_see_through_mesh_warns_when_spot_ink_is_lost() {
    let mut d = doc(rgb, 0.5);
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let tint_paint = |tint| Paint::Solid { color: gold.tinted(tint), swatch: Some("Gold".into()), tint };
    let l = d.layers[0].id;
    let id = d.node(l).unwrap().children().unwrap()[0].id;
    let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
    for p in &mut m.points[1..] {
        p.set_paint(&tint_paint(0.75));
    }
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("exported without the spot ink there")), "{:?}", report.warnings);

    let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
    m.points[0].set_paint(&tint_paint(0.25));
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_see_through_registration_mesh_warns_only_with_a_separate_spot_plate() {
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let mut d = doc(|_, _| cyan, 0.5);
    d.color_mode = ColorMode::Cmyk;
    let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
    let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
    for p in &mut m.points[1..] {
        p.set_paint(&Paint::registration());
    }

    for (spot_name, warns) in [(None, false), (Some("Cyan"), false), (Some("Gold"), true)] {
        if let Some(name) = spot_name {
            d.swatches.retain(|w| w.name != name);
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
        }
        let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
        let (meshes, paths) = kinds(&import(&report.bytes).unwrap());
        assert!(meshes == 0 && paths > 0, "the exported mesh is expanded into paths");
        let warned = report.warnings.iter().any(|w| w.contains("exported without the spot ink there"));
        assert_eq!(warned, warns, "{spot_name:?}: {:?}", report.warnings);
    }
}

#[test]
fn a_mesh_of_mixed_colour_models_still_exports() {
    // RGB, grey and CMYK points: the PDF writer needs one colour space a shading.
    let mixed = |r: usize, c: usize| match (r + c) % 3 {
        0 => Color::rgb(1.0, 0.2, 0.2),
        1 => Color::gray(0.4),
        _ => Color::Cmyk { c: 0.8, m: 0.0, y: 0.3, k: 0.0 },
    };
    let d = doc(mixed, 1.0);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    assert!(kinds(&back).0 >= 1);
    assert_similar(&render_artboard(&d), &render_artboard(&back), 8.0, 0.02);
}

/// The RGB corners of a mesh of mixed models are written in one RGB space: sRGB when the file tags
/// RGB, the working space's own numbers when untagged, or the destination's numbers when converted.
#[test]
fn a_mixed_mesh_keeps_its_colors_under_a_wide_working_space() {
    use vectorcraft_color::cms::{Cms, ColorSettings, DISPLAY_P3, PROPHOTO_RGB, with_active};
    let mixed = |r: usize, c: usize| match (r + c) % 3 {
        0 => Color::rgb(0.5, 0.3, 0.4),
        1 => Color::gray(0.4),
        _ => Color::lab(60.0, 40.0, 30.0),
    };
    let settings = ColorSettings { rgb: PROPHOTO_RGB.into(), ..Default::default() };
    let cms = std::sync::Arc::new(Cms::new(&settings).unwrap());
    let shown = with_active(cms.clone(), || [mixed(0, 0), mixed(0, 1), mixed(1, 1)].map(|c| c.to_rgb()));
    let destination = Cms::new(&ColorSettings { rgb: DISPLAY_P3.into(), ..Default::default() }).unwrap();
    for (profiles, convert, expected) in [
        (ProfileInclusion::All, false, shown),
        (ProfileInclusion::None, false, shown.map(|c| cms.srgb_to_rgb(c))),
        (ProfileInclusion::None, true, shown.map(|c| destination.srgb_to_rgb(c))),
    ] {
        let mut options = PdfOptions::default();
        options.settings.output.profiles = Some(profiles);
        if convert {
            options.settings.output.conversion = ColorConversion::Destination;
            options.settings.output.destination = DISPLAY_P3.into();
        }
        let bytes = with_active(cms.clone(), || export(&doc(mixed, 1.0), &options).unwrap());
        // Read with sRGB as the working space, the corners are the numbers in the file.
        let mut corners = vec![];
        import(&bytes).unwrap().walk(|n| {
            if let NodeKind::Mesh(m) = &n.kind {
                corners.extend(m.points.iter().map(|p| p.color.to_rgb()));
            }
        });
        assert!(!corners.is_empty(), "{profiles:?}, convert={convert}: the mesh comes back");
        for want in expected {
            let near = |got: &[f32; 3]| got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1.0 / 255.0);
            assert!(corners.iter().any(near), "{profiles:?}, convert={convert}: no corner is {want:?}: {corners:?}");
        }
    }
}

/// An opaque mesh can also need flat pieces when a handle exceeds PDF's coordinate range.
#[test]
fn an_opaque_mesh_fallback_warns_only_when_it_loses_ink() {
    let mut d = doc(|_, _| Color::cmyk(1.0, 0.0, 0.0, 0.0), 1.0);
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
    let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
    m.points[0].handles[vectorcraft_doc::live::H_RIGHT].x = 2e9;
    for p in &mut m.points[1..] {
        p.set_paint(&Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 });
    }
    let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("exported without the spot ink there")), "{:?}", report.warnings);
    assert!(!String::from_utf8_lossy(&report.bytes).contains("/ShadingType 6"));
    for paint in [Paint::solid(Color::WHITE), Paint::Solid { color: gold.tinted(0.25), swatch: Some("Gold".into()), tint: 0.25 }] {
        let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
        m.points[0].set_paint(&paint);
        let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
        assert!(!report.warnings.iter().any(|w| w.contains("spot ink")), "{:?}", report.warnings);
        assert!(gold_paths(&report.bytes) > 0, "the fallback draws Gold pieces");
    }
}

/// Nonuniform point tints stay aligned with their mesh vertices, in both ink spaces.
#[test]
fn mesh_ink_shadings_keep_their_corner_tints() {
    for mixed in [false, true] {
        let mut d = doc(|_, _| Color::WHITE, 1.0);
        d.color_mode = ColorMode::Cmyk;
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
        let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
        let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
        for (i, p) in m.points.iter_mut().enumerate() {
            let tint = i as f32 / 8.0;
            p.set_paint(&Paint::Solid { color: gold.tinted(tint), swatch: Some("Gold".into()), tint });
        }
        if mixed {
            m.points[0].set_paint(&Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        }
        let report = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let output = crate::pages::open(&report.bytes, None).unwrap();
        let mut shadings = 0;
        for object in output.objects() {
            let Object::Stream(shading) = object else { continue };
            if shading.dict().get::<i32>(b"ShadingType") != Some(6) {
                continue;
            }
            let space = shading.dict().get::<Array<'_>>(b"ColorSpace").unwrap();
            let mut fields = space.flex_iter();
            assert_eq!(fields.next::<Name<'_>>().unwrap().as_str(), if mixed { "DeviceN" } else { "Separation" });
            if mixed {
                let names: Vec<_> = fields.next::<Array<'_>>().unwrap().iter::<Name<'_>>().map(|n| n.as_str().to_string()).collect();
                assert!(names.iter().any(|n| n == "Cyan") && names.iter().any(|n| n == "Gold"), "{names:?}");
            } else {
                assert_eq!(fields.next::<Name<'_>>().unwrap().as_str(), "Gold");
            }
            shadings += 1;
        }
        assert!(shadings > 0, "the output contains ink shadings");
        let back = import(&report.bytes).unwrap();
        let NodeKind::Mesh(original) = &d.node(id).unwrap().kind else { panic!("a mesh") };
        let mut seen = vec![false; original.points.len()];
        back.walk(|n| {
            if let NodeKind::Mesh(mesh) = &n.kind {
                for p in &mesh.points {
                    let (i, want) =
                        original.points.iter().enumerate().min_by(|(_, a), (_, b)| a.p.distance(p.p).total_cmp(&b.p.distance(p.p))).unwrap();
                    assert!(want.p.distance(p.p) < 0.01);
                    assert!(p.color.to_rgb().iter().zip(want.color.to_rgb()).all(|(a, b)| (a - b).abs() < 0.03), "{:?} vs {:?}", p.color, want.color);
                    seen[i] = true;
                }
            }
        });
        assert!(seen.iter().all(|&found| found), "all corners survived: {seen:?}");
    }
}

/// A mesh of a spot ink, one named for a process plate and a process color is a shading in the spot
/// ink and the process inks; one of the ink named for a plate alone is a shading in that plate's ink.
#[test]
fn a_mesh_with_an_ink_named_for_a_process_plate_keeps_the_other_plates() {
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    for (mixed, space) in [(true, "[/DeviceN[/Cyan/Magenta/Gold]"), (false, "[/DeviceN[/Cyan]")] {
        let mut d = doc(|_, _| Color::WHITE, 1.0);
        d.color_mode = ColorMode::Cmyk;
        d.swatches.retain(|w| w.name != "Cyan");
        for name in ["Gold", "Cyan"] {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(gold), global: true, spot: true });
        }
        let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
        let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
        for (i, p) in m.points.iter_mut().enumerate() {
            let name = if mixed && i % 2 == 0 { "Gold" } else { "Cyan" };
            p.set_paint(&Paint::Solid { color: gold, swatch: Some(name.into()), tint: 1.0 });
        }
        if mixed {
            m.points[0].set_paint(&Paint::solid(Color::cmyk(0.5, 0.25, 0.0, 0.0)));
        }
        let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let text = String::from_utf8_lossy(&report.bytes);
        assert!(text.contains("/ShadingType 6") && text.contains(space), "{space}: {text}");
        assert!(!text.contains("[/Separation/Cyan"), "{space}: {text}");
    }
}

/// A mesh with one RGB or Lab point among points of a spot ink is a DeviceN shading of that ink
/// and process inks, with a warning; in a PDF/A file it is a shading in process colors.
#[test]
fn a_spot_mesh_with_an_rgb_or_lab_point_keeps_its_ink() {
    for other in [Color::rgb(0.2, 0.7, 0.4), Color::lab(50.0, 40.0, -30.0)] {
        for standard in [Standard::None, Standard::PdfA2b] {
            let mut d = doc(|_, _| Color::WHITE, 1.0);
            let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
            d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
            let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
            let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
            for p in &mut m.points[1..] {
                p.set_paint(&Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 });
            }
            m.points[0].set_paint(&Paint::solid(other));
            let mut options = PdfOptions::uncompressed();
            options.settings.standard = standard;
            let report = export_with_report(&d, &options).unwrap();
            let text = String::from_utf8_lossy(&report.bytes);
            let what = format!("{other:?}, {standard:?}: {:?}", report.warnings);
            assert!(text.contains("/ShadingType 6"), "{what}");
            let keeps = standard == Standard::None;
            assert_eq!(text.contains("/Gold]"), keeps, "a DeviceN space that ends in Gold: {what}");
            assert_eq!(text.contains("/DeviceN"), keeps, "{what}");
            assert_eq!(report.warnings.iter().any(|w| w.contains("so the spot ink keeps its plate")), keeps, "{what}");
            assert_eq!(report.warnings.iter().any(|w| w.contains("without the spot ink in PDF/A files")), !keeps, "{what}");
        }
    }
}

/// A CMYK point among points of a spot ink keeps its inks when the export converts colors to RGB, with a
/// warning. Without that conversion there is none.
#[test]
fn a_spot_mesh_with_a_cmyk_point_keeps_its_inks_with_an_rgb_destination() {
    for converted in [true, false] {
        let mut d = doc(|_, _| Color::WHITE, 1.0);
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
        let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
        let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
        for p in &mut m.points[1..] {
            p.set_paint(&Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 });
        }
        m.points[0].set_paint(&Paint::solid(Color::cmyk(0.6, 0.0, 0.0, 0.0)));
        let mut options = PdfOptions::uncompressed();
        if converted {
            options.settings.output.conversion = ColorConversion::Destination;
            options.settings.output.destination = vectorcraft_color::cms::SRGB.into();
        }
        let report = export_with_report(&d, &options).unwrap();
        let text = String::from_utf8_lossy(&report.bytes);
        assert!(text.contains("/ShadingType 6") && text.contains("[/DeviceN[/Cyan/Gold]"), "converted {converted}: {text}");
        let reported = report.warnings.iter().filter(|w| *w == crate::export::CMYK_KEPT_BESIDE_SPOT).count();
        assert_eq!(reported, usize::from(converted), "converted {converted}: {:?}", report.warnings);
    }
}

/// A colorant set that PDF cannot encode falls back with a warning, while a small set shades.
#[test]
fn mesh_ink_shadings_reject_too_many_colorants() {
    for count in [2, 40] {
        let mut m =
            GradientMesh::for_path(&shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), 8, 8, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let mut d = Document::new(200.0, 200.0);
        d.color_mode = ColorMode::Cmyk;
        for i in 0..count {
            d.swatches.push(Swatch { name: format!("Ink {i}"), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
        }
        for (i, p) in m.points.iter_mut().enumerate() {
            p.set_paint(&d.tint_paint(&format!("Ink {}", i % count), 0.75).unwrap());
        }
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Mesh(m))).unwrap();
        crate::export::INK_COVERAGE.with(|n| n.set(0));
        let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
        assert_eq!(report.warnings.iter().any(|w| w.contains("can't share a DeviceN")), count > 32, "{:?}", report.warnings);
        let allocated = crate::export::INK_COVERAGE.with(|n| n.get());
        assert_eq!(allocated > 0, count <= 32, "rejected colorant sets allocate no point coverage: {allocated}");
        let text = String::from_utf8_lossy(&report.bytes);
        assert_eq!(text.contains("/DeviceN"), count <= 32);
        assert!(text.contains("/ShadingType 6"), "fallback still shades in process colors");
    }
}

/// Deep expansion reports ink loss only for nested art the export includes.
#[test]
fn blend_mesh_expansion_warns_for_visible_steps_of_hidden_keys() {
    use std::sync::Arc;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    for (other, loses) in [
        (Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), true),
        (Paint::solid(Color::WHITE), false),
        (Paint::Solid { color: Color::cmyk(0.0, 0.1, 0.4, 0.05), swatch: Some("Gold".into()), tint: 0.5 }, false),
    ] {
        for (key_visible, grouped, root_visible, paired) in [false, true]
            .into_iter()
            .flat_map(|v| [false, true].map(move |g| (v, g)))
            .flat_map(|(v, g)| [false, true].map(move |r| (v, g, r)))
            .flat_map(|(v, g, r)| [false, true].map(move |p| (v, g, r, p)))
        {
            let mut d = doc(|_, _| other.color().unwrap(), 1.0);
            let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
            d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
            let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
            let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
            for p in &mut m.points {
                p.set_paint(&other);
            }
            m.points[0].set_paint(&Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 });
            let mut key = d.node(id).unwrap().clone();
            key.id = d.alloc_id();
            key.visible = key_visible;
            // Group interpolation also makes its interpolated children visible.
            if grouped {
                key = Node::group(d.alloc_id(), vec![Arc::new(key)]);
                key.visible = key_visible;
            }
            let mut last = key.clone();
            last.id = d.alloc_id();
            let mut keys = vec![Arc::new(key)];
            if paired {
                keys.push(Arc::new(last));
            }
            let blend = d.node_mut(id).unwrap();
            blend.visible = root_visible;
            blend.kind = NodeKind::Blend { children: keys, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }) };
            let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
            let draws = root_visible && (key_visible || paired);
            assert_eq!(
                report.warnings.iter().any(|w| w.contains("exported without the spot ink there")),
                loses && draws,
                "keys visible {key_visible}, grouped {grouped}, root visible {root_visible}, paired {paired}: {:?}",
                report.warnings
            );
            assert_eq!(kinds(&import(&report.bytes).unwrap()).1 > 0, draws, "exported paths match blend visibility");
        }
    }
}

#[test]
fn nested_mesh_expansion_warns_only_when_it_loses_ink() {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    for (other, (mesh_visible, group_visible, layer, include_non_printing, draws), (root_visible, symbol)) in [
        Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)),
        Paint::solid(Color::WHITE),
        Paint::Solid { color: Color::cmyk(0.0, 0.1, 0.4, 0.05), swatch: Some("Gold".into()), tint: 0.5 },
    ]
    .into_iter()
    .flat_map(|paint| {
        [
            (true, true, None, false, true),
            (false, true, None, false, false),
            (true, false, None, false, false),
            (true, true, Some((false, true)), false, true),
            (true, true, Some((false, false)), false, false),
            (true, true, Some((false, false)), true, true),
            (true, true, Some((true, true)), true, false),
        ]
        .map(|case| (paint.clone(), case))
    })
    .flat_map(|(paint, case)| [(true, false), (false, false), (true, true), (false, true)].map(|root| (paint.clone(), case, root)))
    {
        let mut d = doc(|_, _| other.color().unwrap(), 1.0);
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
        let id = d.node(d.layers[0].id).unwrap().children().unwrap()[0].id;
        let NodeKind::Mesh(m) = &mut d.node_mut(id).unwrap().kind else { panic!("a mesh") };
        for p in &mut m.points {
            p.set_paint(&other);
        }
        m.points[0].set_paint(&Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 });
        let mut mesh = d.node(id).unwrap().clone();
        mesh.id = d.alloc_id();
        mesh.visible = mesh_visible;
        let group_id = d.alloc_id();
        let mut group = match layer {
            Some((template, printable)) => {
                let mut layer = Node::layer(group_id, "Nested", vectorcraft_doc::LayerColor::Preset(1));
                if let NodeKind::Layer { children, template: t, printable: p, .. } = &mut layer.kind {
                    *t = template;
                    *p = printable;
                    children.push(Arc::new(mesh));
                }
                layer
            }
            None => Node::group(group_id, vec![Arc::new(mesh)]),
        };
        group.visible = group_visible;
        d.node_mut(id).unwrap().kind = NodeKind::Envelope {
            content: vec![Arc::new(group)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        d.node_mut(id).unwrap().visible = root_visible;
        if symbol {
            let art = d.node(id).unwrap().clone();
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Envelope".into(), art: Arc::new(art) });
            let instance = d.node_mut(id).unwrap();
            instance.visible = true;
            instance.kind = NodeKind::SymbolInstance { symbol: "Envelope".into(), xf: Affine::IDENTITY };
        }
        let mut options = PdfOptions::uncompressed();
        options.settings.include_non_printing = include_non_printing;
        let report = export_with_report(&d, &options).unwrap();
        let loses = matches!(other, Paint::Solid { color: Color::Cmyk { c, .. }, swatch: None, .. } if c > 0.0);
        assert_eq!(
            report.warnings.iter().any(|w| w.contains("exported without the spot ink there")),
            loses && draws && (root_visible || symbol),
            "root visible {root_visible}, symbol {symbol}, mesh visible {mesh_visible}, group visible {group_visible}, layer {layer:?}, include non-printing {include_non_printing}: {:?}",
            report.warnings
        );
        assert_eq!(kinds(&import(&report.bytes).unwrap()).1 > 0, draws && (root_visible || symbol), "exported paths match visibility");
    }
}

/// Off-page lossy pieces do not hide the spot ink retained by the exported pieces.
#[test]
fn mesh_ink_loss_warnings_follow_exported_pieces() {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

    for nested in [0, 1, 2] {
        for (offset, mixed, warns) in [(0.0, true, false), (-19.5, true, true), (-40.0, true, true), (-40.0, false, false), (500.0, true, false)] {
            let mut d = Document::new(200.0, 200.0);
            let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
            d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
            let source_offset = if nested == 2 { 500.0 } else { offset };
            let mut mesh = GradientMesh::for_path(
                &shapes::rectangle(Rect::new(20.0 + source_offset, 20.0, 420.0 + source_offset, 180.0)),
                1,
                2,
                gold,
                MeshAppearance::Flat,
                0.0,
            )
            .unwrap();
            for r in 0..=1 {
                for c in 0..=2 {
                    let i = mesh.idx(r, c);
                    mesh.points[i].opacity = 0.5;
                    let paint = if mixed && c == 2 { Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)) } else { d.tint_paint("Gold", 1.0).unwrap() };
                    mesh.points[i].set_paint(&paint);
                }
            }
            let id = d.alloc_id();
            let mut node = Node::new(id, NodeKind::Mesh(mesh));
            if nested != 0 {
                node = Node::new(
                    d.alloc_id(),
                    NodeKind::Envelope {
                        content: vec![Arc::new(node)],
                        kind: Box::new(if nested == 1 {
                            EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }
                        } else {
                            EnvelopeKind::TopObject {
                                path: shapes::rectangle(Rect::new(20.0 + offset, 20.0, 420.0 + offset, 180.0)),
                                corners: None,
                                axes: None,
                            }
                        }),
                        fidelity: 50.0,
                        editing: false,
                        options: EnvelopeOptions::default(),
                        frame: Box::new(Affine::IDENTITY),
                    },
                );
            }
            d.insert(Some(d.layers[0].id), 0, node).unwrap();
            let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
            assert_eq!(
                report.warnings.iter().any(|w| w.contains("exported without the spot ink there")),
                warns,
                "nested {nested}, offset {offset}, mixed {mixed}: {:?}",
                report.warnings
            );
            if offset == 500.0 {
                assert_eq!(kinds(&import(&report.bytes).unwrap()), (0, 0), "off-page pieces are omitted");
            } else if !warns {
                assert!(gold_paths(&report.bytes) > 0, "the included pieces draw Gold");
            }
        }
    }
}

/// Only writable pieces report lost ink, including pieces made by geometry effects.
#[test]
fn mesh_ink_warnings_follow_path_conversion() {
    check_mesh_ink_warnings(false);
}

#[test]
fn mesh_ink_warnings_include_geometry_baking() {
    check_mesh_ink_warnings(true);
}

fn check_mesh_ink_warnings(baked: bool) {
    for (wide, mixed, visible) in [(false, true, true), (true, true, true), (false, false, true), (false, true, false)] {
        let mut d = Document::new(200.0, 200.0);
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
        let bounds = if wide { Rect::new(-2e10, 20.0, 2e10, 180.0) } else { Rect::new(20.0, 20.0, 180.0, 180.0) };
        let mut mesh = GradientMesh::for_path(&shapes::rectangle(bounds), 1, 1, gold, MeshAppearance::Flat, 0.0).unwrap();
        for p in &mut mesh.points {
            p.set_paint(&d.tint_paint("Gold", 1.0).unwrap());
            p.opacity = 0.5;
        }
        if mixed {
            mesh.points[0].set_paint(&Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        }
        let mut node = Node::new(d.alloc_id(), NodeKind::Mesh(mesh));
        node.visible = visible;
        if baked {
            node.appearance.effects.push(vectorcraft_doc::Effect {
                id: "path.offsetPath".into(),
                params: serde_json::json!({"offset": 1}),
                visible: true,
            });
        }
        d.insert(Some(d.layers[0].id), 0, node).unwrap();
        let report = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
        assert_eq!(
            report.warnings.iter().any(|w| w.contains("exported without the spot ink there")),
            mixed && visible && !wide,
            "baked {baked}, wide {wide}, mixed {mixed}, visible {visible}: {:?}",
            report.warnings
        );
        let paths = kinds(&import(&report.bytes).unwrap()).1;
        assert_eq!(paths > 0, visible && !wide, "baked {baked}, wide {wide}, visible {visible}");
        if !mixed && visible && !wide {
            assert!(gold_paths(&report.bytes) > 0, "baking retains Gold on writable pieces");
        }
    }
}
