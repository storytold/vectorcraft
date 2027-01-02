//! Imported colours keep their model: CMYK, Gray, spot inks (Separation, DeviceN) at a tint, in
//! solid paints and shading stops; a CMYK file opens as a CMYK document.

use craft_geom::{Point, Rect, shapes};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_testkit::pdf::{PdfPage, cmyk_profile_object, first_extra, made_up_cmyk_profile, pdf, pdf_with, pdf_with_catalog};

use crate::import_color::{Colors, Space};
use crate::*;

const Q: f32 = 1.0 / 255.0 + 1e-4;

fn add(d: &mut Document, p: Paint) {
    let x = d.node_count() as f64 * 12.0;
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(p, Paint::None, 0.0));
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

/// The fills of the imported page, in paint order.
fn fills(d: &Document) -> Vec<Paint> {
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!() };
    children
        .iter()
        .filter_map(|n| n.appearance.items.iter().find_map(|i| if let AppearanceItem::Fill(f) = i { Some(f.paint.clone()) } else { None }))
        .collect()
}

fn near(a: Color, b: Color) -> bool {
    match (a, b) {
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => [c - c2, m - m2, y - y2, k - k2].iter().all(|v| v.abs() <= Q),
        (Color::Gray { k }, Color::Gray { k: k2 }) => (k - k2).abs() <= Q,
        (Color::Lab { l, a, b }, Color::Lab { l: l2, a: a2, b: b2 }) => [l - l2, a - a2, b - b2].iter().all(|v| v.abs() <= 0.01),
        (Color::Rgb { r, g, b }, Color::Rgb { r: r2, g: g2, b: b2 }) => [r - r2, g - g2, b - b2].iter().all(|v| v.abs() <= Q),
        _ => false,
    }
}

fn solid(p: &Paint) -> (Color, Option<&str>, f32) {
    match p {
        Paint::Solid { color, swatch, tint } => (*color, swatch.as_deref(), *tint),
        other => panic!("{other:?}"),
    }
}

fn spot(name: &str, c: Color) -> Swatch {
    Swatch { name: name.into(), paint: Paint::solid(c), global: true, spot: true }
}

#[test]
fn a_cmyk_document_with_spot_colours_round_trips() {
    let mut d = Document::new_with_mode(200.0, 50.0, ColorMode::Cmyk);
    d.swatches.push(spot("Ink A", Color::cmyk(0.1, 0.9, 0.2, 0.0)));
    d.swatches.push(spot("Lab Ink", Color::lab(55.0, 60.0, 40.0)));
    add(&mut d, Paint::solid(Color::cmyk(0.1, 0.2, 0.3, 0.4)));
    add(&mut d, Paint::solid(Color::gray(0.25)));
    for (name, tint) in [("Ink A", 0.4), ("Lab Ink", 0.6), (REGISTRATION, 0.5)] {
        let p = d.tint_paint(name, tint).unwrap();
        add(&mut d, p);
    }
    let bytes = export(&d, &PdfOptions::default()).unwrap();
    let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    let back = r.document;
    assert_eq!(back.color_mode, ColorMode::Cmyk, "a CMYK file opens in CMYK");
    assert!(back.swatches.iter().filter_map(|s| s.paint.color()).any(|c| matches!(c, Color::Cmyk { .. })), "CMYK default swatches");
    let f = fills(&back);
    assert_eq!(f.len(), 5);
    assert!(near(solid(&f[0]).0, Color::cmyk(0.1, 0.2, 0.3, 0.4)), "{:?}", f[0]);
    assert!(near(solid(&f[1]).0, Color::gray(0.25)), "{:?}", f[1]);
    // Spot inks link to new spot swatches at their tint.
    for (p, name, tint) in [(&f[2], "Ink A", 0.4), (&f[3], "Lab Ink", 0.6)] {
        let (color, link, t) = solid(p);
        assert_eq!(link, Some(name));
        assert!((t - tint).abs() <= Q, "{name}: tint {t}");
        let sw = back.swatch(name).unwrap();
        assert!(sw.spot && sw.global, "{name} is a spot swatch");
        assert!(near(color, sw.paint.color().unwrap().tinted(t)), "{name}: {color:?}");
    }
    assert!(near(back.swatch("Ink A").unwrap().paint.color().unwrap(), Color::cmyk(0.1, 0.9, 0.2, 0.0)));
    assert!(near(back.swatch("Lab Ink").unwrap().paint.color().unwrap(), Color::lab(55.0, 60.0, 40.0)), "a Lab alternate keeps Lab");
    // Registration (every plate) links to the built-in swatch, which isn't added.
    let (_, link, t) = solid(&f[4]);
    assert_eq!((link, (t * 100.0).round()), (Some(REGISTRATION), 50.0));
    assert_eq!(back.swatches.iter().filter(|s| s.spot).count(), 2);
    assert!(r.warnings.iter().all(|w| !w.contains("inks")), "{:?}", r.warnings);
}

#[test]
fn gray_imports_as_gray_and_rgb_documents_stay_rgb() {
    let mut d = Document::new(100.0, 50.0);
    add(&mut d, Paint::solid(Color::gray(0.8)));
    add(&mut d, Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    assert_eq!(back.color_mode, ColorMode::Rgb);
    let f = fills(&back);
    assert!(near(solid(&f[0]).0, Color::gray(0.8)), "{:?}", f[0]);
    assert!(near(solid(&f[1]).0, Color::rgb(0.2, 0.4, 0.6)), "{:?}", f[1]);
    assert!(back.swatches.iter().all(|s| !s.spot));
}

#[test]
fn shading_stops_keep_cmyk_and_spot_tints() {
    let mut d = Document::new_with_mode(100.0, 50.0, ColorMode::Cmyk);
    d.swatches.push(spot("Ink A", Color::cmyk(0.0, 0.5, 1.0, 0.0)));
    let grad = |stops: Vec<GradientStop>| Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    add(&mut d, grad(vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.2))]));
    let ink = d.global_color("Ink A").unwrap();
    let linked = |offset: f32, tint: f32| GradientStop { swatch: Some("Ink A".into()), tint, ..GradientStop::new(offset, ink.tinted(tint)) };
    add(&mut d, grad(vec![linked(0.0, 0.0), linked(1.0, 1.0)]));
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let f = fills(&back);
    let stops = |p: &Paint| match p {
        Paint::Gradient(g) => g.gradient.stops.clone(),
        other => panic!("{other:?}"),
    };
    let s = stops(&f[0]);
    assert!(near(s[0].color, Color::cmyk(1.0, 0.0, 0.0, 0.0)) && near(s.last().unwrap().color, Color::cmyk(0.0, 0.0, 1.0, 0.2)), "{s:?}");
    assert!(s.iter().all(|s| matches!(s.color, Color::Cmyk { .. }) && s.swatch.is_none()));
    let s = stops(&f[1]);
    assert!(s.iter().all(|s| s.swatch.as_deref() == Some("Ink A")), "{s:?}");
    assert!(s[0].tint.abs() <= Q && (s.last().unwrap().tint - 1.0).abs() <= Q, "{s:?}");
    assert!(near(s.last().unwrap().color, Color::cmyk(0.0, 0.5, 1.0, 0.0)));
    assert!(back.swatch("Ink A").is_some_and(|w| w.spot));
}

/// A page painting with colour spaces `CS0`…: `fills` are `(space, components)`.
fn page_with(spaces: &str, fills: &[(&str, &str)]) -> PdfPage {
    let content: String = fills.iter().enumerate().map(|(i, (cs, c))| format!("/{cs} cs {c} scn {} 0 10 10 re f\n", i * 12)).collect();
    PdfPage { resources: format!("/ColorSpace << {spaces} >>"), ..PdfPage::new(200.0, 50.0, &content) }
}

#[test]
fn device_n_inks_become_spot_swatches_and_process_plates_cmyk() {
    // Gold and Silver → CMYK (0, 0, gold, silver), through a calculator function.
    let f = first_extra(1);
    let func = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 16 >>\nstream\n{ 0 0 4 2 roll }\nendstream";
    // Cyan and Magenta → CMYK (cyan, magenta, 0, 0).
    let process = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 9 >>\nstream\n{ 0 0 }\nendstream";
    let spaces = format!(
        "/CS0 [/DeviceN [/Gold /Silver] /DeviceCMYK {f} 0 R] /CS1 [/DeviceN [/Cyan /Magenta] /DeviceCMYK {} 0 R] /CS2 [/Separation /Black /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>]",
        f + 1
    );
    let page = page_with(&spaces, &[("CS0", "0.3 0"), ("CS0", "0 1"), ("CS0", "0.5 0.5"), ("CS1", "0.2 0.7"), ("CS2", "0.4"), ("CS0", "0 0")]);
    let r = import_with_report(&pdf_with(&[page], &[func, process], None), &ImportOptions::default()).unwrap();
    let d = &r.document;
    let f = fills(d);
    assert_eq!(f.len(), 6);
    assert_eq!(solid(&f[0]).1, Some("Gold"));
    assert!((solid(&f[0]).2 - 0.3).abs() < 1e-6);
    assert_eq!((solid(&f[1]).1, solid(&f[1]).2), (Some("Silver"), 1.0));
    assert!(near(d.swatch("Gold").unwrap().paint.color().unwrap(), Color::cmyk(0.0, 0.0, 1.0, 0.0)));
    assert!(near(d.swatch("Silver").unwrap().paint.color().unwrap(), Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    // Two inks at once can't link to one swatch: RGB, with a warning.
    assert!(matches!(solid(&f[2]), (Color::Rgb { .. }, None, _)));
    assert!(r.warnings.iter().any(|w| w.contains("several inks")), "{:?}", r.warnings);
    // Process plates are CMYK, also as a Separation.
    assert!(near(solid(&f[3]).0, Color::cmyk(0.2, 0.7, 0.0, 0.0)), "{:?}", f[3]);
    assert!(near(solid(&f[4]).0, Color::cmyk(0.0, 0.0, 0.0, 0.4)), "{:?}", f[4]);
    // No ink painting: 0 % of the first.
    assert_eq!((solid(&f[5]).1, solid(&f[5]).2), (Some("Gold"), 0.0));
    assert_eq!(d.swatches.iter().filter(|s| s.spot).count(), 2);
}

/// Colors in a space of process plates alone are CMYK ones and choose the document's color mode as those
/// in DeviceCMYK do. A space with a spot ink or Registration chooses none.
#[test]
fn a_page_painted_in_process_plates_alone_opens_in_cmyk() {
    let two = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 7 >>\nstream\n{ 0 0 }\nendstream";
    let one = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
    let f = first_extra(1);
    for (space, color, want) in [
        (format!("[/DeviceN [/Cyan /Magenta] /DeviceCMYK {f} 0 R]"), "0.2 0.7", ColorMode::Cmyk),
        (format!("[/DeviceN [/Cyan /None] /DeviceCMYK {f} 0 R]"), "0.2 0.7", ColorMode::Cmyk),
        (format!("[/Separation /Black /DeviceCMYK {one}]"), "0.4", ColorMode::Cmyk),
        (format!("[/DeviceN [/Gold /Cyan] /DeviceCMYK {f} 0 R]"), "0.2 0.7", ColorMode::Rgb),
        (format!("[/Separation /Gold /DeviceCMYK {one}]"), "0.4", ColorMode::Rgb),
        (format!("[/Separation /All /DeviceCMYK {one}]"), "0.4", ColorMode::Rgb),
    ] {
        let page = page_with(&format!("/CS0 {space}"), &[("CS0", color)]);
        let back = import(&pdf_with(&[page], &[two], None)).unwrap();
        assert_eq!(fills(&back).len(), 1, "{space}");
        assert_eq!(back.color_mode, want, "{space}");
    }
}

/// An alpha soft mask uses only the opacity of its art (ISO 32000-1, 11.5.2), so the colors in it do not
/// choose the document's color mode. Those in a luminosity mask do.
#[test]
fn the_colors_in_an_alpha_mask_do_not_choose_the_color_mode() {
    let (cmyk, rgb) = ("0 1 0 0 k 0 0 100 50 re f", "1 1 1 rg 0 0 100 50 re f");
    let twice = |art: &str| format!("{art} {art}");
    for (kind, content, mask, want) in [
        ("Alpha", cmyk.to_string(), twice(rgb), ColorMode::Cmyk),
        ("Alpha", rgb.to_string(), twice(cmyk), ColorMode::Rgb),
        ("Luminosity", cmyk.to_string(), twice(rgb), ColorMode::Rgb),
        ("Luminosity", rgb.to_string(), twice(cmyk), ColorMode::Cmyk),
    ] {
        let form =
            super::import_fidelity::stream("/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Group << /S /Transparency /CS /DeviceRGB >>", &mask);
        let resources = format!("/ExtGState << /G0 << /SMask << /Type /Mask /S /{kind} /G {} 0 R >> >> >>", first_extra(1));
        let page = PdfPage { resources, ..PdfPage::new(100.0, 50.0, &format!("/G0 gs {content}")) };
        let back = import(&pdf_with(&[page], &[&form], None)).unwrap();
        assert_eq!(back.color_mode, want, "{kind}, {content}");
    }
}

/// The colors of a luminosity mask that is used inside an alpha mask choose the color mode when the same
/// form is also the art of a luminosity mask, or when art of the page uses the inner mask, and only then.
#[test]
fn a_luminosity_mask_in_an_alpha_mask_chooses_the_color_mode_where_it_is_used_again() {
    use super::import_fidelity::stream;
    let luminosity = first_extra(1);
    let masked = luminosity + 1;
    // The reader gives the CMYK colors of a luminosity mask as grays when the group of its form is in CMYK.
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Group << /S /Transparency /CS /DeviceRGB >>";
    let state = |name: &str, kind: &str, form: usize| format!("/{name} << /SMask << /Type /Mask /S /{kind} /G {form} 0 R >> >>");
    let inner = state("G1", "Luminosity", luminosity);
    let gray = "0.5 g 0 0 100 50 re f";
    let cmyk_art = stream(form, "0 1 0 0 k 0 0 100 50 re f");
    let masked_art = stream(&format!("{form} /Resources << /ExtGState << {inner} >> >>"), &format!("/G1 gs {gray}"));
    let (outer, second) = (state("G0", "Alpha", masked), state("G2", "Luminosity", masked));
    // The form draws with `G1` at the same depth in both masks, so that mask has one cache key in them.
    for (again, want) in [("", ColorMode::Rgb), ("/G2 gs", ColorMode::Cmyk), ("/G1 gs", ColorMode::Cmyk)] {
        let resources = format!("/ExtGState << {outer} {inner} {second} >>");
        let page = PdfPage { resources, ..PdfPage::new(100.0, 50.0, &format!("q /G0 gs {gray} Q {again} {gray}")) };
        let back = import(&pdf_with(&[page], &[&cmyk_art, &masked_art], None)).unwrap();
        assert_eq!(back.color_mode, want, "then drawn with {again:?}");
    }
}

/// A tiling pattern first used in a luminosity mask inside an alpha mask contributes its colors when it
/// fills art on the page, directly or in the cell of another pattern. Each fill counts there, as it does
/// without the mask.
#[test]
fn a_tiling_pattern_in_a_nested_mask_chooses_the_color_mode_where_it_paints_again() {
    use super::import_fidelity::stream;
    let luminosity = first_extra(1);
    let (alpha, cell) = (luminosity + 1, luminosity + 2);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Group << /S /Transparency /CS /DeviceCMYK >>";
    let inner = format!("/Pattern << /P0 {cell} 0 R >>");
    let patterns = format!("/Pattern << /P0 {cell} 0 R /P1 {} 0 R >>", cell + 1);
    let gray = "0.5 g 0 0 100 50 re f";
    let strips = |count: usize| (0..count).map(|i| format!("{} 0 2 50 re f ", i * 3)).collect::<String>();
    // After the repeated fills the importer reuses the cells in the mask without reading them again.
    let fills = strips(20);
    let luminosity_art = stream(&format!("{form} /Resources << {patterns} >>"), &format!("/Pattern cs /P0 scn {fills} /Pattern cs /P1 scn {fills}"));
    let alpha_art = stream(
        &format!("{form} /Resources << /ExtGState << /G1 << /SMask << /Type /Mask /S /Luminosity /G {luminosity} 0 R >> >> >> >>"),
        &format!("/G1 gs {gray}"),
    );
    let cell_art = stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        "0 1 0 0 k 0 0 5 5 re f",
    );
    let outer_cell_art = stream(
        &format!("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << {inner} >>"),
        "/Pattern cs /P0 scn 0 0 15 15 re f",
    );
    for (pattern, count, rgb, want) in [
        ("P0", 0, 0, ColorMode::Rgb),
        ("P0", 1, 0, ColorMode::Cmyk),
        ("P1", 1, 0, ColorMode::Cmyk),
        ("P0", 12, 6, ColorMode::Cmyk),
        ("P1", 12, 6, ColorMode::Cmyk),
        ("P0", 12, 24, ColorMode::Rgb),
        ("P1", 12, 24, ColorMode::Rgb),
    ] {
        for masked in [false, true] {
            let resources = format!("{patterns} /ExtGState << /G0 << /SMask << /Type /Mask /S /Alpha /G {alpha} 0 R >> >> >>");
            let first = if masked { format!("q /G0 gs {gray} Q") } else { String::new() };
            let content = format!("{first} /Pattern cs /{pattern} scn {} 1 0 0 rg {}", strips(count), strips(rgb));
            let page = PdfPage { resources, ..PdfPage::new(100.0, 50.0, &content) };
            let back = import(&pdf_with(&[page], &[&luminosity_art, &alpha_art, &cell_art, &outer_cell_art], None)).unwrap();
            assert_eq!(back.color_mode, want, "{count} fills with {pattern} and {rgb} RGB fills, masked art first: {masked}");
            if masked {
                assert_eq!(back.patterns.len(), 2, "{count} fills with {pattern}: the page and the mask share the swatches");
            }
        }
    }
}

/// A function-based shading that paints in an alpha mask and then on the page chooses the color mode as
/// one that paints on the page alone does.
#[test]
fn a_shading_in_an_alpha_mask_chooses_the_color_mode_where_it_paints_again() {
    use super::import_fidelity::{SHADINGS, stream};
    let _held = SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let f = first_extra(1);
    let (form, function) = (f, f + 1);
    let pattern = format!(
        "<< /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [-1 1 -1 1] /Matrix [50 0 0 50 50 50] /Function {function} 0 R >> >>"
    );
    let patterns = format!("/Pattern << /P0 {} 0 R >>", f + 2);
    let paint = "/Pattern cs /P0 scn 0 0 100 100 re f";
    let mask = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << {patterns} >>"),
        paint,
    );
    let angle = stream("/FunctionType 4 /Domain [-1 1 -1 1] /Range [0 1 0 1 0 1 0 1]", "{ exch atan 360 div 0 0 0 }");
    for (masked, again, want) in [(false, true, ColorMode::Cmyk), (true, true, ColorMode::Cmyk), (true, false, ColorMode::Rgb)] {
        let resources = format!("{patterns} /ExtGState << /G0 << /SMask << /Type /Mask /S /Alpha /G {form} 0 R >> >> >>");
        let gray = if masked { "q /G0 gs 0.5 g 0 0 100 100 re f Q " } else { "" };
        let content = format!("{gray}{}", if again { paint } else { "" });
        let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, &content) };
        let back = import(&pdf_with(&[page], &[&mask, &angle, &pattern], None)).unwrap();
        assert_eq!(back.color_mode, want, "in the mask: {masked}, on the page: {again}");
    }
}

#[test]
fn a_spot_ink_mixed_with_a_process_plate_keeps_its_swatch() {
    // Gold and Cyan → CMYK (cyan, 0, gold, 0): a fill, then an axial shading of Gold 0 to 1 over
    // Cyan at 0.3.
    let space = format!("[/DeviceN [/Gold /Cyan] /DeviceCMYK {} 0 R]", first_extra(1));
    let func = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 17 >>\nstream\n{ exch 0 exch 0 }\nendstream";
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 50 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0.3] /C1 [1 0.3] /N 1 >> /Extend [true true] >>"
    );
    let fill = page_with(&format!("/CS0 {space}"), &[("CS0", "0.5 0.3")]);
    let sh = PdfPage { resources: format!("/Shading << /Sh0 {shading} >>"), ..PdfPage::new(100.0, 50.0, "q 0 0 50 50 re W n /Sh0 sh Q") };
    for (what, page) in [("fill", fill), ("shading", sh)] {
        let r = import_with_report(&pdf_with(&[page], &[func], None), &ImportOptions::default()).unwrap();
        let d = &r.document;
        let gold = d.swatch("Gold").unwrap_or_else(|| panic!("{what}: no Gold swatch"));
        assert!(gold.spot && gold.global, "{what}: Gold is a spot swatch");
        assert!(near(gold.paint.color().unwrap(), Color::cmyk(0.0, 0.0, 1.0, 0.0)), "{what}: {gold:?}");
        assert_eq!(d.swatches.iter().filter(|s| s.spot).count(), 1, "{what}: Cyan is a process plate");
        if what == "fill" {
            // A solid paint can't link to an ink and process plates together.
            assert!(r.warnings.iter().any(|w| w.contains("several inks")), "{what}: {:?}", r.warnings);
            assert!(links(d).iter().all(Option::is_none), "{what}: the art stays RGB");
        }
    }
}

/// A gradient stop of `d`'s only gradient, in paint order.
fn gradient_stops(d: &Document) -> Vec<GradientStop> {
    let mut out = vec![];
    d.walk(|n: &Node| {
        for i in &n.appearance.items {
            if let Paint::Gradient(g) = i.paint() {
                out.extend(g.gradient.stops.iter().cloned());
            }
        }
    });
    out
}

#[test]
fn a_device_n_gradient_of_a_spot_ink_over_a_process_plate_keeps_both_inks() {
    // #3235: an axial shading in [/DeviceN [/Gold /Cyan] /DeviceCMYK …], Gold 0 to 1 over Cyan
    // at 0.3 (ISO 32000-1:2008, 8.6.6.5 and 8.7.4.5.3). Its stops link to Gold, with the cyan
    // plate kept, and PDF export (PDF/X-4 too) writes it again as a DeviceN shading of both inks.
    let space = format!("[/DeviceN [/Gold /Cyan] /DeviceCMYK {} 0 R]", first_extra(1));
    let func = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 17 >>\nstream\n{ exch 0 exch 0 }\nendstream";
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 50 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0.3] /C1 [1 0.3] /N 1 >> /Extend [true true] >>"
    );
    let page = PdfPage { resources: format!("/Shading << /Sh0 {shading} >>"), ..PdfPage::new(100.0, 50.0, "q 0 0 50 50 re W n /Sh0 sh Q") };
    let r = import_with_report(&pdf_with(&[page], &[func], None), &ImportOptions::default()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("several inks")), "{:?}", r.warnings);
    let d = &r.document;
    let stops = gradient_stops(d);
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else { panic!("no gradient: {stops:?}") };
    // Gold at 0 % is cyan alone; Gold at 100 % keeps the cyan plate.
    assert_eq!((first.swatch.as_deref(), first.plates), (None, None), "{first:?}");
    assert!(near(first.color, Color::cmyk(0.3, 0.0, 0.0, 0.0)), "{first:?}");
    assert_eq!(last.swatch.as_deref(), Some("Gold"), "{last:?}");
    assert!((last.tint - 1.0).abs() < 1e-3, "{last:?}");
    let plates = last.plates.unwrap_or_else(|| panic!("no plates: {last:?}"));
    assert!((plates[0] - 0.3).abs() < 1e-3 && plates[1..].iter().all(|p| *p == 0.0), "{plates:?}");
    // The stop looks as the file draws it: cyan and yellow, a green.
    let [r_, g_, b_] = last.color.to_rgb();
    assert!(g_ > r_ && g_ > b_, "{:?}", last.color);
    for standard in [Standard::None, Standard::PdfX4] {
        let mut o = PdfOptions::uncompressed();
        (o.settings.standard, o.settings.compatibility) = (standard, standard.version());
        let text = String::from_utf8_lossy(&export(d, &o).unwrap()).into_owned();
        assert!(text.contains("/DeviceN [/Cyan /Gold]") || text.contains("/DeviceN[/Cyan/Gold]"), "{standard:?}: no DeviceN space of Cyan and Gold");
        assert!(text.contains("/Separation /Gold") || text.contains("/Separation/Gold"), "{standard:?}: Gold has no Separation colorant");
        assert!(text.contains("/C0 [0.3 0]") || text.contains("/C0[0.3 0]"), "{standard:?}: the first stop is cyan alone");
        assert!(text.contains("/C1 [0.3 1]") || text.contains("/C1[0.3 1]"), "{standard:?}: the last stop is cyan and Gold");
    }
}

/// GUARDS: a shading's background that never shows, as the gradient covers the shape: its inks aren't
/// used in the document, so they add no swatch and no warning.
#[test]
fn a_shading_background_that_does_not_show_uses_no_inks() {
    let space = format!("[/DeviceN [/Gold /Cyan] /DeviceCMYK {} 0 R]", first_extra(1));
    let func = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 17 >>\nstream\n{ exch 0 exch 0 }\nendstream";
    // The swatches, and whether a color that mixes inks was noted.
    let opens = |entries: &str| {
        let shading = format!(
            "<< /ShadingType 2 /ColorSpace {space} /Coords [10 0 40 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0.1] /C1 [0 0.8] /N 1 >> {entries} >>"
        );
        let resources = format!("/Pattern << /P0 << /PatternType 2 /Shading {shading} >> >>");
        let page = PdfPage { resources, ..PdfPage::new(100.0, 50.0, "/Pattern cs /P0 scn 0 0 50 50 re f") };
        let r = import_with_report(&pdf_with(&[page], &[func], None), &ImportOptions::default()).unwrap();
        let names: Vec<String> = r.document.swatches.iter().map(|s| s.name.clone()).collect();
        (names, r.warnings.iter().any(|w| w.contains("several inks")))
    };
    let plain = opens("/Extend [true true]");
    assert!(!plain.1);
    assert_eq!(opens("/Extend [true true] /Background [1 0.5]"), plain);
    // Past the ends of this one it shows, and mixes its two inks.
    assert!(opens("/Background [1 0.5]").1);
}

#[test]
fn a_spot_ink_only_between_a_shadings_stops_keeps_its_swatch() {
    // Varnish and Cyan → CMYK (cyan, 0, 0, 0): Varnish draws nothing, so the shading's RGB is one
    // colour and only its ends (Varnish 0) become stops; Varnish rises to 1 at the middle.
    let space = format!("[/DeviceN [/Varnish /Cyan] /DeviceCMYK {} 0 R]", first_extra(1));
    let func = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 18 >>\nstream\n{ exch pop 0 0 0 }\nendstream";
    let half = |a: u8, b: u8| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{a} 0.3] /C1 [{b} 0.3] /N 1 >>");
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 50 0] /Function << /FunctionType 3 /Domain [0 1] /Functions [{} {}] /Bounds [0.5] /Encode [0 1 0 1] >> /Extend [true true] >>",
        half(0, 1),
        half(1, 0)
    );
    let page = PdfPage { resources: format!("/Shading << /Sh0 {shading} >>"), ..PdfPage::new(100.0, 50.0, "q 0 0 50 50 re W n /Sh0 sh Q") };
    let r = import_with_report(&pdf_with(&[page], &[func], None), &ImportOptions::default()).unwrap();
    let d = &r.document;
    let varnish = d.swatch("Varnish").unwrap_or_else(|| panic!("no Varnish swatch: {:?}", d.swatches));
    assert!(varnish.spot && varnish.global, "{varnish:?}");
    // The middle is a stop, though the color there is the color of the ends.
    let stops = gradient_stops(d);
    let [first, middle, last] = stops.as_slice() else { panic!("not three stops: {stops:?}") };
    assert_eq!((first.swatch.as_deref(), middle.swatch.as_deref(), last.swatch.as_deref()), (None, Some("Varnish"), None), "{stops:?}");
    assert!((middle.offset - 0.5).abs() <= Q && (middle.tint - 1.0).abs() <= Q, "{middle:?}");
    assert!(middle.plates.is_some_and(|p| (p[0] - 0.3).abs() <= Q), "{middle:?}");
}

/// A shading of `entries` (its type, coordinates and function) in DeviceN inks Harbor and Berry,
/// which `tint` (a calculator function's program) maps to CMYK, painted on a square and imported.
fn harbor_berry(entries: &str, tint: &str) -> ImportReport {
    let space = format!("[/DeviceN [/Harbor /Berry] /DeviceCMYK {} 0 R]", first_extra(1));
    let func = format!("<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length {} >>\nstream\n{tint}\nendstream", tint.len());
    let resources = format!("/Shading << /Sh0 << {entries} /ColorSpace {space} >> >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "q 0 0 100 100 re W n /Sh0 sh Q") };
    import_with_report(&pdf_with(&[page], &[&func], None), &ImportOptions::default()).unwrap()
}

/// Harbor is cyan and Berry magenta: a mix of the two is not on the RGB line between them.
const CYAN_MAGENTA: &str = "{ 0 0 }";
/// Harbor and Berry are both cyan: a ramp from one to the other is one color.
const BOTH_CYAN: &str = "{ add 0 0 0 }";
const AXIAL: &str = "/ShadingType 2 /Coords [0 0 100 0] /Extend [true true]";

/// A function running straight through the Harbor and Berry tints `points`, at even steps.
fn ink_ramp(points: &[[f32; 2]]) -> String {
    let pieces: Vec<String> = points
        .windows(2)
        .map(|w| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{} {}] /C1 [{} {}] /N 1 >>", w[0][0], w[0][1], w[1][0], w[1][1]))
        .collect();
    let bounds: String = (1..pieces.len()).map(|i| format!("{} ", i as f32 / pieces.len() as f32)).collect();
    format!(
        "/Function << /FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{bounds}] /Encode [{}] >>",
        pieces.join(" "),
        "0 1 ".repeat(pieces.len())
    )
}

/// Asserts that the stops of `r`'s gradient are, in order, these offsets, swatches and tints, with
/// no process plates, and that nothing was read as RGB.
fn assert_linked(r: &ImportReport, want: &[(f32, &str, f32)], what: &str) {
    let stops = gradient_stops(&r.document);
    assert_eq!(stops.len(), want.len(), "{what}: {stops:?}");
    for (s, (offset, ink, tint)) in stops.iter().zip(want) {
        assert!((s.offset - offset).abs() <= Q && (s.tint - tint).abs() <= Q, "{what}: {s:?}");
        assert_eq!((s.swatch.as_deref(), s.plates), (Some(*ink), None), "{what}: {s:?}");
    }
    assert!(!r.warnings.iter().any(|w| w.contains("several inks")), "{what}: {:?}", r.warnings);
}

/// A stitched function of straight pieces through the Harbor and Berry tints `points` at offsets
/// `bounds` (one for each point between the first and the last).
fn ink_ramp_at(bounds: &[f32], points: &[[f32; 2]]) -> String {
    let even = ink_ramp(points);
    let (head, rest) = even.split_once("/Bounds [").unwrap();
    let (_, tail) = rest.split_once(']').unwrap();
    format!("{head}/Bounds [{}]{tail}", bounds.iter().map(|b| format!("{b} ")).collect::<String>())
}

#[test]
fn spot_ink_tints_that_turn_between_samples_have_their_stops_at_the_turns() {
    // Harbor to Berry at 30 %, back to Harbor at 71 % and to Berry: no turn is at a sample, where
    // both inks would paint. With inks of one color, only the tints tell the turns.
    let ramp = ink_ramp_at(&[0.3, 0.71], &[[1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [0.0, 1.0]]);
    for tint in [CYAN_MAGENTA, BOTH_CYAN] {
        let r = harbor_berry(&format!("{AXIAL} {ramp}"), tint);
        assert_linked(&r, &[(0.0, "Harbor", 1.0), (0.3, "Berry", 1.0), (0.71, "Harbor", 1.0), (1.0, "Berry", 1.0)], tint);
    }
}

#[test]
fn spot_ink_tints_that_turn_near_either_end_keep_one_stop_at_the_turn() {
    // A turn can fall outside one sample's bracket, or beside a sample that already fits.
    for offset in [0.029, 0.971, 0.023_125, 0.984_687_5] {
        let ramp = ink_ramp_at(&[offset], &[[1.0, 0.0], [0.0, 1.0], [1.0, 0.0]]);
        for tint in [CYAN_MAGENTA, BOTH_CYAN] {
            let r = harbor_berry(&format!("{AXIAL} {ramp}"), tint);
            assert_linked(&r, &[(0.0, "Harbor", 1.0), (offset, "Berry", 1.0), (1.0, "Harbor", 1.0)], tint);
        }
    }
    // A stitching function for each ink.
    let one = |a: f32, b: f32| {
        let part = |a: f32, b: f32| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{a}] /C1 [{b}] /N 1 >>");
        format!("<< /FunctionType 3 /Domain [0 1] /Bounds [0.984375] /Encode [0 1 0 1] /Functions [{} {}] >>", part(a, b), part(b, a))
    };
    let r = harbor_berry(&format!("{AXIAL} /Function [{} {}]", one(1.0, 0.0), one(0.0, 1.0)), CYAN_MAGENTA);
    assert_linked(&r, &[(0.0, "Harbor", 1.0), (0.984_375, "Berry", 1.0), (1.0, "Harbor", 1.0)], "a function for each ink");
    // A stitching function for one ink, steep to 0 at the end, and an exponential one, read
    // exactly, for the other: each ink's end is read in its own way.
    let steep = format!(
        "<< /FunctionType 3 /Domain [0 1] /Bounds [0.984375] /Encode [0 1 0 1] /Functions [{} {}] >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1 >>", "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>"
    );
    // 0 up to 0.984375 (its input is held to its domain), then 64x - 63 to 1.
    let rising = "<< /FunctionType 2 /Domain [0.984375 1] /C0 [-63] /C1 [1] /N 1 >>";
    let r = harbor_berry(&format!("{AXIAL} /Function [{steep} {rising}]"), CYAN_MAGENTA);
    assert_linked(&r, &[(0.0, "Harbor", 1.0), (0.984_375, "Harbor", 1.0), (1.0, "Berry", 1.0)], "a stitching function for Harbor");
    let r = harbor_berry(&format!("{AXIAL} /Function [{rising} {steep}]"), CYAN_MAGENTA);
    assert_linked(&r, &[(0.0, "Berry", 1.0), (0.984_375, "Berry", 1.0), (1.0, "Harbor", 1.0)], "a stitching function for Berry");
    // Widening the bracket for one turn must still leave the nearby turns their own stops.
    let ramp = ink_ramp_at(&[0.029, 0.041, 0.053, 0.971], &[[1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [0.0, 1.0]]);
    for tint in [CYAN_MAGENTA, BOTH_CYAN] {
        let r = harbor_berry(&format!("{AXIAL} {ramp}"), tint);
        assert_linked(
            &r,
            &[
                (0.0, "Harbor", 1.0),
                (0.029, "Berry", 1.0),
                (0.041, "Harbor", 1.0),
                (0.053, "Berry", 1.0),
                (0.971, "Harbor", 1.0),
                (1.0, "Berry", 1.0),
            ],
            tint,
        );
    }
}

#[test]
fn a_little_of_a_second_spot_ink_at_the_ends_of_a_gradient_is_not_dropped_without_a_warning() {
    // The same tint all along, a steep ramp that starts with 1 % of the other ink, and one with
    // 0.5 % of it along a domain of 0 to 1000.
    let long = ink_ramp_at(&[1000.0 / 64.0], &[[0.995, 0.005], [0.0, 1.0], [0.0, 1.0]]);
    let long = format!("/Domain [0 1000] {}", long.replace("/FunctionType 3 /Domain [0 1]", "/FunctionType 3 /Domain [0 1000]"));
    let short = ink_ramp_at(&[1.0 / 64.0], &[[0.99, 0.01], [0.0, 1.0], [0.0, 1.0]]);
    // An exponential function's ends are read exactly, along however short a domain: 1 % of the
    // other ink here too, at 0 of 0 to 0.001.
    let exact = "/Domain [0 0.001] /Function << /FunctionType 2 /Domain [0 0.001] /Range [0 1 0 1] /C0 [0.99 0.01] /C1 [-989.01 990.01] /N 1 >>";
    for ramp in [ink_ramp(&[[1.0, 0.015], [0.5, 0.015]]), short, long, exact.into()] {
        let r = harbor_berry(&format!("{AXIAL} {ramp}"), CYAN_MAGENTA);
        let stops = gradient_stops(&r.document);
        assert!(stops.first().is_some_and(|s| s.swatch.is_none()), "{stops:?}");
        assert!(r.warnings.iter().any(|w| w.contains("several inks")), "{:?}", r.warnings);
    }
    // The axis ends inside a stitching function's domain, steep but with 1/128 of Harbor still
    // painting: that end is read exactly, so the Harbor tint there is not dropped.
    let inside = format!(
        "<< /FunctionType 3 /Domain [0 2] /Bounds [0.984375] /Encode [0 1 0 1] /Functions [{} {}] >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1 >>", "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [-63.4921875] /N 1 >>"
    );
    let rising = "<< /FunctionType 2 /Domain [0.984375 1] /C0 [-63] /C1 [1] /N 1 >>";
    // Harbor reaches 1/256 at the axis end, then returns that same tint past the next bound.
    let plateau = format!(
        "<< /FunctionType 3 /Domain [0 2] /Bounds [0.984375 1.00048828125] /Encode [0 1 0 1.03125 0 1] /Functions [{} {} {}] >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1 >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.00390625] /N 1 >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0.00390625] /C1 [0.00390625] /N 1 >>"
    );
    // Harbor clamps about 0.000122 before the axis end and keeps a tint of 0.004.
    // The alternate color is constant throughout the gradient.
    let clamped = format!(
        "<< /FunctionType 3 /Domain [0 0.9998779296875] /Bounds [0.984375] /Encode [0 1 0 1] /Functions [{} {}] >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0.625] /C1 [0.625] /N 1 >>", "<< /FunctionType 2 /Domain [0 1] /C0 [0.625] /C1 [0.004] /N 1 >>"
    );
    let floored = clamped.replace("/Domain [0 0.9998779296875]", "/Domain [0 1] /Range [0.004 1]").replace("/C1 [0.004]", "/C1 [0]");
    for (harbor, tint) in [(inside, CYAN_MAGENTA), (plateau, CYAN_MAGENTA), (clamped, "{ pop pop 0 0 0 1 }"), (floored, "{ pop pop 0 0 0 1 }")] {
        let r = harbor_berry(&format!("{AXIAL} /Function [{harbor} {rising}]"), tint);
        let stops = gradient_stops(&r.document);
        assert!(stops.last().is_some_and(|s| s.swatch.is_none()), "{stops:?}");
        assert!(r.warnings.iter().any(|w| w.contains("several inks")), "{:?}", r.warnings);
    }
}

#[test]
fn sampled_stitching_functions_keep_spot_colors_only_at_their_domain_ends() {
    use super::import_fidelity::stream;

    let tint_ref = first_extra(1);
    let sampled_ref = tint_ref + 1;
    let tint = stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", CYAN_MAGENTA);
    let falling = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let harbor = format!("<< /FunctionType 3 /Domain [0 1] /Bounds [0.984375] /Encode [0 1 0 1] /Functions [{sampled_ref} 0 R {falling}] >>");
    let inside = harbor.replace("/FunctionType 3 /Domain [0 1]", "/FunctionType 3 /Domain [0 2]").replace("/C1 [0]", "/C1 [-63.75]");
    let residual = harbor.replace("/C1 [0]", "/C1 [0.001]");
    // Berry is 0 up to 0.984375, then rises to 1: an exponential function, or a stitching one.
    let berry = "<< /FunctionType 2 /Domain [0.984375 1] /C0 [-63] /C1 [1] /N 1 >>".to_owned();
    let stitched_berry = format!(
        "<< /FunctionType 3 /Domain [0 1] /Bounds [0.984375] /Encode [0 1 0 1] /Functions [{} {}] >>",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1 >>", "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>"
    );
    let space = format!("[/DeviceN [/Harbor /Berry] /DeviceCMYK {tint_ref} 0 R]");
    // The sampled sub-function gives full Harbor. For `inside`, Harbor still paints at the
    // shading endpoint because the stitching function continues beyond it.
    let cases = [
        (&harbor, &berry, 2, Some("Berry")),
        (&harbor, &berry, 16_384, Some("Berry")),
        (&harbor, &stitched_berry, 2, Some("Berry")),
        (&harbor, &stitched_berry, 16_384, Some("Berry")),
        (&inside, &stitched_berry, 16_384, None),
        (&residual, &stitched_berry, 2, None),
    ];
    for (harbor, berry, size, swatch) in cases {
        let resources = format!("/Shading << /Sh0 << {AXIAL} /Function [{harbor} {berry}] /ColorSpace {space} >> >>");
        let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "q 0 0 100 100 re W n /Sh0 sh Q") };
        let data = format!("{}>", "FF".repeat(size));
        let sampled = stream(&format!("/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [{size}] /BitsPerSample 8 /Filter /ASCIIHexDecode"), &data);
        let pdf = pdf_with(std::slice::from_ref(&page), &[&tint, &sampled], None);
        let r = import_with_report(&pdf, &ImportOptions::default()).unwrap();
        let stops = gradient_stops(&r.document);
        assert_eq!(stops.last().expect("last stop").swatch.as_deref(), swatch, "{size} {berry}: {stops:?}");
        assert_eq!(r.warnings.iter().any(|w| w.contains("several inks")), swatch.is_none(), "{size} {berry}: {:?}", r.warnings);
    }
}

#[test]
fn a_gradient_in_spot_inks_folds_a_mask_into_its_stops_only_where_it_has_them() {
    use crate::import_shading::fold_stop_opacity;
    let ink = |offset: f32, name: &str, color: Color| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color) };
    let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let painted = |stops: Vec<GradientStop>| {
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None });
        let mut fill = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
        fill.items.retain(|i| matches!(i, AppearanceItem::Fill(_)));
        Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), fill)
    };
    let mask = |offsets: &[f32]| OpacityMask::new(painted(offsets.iter().map(|&t| GradientStop::new(t, Color::gray(t))).collect()), true);
    let inks = painted(vec![ink(0.0, "Harbor", cyan), ink(0.5, "Harbor", cyan), ink(0.5, "Berry", magenta), ink(1.0, "Berry", magenta)]);
    // Every stop keeps its ink, the two at the hard change too.
    let folded = fold_stop_opacity(&inks, &mask(&[0.0, 1.0])).unwrap();
    let [AppearanceItem::Fill(f)] = folded.appearance.items.as_slice() else { panic!("{folded:?}") };
    let Paint::Gradient(g) = &f.paint else { panic!("{f:?}") };
    let names: Vec<_> = g.gradient.stops.iter().map(|s| (s.offset, s.swatch.as_deref())).collect();
    assert_eq!(names, [(0.0, Some("Harbor")), (0.5, Some("Harbor")), (0.5, Some("Berry")), (1.0, Some("Berry"))]);
    assert!(g.gradient.stops[0].opacity > 0.99 && g.gradient.stops[3].opacity < 0.01, "{:?}", g.gradient.stops);
    // A hard change of the mask stays one, at a hard change of the ink and at a single stop.
    let step = OpacityMask::new(
        painted([(0.0, 0.0), (0.5, 0.2), (0.5, 0.8), (1.0, 1.0)].map(|(t, black)| GradientStop::new(t, Color::gray(black))).to_vec()),
        true,
    );
    let one = painted(vec![ink(0.0, "Harbor", cyan), ink(0.5, "Harbor", cyan), ink(1.0, "Berry", magenta)]);
    for content in [&inks, &one] {
        let folded = fold_stop_opacity(content, &step).unwrap();
        let [AppearanceItem::Fill(f)] = folded.appearance.items.as_slice() else { panic!("{folded:?}") };
        let Paint::Gradient(g) = &f.paint else { panic!("{f:?}") };
        let [_, before, after, _] = g.gradient.stops.as_slice() else { panic!("{:?}", g.gradient.stops) };
        assert!(before.swatch.is_some() && after.swatch.is_some() && before.opacity > 0.7 && after.opacity < 0.3, "{before:?} {after:?}");
    }
    // A mask with a stop of its own stays a mask, unless the gradient is in no spot ink.
    assert!(fold_stop_opacity(&inks, &mask(&[0.0, 0.3, 1.0])).is_none());
    let plain = painted(vec![GradientStop::new(0.0, cyan), GradientStop::new(1.0, magenta)]);
    assert!(fold_stop_opacity(&plain, &mask(&[0.0, 0.3, 1.0])).is_some());
}

#[test]
fn a_mix_of_spot_inks_the_color_does_not_show_is_imported_with_a_warning() {
    // Half of each ink at 30 %, in inks of one color: the look is straight from end to end.
    let r = harbor_berry(&format!("{AXIAL} {}", ink_ramp_at(&[0.3], &[[1.0, 0.0], [0.5, 0.5], [0.0, 1.0]])), BOTH_CYAN);
    let stops = gradient_stops(&r.document);
    assert_eq!(stops.iter().map(|s| s.swatch.as_deref()).collect::<Vec<_>>(), [Some("Harbor"), Some("Berry")], "{stops:?}");
    assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
}

#[test]
fn a_gradient_between_two_spot_inks_keeps_both_inks() {
    // #12933: 100 % Harbor to 100 % Berry (ISO 32000-1:2008, 8.6.6.5 and 8.7.4.5). Each end links to
    // its own ink, and PDF export writes the two again as a DeviceN shading.
    let ramp = ink_ramp(&[[1.0, 0.0], [0.0, 1.0]]);
    let radial = "/ShadingType 3 /Coords [50 50 0 50 50 50] /Extend [true true]";
    let by_function = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for (what, kind, r) in [
        ("axial", GradientKind::Linear, harbor_berry(&format!("{AXIAL} {ramp}"), CYAN_MAGENTA)),
        ("radial", GradientKind::Radial, harbor_berry(&format!("{radial} {ramp}"), CYAN_MAGENTA)),
        ("function-based", GradientKind::Linear, harbor_berry_by_function(&by_function, "{ pop dup 1 exch sub exch }", CYAN_MAGENTA)),
    ] {
        assert_linked(&r, &[(0.0, "Harbor", 1.0), (1.0, "Berry", 1.0)], what);
        let d = &r.document;
        assert!(has_gradient(d, kind), "{what}");
        for (name, color) in [("Harbor", Color::cmyk(1.0, 0.0, 0.0, 0.0)), ("Berry", Color::cmyk(0.0, 1.0, 0.0, 0.0))] {
            let ink = d.swatch(name).unwrap_or_else(|| panic!("{what}: no {name} swatch"));
            assert!(ink.spot && ink.global && near(ink.paint.color().unwrap(), color), "{what}: {ink:?}");
        }
        let out = export_with_report(d, &PdfOptions::uncompressed()).unwrap();
        let text = String::from_utf8_lossy(&out.bytes);
        assert!(text.contains("/DeviceN[/Harbor/Berry]"), "{what}: no DeviceN space of both inks");
        assert!(text.contains("/C0[1 0]/C1[0 1]"), "{what}: Harbor falls as Berry rises");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{what}: {:?}", out.warnings);
    }
}

/// [`harbor_berry`], with the shading's own function a calculator function (`program`, from a point
/// to the two tints) that `entries` refers to as the second extra object.
fn harbor_berry_by_function(entries: &str, program: &str, tint: &str) -> ImportReport {
    harbor_berry_by_function_drawn(1, entries, program, tint)
}

/// [`harbor_berry_by_function`], drawn `times` times, each a point further right.
fn harbor_berry_by_function_drawn(times: usize, entries: &str, program: &str, tint: &str) -> ImportReport {
    let f = first_extra(1);
    let domain = entries.split_once("/Domain [").unwrap().1.split_once(']').unwrap().0;
    let calculator = |domain: &str, range: &str, program: &str| {
        format!("<< /FunctionType 4 /Domain [{domain}] /Range [{range}] /Length {} >>\nstream\n{program}\nendstream", program.len())
    };
    let shading = |i: usize| {
        let entries = entries.replace("100 0 0 100 0 0", &format!("100 0 0 100 {i} 0"));
        format!("/Sh{i} << {entries} /ColorSpace [/DeviceN [/Harbor /Berry] /DeviceCMYK {f} 0 R] >> ")
    };
    let resources = format!("/Shading << {}>>", (0..times).map(shading).collect::<String>());
    let content: String = (0..times).map(|i| format!("q 0 0 100 100 re W n /Sh{i} sh Q ")).collect();
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, &content) };
    let extra = [calculator("0 1 0 1", "0 1 0 1 0 1 0 1", tint), calculator(domain, "0 1 0 1", program)];
    import_with_report(&pdf_with(&[page], &[&extra[0], &extra[1]], None), &ImportOptions::default()).unwrap()
}

fn has_gradient(d: &Document, kind: GradientKind) -> bool {
    let mut found = false;
    d.walk(|n: &Node| found |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(g) if g.gradient.kind == kind)));
    found
}

#[test]
fn a_gradient_through_several_spot_inks_has_a_stop_where_its_tints_turn() {
    // Harbor to Berry and back to 40 % Harbor.
    let r = harbor_berry(&format!("{AXIAL} {}", ink_ramp(&[[1.0, 0.0], [0.0, 1.0], [0.4, 0.0]])), CYAN_MAGENTA);
    assert_linked(&r, &[(0.0, "Harbor", 1.0), (0.5, "Berry", 1.0), (1.0, "Harbor", 0.4)], "three stops");
}

#[test]
fn an_alternate_color_visible_only_where_spot_inks_overlap_is_preserved() {
    let ramp = "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1 >>";
    let r = harbor_berry(&format!("{AXIAL} {ramp}"), "{ mul 0 exch 0 0 }");
    let stops = gradient_stops(&r.document);
    let first = stops.first().unwrap().color.to_rgb();
    assert!(stops.iter().any(|s| s.swatch.is_none() && s.color.to_rgb()[1] < first[1] - 0.1), "{stops:?}");
    assert!(r.warnings.iter().any(|w| w.contains("several inks")), "{:?}", r.warnings);
}

#[test]
fn a_sharp_change_between_spot_inks_of_one_color_keeps_both_inks() {
    // The color never changes, only the ink: Harbor up to the middle, then Berry.
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let half = |tints: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{tints}] /C1 [{tints}] /N 1 >>");
    let axial =
        format!("{AXIAL} /Function << /FunctionType 3 /Domain [0 1] /Functions [{} {}] /Bounds [0.5] /Encode [0 1 0 1] >>", half("1 0"), half("0 1"));
    let by_function = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    for (what, r) in [
        ("axial", harbor_berry(&axial, BOTH_CYAN)),
        ("function-based", harbor_berry_by_function(&by_function, "{ pop 0.5 lt { 1 0 } { 0 1 } ifelse }", BOTH_CYAN)),
    ] {
        assert_linked(&r, &[(0.0, "Harbor", 1.0), (0.5, "Harbor", 1.0), (0.5, "Berry", 1.0), (1.0, "Berry", 1.0)], what);
    }
}

#[test]
fn a_function_based_shading_of_one_color_runs_along_the_axis_its_inks_change_along() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    // Harbor 1 - x, Berry x; then Harbor 1 - y, Berry y.
    for (what, program, vertical) in [("across", "{ pop dup 1 exch sub exch }", false), ("up", "{ exch pop dup 1 exch sub exch }", true)] {
        let r = harbor_berry_by_function(&entries, program, BOTH_CYAN);
        assert_linked(&r, &[(0.0, "Harbor", 1.0), (1.0, "Berry", 1.0)], what);
        let mut geoms = vec![];
        r.document
            .walk(|n: &Node| geoms.extend(n.appearance.items.iter().filter_map(|i| if let Paint::Gradient(g) = i.paint() { g.geom } else { None })));
        let [g] = geoms.as_slice() else { panic!("{what}: {geoms:?}") };
        let along = g.end - g.start;
        assert_eq!(along.y.abs() > along.x.abs(), vertical, "{what}: {g:?}");
    }
    // Inks that change along both axes have no one gradient.
    let r = harbor_berry_by_function(&entries, "{ mul dup 1 exch sub exch }", BOTH_CYAN);
    assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
}

#[test]
fn a_periodic_function_based_shading_of_one_color_runs_along_its_ink_axis() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    // Seventeen repeats up the page put every grid point in the same stripe.
    let r = harbor_berry_by_function(&entries, "{ exch pop 17 mul dup truncate sub 0.5 lt { 1 0 } { 0 1 } ifelse }", BOTH_CYAN);
    let mut geoms = vec![];
    r.document
        .walk(|n: &Node| geoms.extend(n.appearance.items.iter().filter_map(|i| if let Paint::Gradient(g) = i.paint() { g.geom } else { None })));
    let [g] = geoms.as_slice() else { panic!("{geoms:?}") };
    let along = g.end - g.start;
    assert!(along.y.abs() > along.x.abs(), "{g:?}");
    let stops = gradient_stops(&r.document);
    assert!(stops.iter().any(|s| s.swatch.as_deref() == Some("Harbor")));
    assert!(stops.iter().any(|s| s.swatch.as_deref() == Some("Berry")));
    assert!(!r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
}

#[test]
fn a_function_based_shading_with_too_many_invisible_ink_changes_keeps_its_color_gradient() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    // Harbor rises along x while invisible Berry alternates 4096 times.
    let r = harbor_berry_by_function(&entries, "{ pop dup 2048 mul dup truncate sub 0.5 lt { 0 } { 1 } ifelse }", "{ pop 0 0 0 }");
    assert!(has_gradient(&r.document, GradientKind::Linear));
    assert!(gradient_stops(&r.document).iter().any(|s| s.swatch.as_deref() == Some("Harbor") && (s.tint - 1.0).abs() <= Q));
    assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
    assert!(r.document.swatch("Berry").is_some_and(|s| s.spot));
    // Berry alone, rising and falling 1024 times without a hard change: 2049 stops.
    let r = harbor_berry_by_function(&entries, "{ pop 1024 mul dup truncate sub 2 mul 1 sub abs 0 exch }", "{ pop 0 0 0 }");
    assert!(has_gradient(&r.document, GradientKind::Linear));
    assert_eq!(gradient_stops(&r.document).len(), 2);
    assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
}

#[test]
fn reading_ink_tints_leaves_enough_evaluations_to_read_the_color() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    // Berry changes 2000 times per shading without changing the color.
    let copies = 10;
    let program = "{ pop dup 1000 mul dup truncate sub 0.5 lt { 0 } { 1 } ifelse }";
    let r = harbor_berry_by_function_drawn(copies, &entries, program, "{ pop 0 0 0 }");
    let mut gradients = 0;
    r.document.walk(|n: &Node| gradients += n.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Gradient(_))).count());
    assert_eq!(gradients, copies, "{:?}", r.warnings);
}

#[test]
fn a_function_based_shading_with_inks_changing_across_its_color_axis_warns() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    // Harbor changes the color along one axis. Berry is invisible and changes across that axis,
    // with no tint on the center line where the stops are read.
    for (program, vertical) in [("{ 0.5 sub abs }", false), ("{ exch 0.5 sub abs }", true)] {
        let r = harbor_berry_by_function(&entries, program, "{ pop 0 0 0 }");
        assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
        let mut geoms = vec![];
        r.document
            .walk(|n: &Node| geoms.extend(n.appearance.items.iter().filter_map(|i| if let Paint::Gradient(g) = i.paint() { g.geom } else { None })));
        let [g] = geoms.as_slice() else { panic!("{geoms:?}") };
        let along = g.end - g.start;
        assert_eq!(along.y.abs() > along.x.abs(), vertical, "{g:?}");
    }
}

#[test]
fn a_conic_function_based_shading_warns_when_ink_tints_change_along_a_ray() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [-1 1 -1 1] /Matrix [50 0 0 50 50 50] /Function {} 0 R", first_extra(1) + 1);
    // Berry is invisible and paints only farther from the center than the stops are read.
    let tint = "{ pop 0 0 0 }";
    let changing = "{ 2 copy exch atan 360 div 3 1 roll dup mul exch dup mul add 0.2 gt { 1 } { 0 } ifelse }";
    let following = "{ exch atan 360 div dup 0.5 lt { 0 } { pop 0 1 } ifelse }";
    for (program, lost) in [(changing, true), (following, false)] {
        let r = harbor_berry_by_function(&entries, program, tint);
        assert!(has_gradient(&r.document, GradientKind::Conic), "{program}");
        assert_eq!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), lost, "{program}: {:?}", r.warnings);
    }
}

#[test]
fn a_conic_across_the_seam_with_too_many_invisible_ink_changes_keeps_its_color_gradient() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Seen from the side, on both sides of the seam: invisible Berry alternates some 1100 times
    // on each, which together are more stops than a gradient may have.
    let entries = format!("/ShadingType 1 /Domain [1 2 -1 1] /Matrix [50 0 0 50 0 50] /Function {} 0 R", first_extra(1) + 1);
    let program = "{ exch atan 360 div dup 2250 mul dup truncate sub 0.5 lt { 1 } { 0 } ifelse }";
    let r = harbor_berry_by_function(&entries, program, "{ pop 0 0 0 }");
    assert!(has_gradient(&r.document, GradientKind::Conic));
    assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
}

#[test]
fn a_diamond_function_based_shading_warns_when_ink_tints_change_along_a_square() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [-1 1 -1 1] /Matrix [50 0 0 50 50 50] /Function {} 0 R", first_extra(1) + 1);
    // Berry is invisible and paints only on the half of the domain away from the stops.
    let tint = "{ pop 0 0 0 }";
    let changing = "{ 2 copy abs exch abs add 2 div 3 1 roll pop 0 lt { 1 } { 0 } ifelse }";
    let following = "{ abs exch abs add 2 div dup 0.5 lt { 0 } { pop 0 1 } ifelse }";
    for (program, lost) in [(changing, true), (following, false)] {
        let r = harbor_berry_by_function(&entries, program, tint);
        assert!(has_gradient(&r.document, GradientKind::Diamond), "{program}");
        assert_eq!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), lost, "{program}: {:?}", r.warnings);
    }
}

#[test]
fn a_function_based_shading_keeps_ink_stops_in_each_piece_that_can_keep_them() {
    let _held = super::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = format!("/ShadingType 1 /Domain [0 1 0 1] /Matrix [100 0 0 100 0 0] /Function {} 0 R", first_extra(1) + 1);
    // Full Harbor to Berry and back, a hard change to half Harbor, then a curved ramp to half Berry.
    // Both pieces have constant color, but only the first can keep its ink tints.
    let program = concat!(
        "{ pop dup 0.5 lt { dup 0.25 lt { 4 mul } { 4 mul 2 exch sub } ifelse dup 1 exch sub exch } ",
        "{ 2 mul 1 sub dup mul 0.5 mul dup 0.5 exch sub exch } ifelse }"
    );
    let r = harbor_berry_by_function(&entries, program, BOTH_CYAN);
    let stops = gradient_stops(&r.document);
    let want = [(0.0, "Harbor", 1.0), (0.25, "Berry", 1.0), (0.5, "Harbor", 1.0), (0.5, "Harbor", 0.5), (1.0, "Berry", 0.5)];
    assert_eq!(stops.len(), want.len(), "{stops:?}");
    for (s, (offset, ink, tint)) in stops.iter().zip(want) {
        assert_eq!(s.swatch.as_deref(), Some(ink), "{s:?}");
        assert!((s.offset - offset).abs() <= Q && (s.tint - tint).abs() <= Q, "{s:?}");
    }
    assert!(r.warnings.iter().any(|w| w.contains("the inks of the stops only")), "{:?}", r.warnings);
}

#[test]
fn a_gradient_that_turns_at_a_mix_of_two_spot_inks_is_rgb_there_with_a_warning() {
    // Half Harbor and 80 % Berry together at the middle: one stop links to one swatch.
    let r = harbor_berry(&format!("{AXIAL} {}", ink_ramp(&[[1.0, 0.0], [0.5, 0.8], [0.0, 1.0]])), CYAN_MAGENTA);
    let stops = gradient_stops(&r.document);
    assert!(stops.iter().any(|s| s.swatch.is_none() && matches!(s.color, Color::Rgb { .. })), "{stops:?}");
    assert!(r.warnings.iter().any(|w| w.contains("several inks")), "{:?}", r.warnings);
    assert!(["Harbor", "Berry"].iter().all(|n| r.document.swatch(n).is_some_and(|s| s.spot)), "both inks are still swatches");
}

#[test]
fn one_gradient_stop_holds_one_spot_ink_with_process_plates_or_registration_alone() {
    let func = "<< /FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 5 >>\nstream\n{pop}\nendstream";
    let names = ["Harbor", "Berry", "Cyan", "All", "None"].map(String::from);
    let space = format!("/CS0 [/DeviceN [/Harbor /Berry /Cyan /All /None] /DeviceCMYK {} 0 R]", first_extra(1));
    let file = craft::pdf::syntax::Pdf::new(pdf_with(&[page_with(&space, &[])], &[func], None)).unwrap();
    let mut c = Colors::new(&file, vec![]);
    let key = {
        use craft::pdf::syntax::object::Object;
        let tint = file.objects().into_iter().find(|o| matches!(o, Object::Stream(s) if s.dict().contains_key(b"FunctionType"))).unwrap();
        format!("{:?}", craft::pdf::interpret::Function::new(&tint).unwrap())
    };
    let space = c.space_of(&format!("ColorSpace(DeviceN(DeviceN {{ tint_transform: {key} }}))"), 5, Some(&names));
    assert_eq!(space, Space::Inks(0));
    for (tints, fits) in [
        ([0.0, 0.0, 0.0, 0.0, 0.0], true),
        ([0.5, 0.0, 0.3, 0.0, 0.0], true),
        ([0.5, 0.1, 0.0, 0.0, 0.0], false),
        ([0.0, 0.0, 0.0, 0.7, 0.0], true),
        ([0.0, 0.0, 0.3, 0.7, 0.0], false),
        ([0.5, 0.0, 0.0, 0.7, 0.0], false),
    ] {
        assert_eq!(c.fits_one_stop(space, &tints), fits, "{tints:?}");
    }
    // A colorant that paints nothing has no tint, and a tint stays within 0 to 1.
    assert_eq!(c.ink_tints(space, &[1.5, -0.5, 0.2, 0.0, 0.9]).as_slice(), [1.0, 0.0, 0.2, 0.0, 0.0]);
    assert!(c.ink_tints(Space::Cmyk, &[0.1, 0.2, 0.3, 0.4]).is_empty());
}

/// The spaces `/CS1` and `/CS2` of two inks (`[/{kind} {a} …]`, `[/{kind} {b} …]`) with the same
/// alternate and tint transform, blue at 100 %: they look the same to the interpreter.
fn blues(kind: &str, a: &str, b: &str) -> String {
    let tint = "/DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>";
    format!("/CS1 [/{kind} {a} {tint}] /CS2 [/{kind} {b} {tint}]")
}

/// The swatch each fill, stroke and type run links to, in paint order (a gradient's: its first
/// stop's).
fn links(d: &Document) -> Vec<Option<String>> {
    let mut out = vec![];
    d.walk(|n: &Node| {
        let runs: Vec<&Paint> = match &n.kind {
            NodeKind::Text(t) => t.runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]).filter(|p| !p.is_none()).collect(),
            _ => vec![],
        };
        for p in n.appearance.items.iter().map(|i| i.paint()).chain(runs) {
            out.push(match p {
                Paint::Solid { swatch, .. } => swatch.clone(),
                Paint::Gradient(g) => g.gradient.stops.first().and_then(|s| s.swatch.clone()),
                _ => None,
            });
        }
    });
    out
}

fn named(names: &[Option<&str>]) -> Vec<Option<String>> {
    names.iter().map(|n| n.map(String::from)).collect()
}

#[test]
fn spot_inks_with_the_same_values_keep_their_own_swatches() {
    // The page's walk names the ink each path is painted in: Blue1 and Blue2 fills, then a fill of
    // Blue1 stroked in Blue2.
    for (kind, a, b) in [("Separation", "/Blue1", "/Blue2"), ("DeviceN", "[/Blue1]", "[/Blue2]")] {
        let content = "/CS1 cs 1 scn 0 0 10 10 re f /CS2 cs 0.5 scn 12 0 10 10 re f /CS2 CS 1 SCN /CS1 cs 1 scn 24 0 10 10 re B";
        let page = PdfPage { resources: format!("/ColorSpace << {} >>", blues(kind, a, b)), ..PdfPage::new(200.0, 50.0, content) };
        let d = import(&pdf(&[page], None)).unwrap();
        assert_eq!(links(&d), named(&[Some("Blue1"), Some("Blue2"), Some("Blue1"), Some("Blue2")]), "{kind}");
        assert!((solid(&fills(&d)[1]).2 - 0.5).abs() < 1e-6, "{kind}: Blue2 keeps its tint");
        for name in ["Blue1", "Blue2"] {
            let sw = d.swatch(name).unwrap_or_else(|| panic!("{kind}: no {name}"));
            assert!(sw.spot && sw.global, "{kind}: {name} is a spot swatch");
            assert!(near(sw.paint.color().unwrap(), Color::rgb(0.0, 0.0, 1.0)), "{kind}: {name}");
        }
    }
}

#[test]
fn inks_with_the_same_values_on_different_pages_keep_their_own_swatches() {
    // Each page names its own ink `/CS0`.
    let page = |ink: &str| {
        let tint = "/DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>";
        PdfPage {
            resources: format!("/ColorSpace << /CS0 [/Separation /{ink} {tint}] >>"),
            ..PdfPage::new(100.0, 50.0, "/CS0 cs 1 scn 0 0 10 10 re f")
        }
    };
    let d = import(&pdf(&[page("Blue1"), page("Blue2")], None)).unwrap();
    assert_eq!(links(&d), named(&[Some("Blue1"), Some("Blue2")]));
    assert_eq!(d.swatches.iter().filter(|s| s.spot).count(), 2);
}

#[test]
fn inks_set_before_a_content_window_ends_reach_the_paths_after_it() {
    // The inks are set in the first 64 KiB window of the content and a path is painted in them
    // two windows later, then a fill in Blue2 after the state saved before the windows is
    // restored.
    let filler = "q Q ".repeat(40_000);
    let content = format!("/CS1 cs 1 scn /CS2 CS 1 SCN q {filler}0 0 10 10 re B Q /CS2 cs 1 scn 12 0 10 10 re f");
    let page = PdfPage { resources: format!("/ColorSpace << {} >>", blues("Separation", "/Blue1", "/Blue2")), ..PdfPage::new(200.0, 50.0, &content) };
    let d = import(&pdf(&[page], None)).unwrap();
    assert_eq!(links(&d), named(&[Some("Blue1"), Some("Blue2"), Some("Blue2")]));
}

#[test]
fn type_in_spot_inks_with_the_same_values_keeps_its_own_ink() {
    // Type filled in Blue1, a black square, type stroked in Blue2: type or its outlines, as the
    // fonts of the machine allow.
    let content =
        "/CS1 cs 1 scn BT /F1 36 Tf 10 50 Td (Ink) Tj ET 0 g 0 0 5 5 re f /CS1 cs 1 scn /CS2 CS 1 SCN BT /F1 36 Tf 1 Tr 10 10 Td (Line) Tj ET";
    let resources = format!(
        "/ColorSpace << {} >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        blues("Separation", "/Blue1", "/Blue2")
    );
    let d = import(&pdf(&[PdfPage { resources, ..PdfPage::new(300.0, 100.0, content) }], None)).unwrap();
    let mut seen = links(&d);
    seen.dedup();
    assert_eq!(seen, named(&[Some("Blue1"), None, Some("Blue2")]));
}

#[test]
fn gradients_in_spot_inks_with_the_same_values_keep_their_own_ink() {
    // A shading in Blue2 drawn by `sh`, then a shading pattern in Blue1 filling a square.
    let shading = |ink: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace [/Separation /{ink} /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] /Coords [0 0 50 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> /Extend [true true] >>"
        )
    };
    let resources = format!("/Shading << /Sh0 {} >> /Pattern << /P0 << /PatternType 2 /Shading {} >> >>", shading("Blue2"), shading("Blue1"));
    let content = "q 0 0 50 50 re W n /Sh0 sh Q /Pattern cs /P0 scn 60 0 50 50 re f";
    let d = import(&pdf(&[PdfPage { resources, ..PdfPage::new(200.0, 50.0, content) }], None)).unwrap();
    let mut stops = vec![];
    d.walk(|n: &Node| {
        for i in &n.appearance.items {
            if let Paint::Gradient(g) = i.paint() {
                stops.push(g.gradient.stops.iter().map(|s| s.swatch.clone()).collect::<Vec<_>>());
            }
        }
    });
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(stops[0].iter().all(|s| s.as_deref() == Some("Blue2")), "{stops:?}");
    assert!(stops[1].iter().all(|s| s.as_deref() == Some("Blue1")), "{stops:?}");
}

#[test]
fn a_color_set_after_a_pattern_is_in_the_ink_of_its_space() {
    // Blue1's space is set, `/P0 scn` names a shading pattern in Blue2, and `1 scn` sets a color
    // without a pattern: the interpreter fills in Blue1, the color space's ink.
    let tint = "/DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>";
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace [/Separation /Blue2 {tint}] /Coords [0 0 50 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>"
    );
    let resources =
        format!("/ColorSpace << {} >> /Pattern << /P0 << /PatternType 2 /Shading {shading} >> >>", blues("Separation", "/Blue1", "/Blue2"));
    let d = import(&pdf(&[PdfPage { resources, ..PdfPage::new(100.0, 50.0, "/CS1 cs /P0 scn 1 scn 0 0 10 10 re f") }], None)).unwrap();
    assert_eq!(links(&d), named(&[Some("Blue1")]));
}

#[test]
fn a_mesh_in_one_of_two_inks_with_the_same_values_keeps_the_ink() {
    // A patch mesh in Plum, which looks the same to the interpreter as Wine: its points keep
    // Plum's CMYK values, and Plum is a spot swatch.
    let tint = "/DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.5 1 0 0] /N 1 >>";
    let data = "000A0A0A250A3F0A5A255A3F5A5A5A5A3F5A255A0A3F0A250AFFFFFFFF>";
    let mesh = format!(
        "<< /ShadingType 6 /ColorSpace [/Separation /Plum {tint}] /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1] /Filter /ASCIIHexDecode /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    );
    let resources = format!("/ColorSpace << /CS1 [/Separation /Wine {tint}] >> /Shading << /Sh0 {} 0 R >>", first_extra(1));
    let d = import(&pdf_with(&[PdfPage { resources, ..PdfPage::new(100.0, 100.0, "/Sh0 sh") }], &[&mesh], None)).unwrap();
    let mut points = vec![];
    d.walk(|n: &Node| {
        if let NodeKind::Mesh(m) = &n.kind {
            points.extend(m.points.iter().map(|p| p.color));
        }
    });
    assert!(!points.is_empty());
    assert!(points.iter().all(|c| near(*c, Color::cmyk(0.5, 1.0, 0.0, 0.0))), "{points:?}");
    assert!(d.swatch("Plum").is_some_and(|s| s.spot));
}

#[test]
fn inks_that_cannot_be_told_apart_import_as_rgb() {
    // Two spaces of other inks with the same alternate and tint transform, on a page with a
    // shading the interpreter can't read: it draws nothing for it, so the page's walk counts one
    // path more than the interpreter draws, and its ink names are left out.
    let tint = "/DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let spaces = format!("/CS0 [/Separation /Tealish {tint}] /CS1 [/Separation /Rubyish {tint}] /CS2 [/Separation /Tealish {tint}]");
    let page = PdfPage {
        resources: format!("/ColorSpace << {spaces} >> /Shading << /Sh0 << /ShadingType 99 >> >>"),
        ..PdfPage::new(200.0, 50.0, "/Sh0 sh /CS0 cs 1 scn 0 0 10 10 re f /CS1 cs 1 scn 12 0 10 10 re f")
    };
    let d = import(&pdf(&[page], None)).unwrap();
    assert_eq!(fills(&d).len(), 2);
    assert!(fills(&d).iter().all(|p| matches!(solid(p), (Color::Rgb { .. }, None, _))), "{:?}", fills(&d));
    assert!(d.swatches.iter().all(|s| !s.spot));
    // The same ink defined twice is still that ink.
    let spaces = format!("/CS0 [/Separation /Tealish {tint}] /CS2 [/Separation /Tealish {tint}]");
    let d = import(&pdf(&[page_with(&spaces, &[("CS2", "0.5")])], None)).unwrap();
    assert_eq!(solid(&fills(&d)[0]).1, Some("Tealish"));
}

#[test]
fn ai_files_read_through_their_pdf_part_keep_inks_with_the_same_values_apart() {
    // A page with an editor's private data, read as a `.ai` is.
    let mut page = page_with(&blues("Separation", "/Blue1", "/Blue2"), &[("CS1", "1"), ("CS2", "1")]);
    page.entries = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into();
    let r = import_with_report(&pdf(&[page], None), &ImportOptions { uncalibrated_rgb: true, ..Default::default() }).unwrap();
    assert_eq!(links(&r.document), named(&[Some("Blue1"), Some("Blue2")]));
}

#[test]
fn inks_with_the_same_values_export_as_separations_of_their_own() {
    let page = page_with(&blues("Separation", "/Blue1", "/Blue2"), &[("CS1", "1"), ("CS2", "0.4")]);
    let d = import(&pdf(&[page], None)).unwrap();
    let out = export(&d, &PdfOptions::uncompressed()).unwrap();
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("/Separation/Blue1") && text.contains("/Separation/Blue2"), "each ink is a separation");
    let back = import(&out).unwrap();
    assert_eq!(links(&back), named(&[Some("Blue1"), Some("Blue2")]));
    assert!((solid(&fills(&back)[1]).2 - 0.4).abs() <= Q);
}

#[test]
fn ink_names_never_clash_with_the_document_swatches() {
    let taken = Document::new(1.0, 1.0).swatches.iter().find(|s| !s.paint.is_none() && s.name != REGISTRATION).unwrap().name.clone();
    let spaces = format!(
        "/CS0 [/Separation /{} /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>]",
        taken.replace(' ', "#20").replace('=', "#3D")
    );
    let d = import(&pdf(&[page_with(&spaces, &[("CS0", "1")])], None)).unwrap();
    let f = fills(&d);
    let (color, link, _) = solid(&f[0]);
    let renamed = format!("{taken} 2");
    assert_eq!(link, Some(renamed.as_str()));
    assert!(near(color, Color::rgb(1.0, 0.0, 0.0)));
    assert!(d.swatch(&renamed).unwrap().spot);
}

/// The inks of a CMYK image in a soft mask's art are noted as inks that go through the color settings in
/// force, as those of its CMYK paints are. Art in RGB, and an image in RGB, note none.
#[test]
fn the_inks_of_an_image_in_a_mask_are_noted() {
    use vectorcraft_doc::cmyk::Inks;
    use vectorcraft_doc::source_icc::watch_inks;
    use vectorcraft_doc::{ImageBlob, ImageObject};

    let file = craft::pdf::syntax::Pdf::new(pdf(&[PdfPage::new(10.0, 10.0, "")], None)).unwrap();
    let mut colors = Colors::new(&file, vec![]);
    let mut png = vec![];
    image::RgbImage::new(1, 1).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let inks = ImageBlob::cmyk_tiff(&Inks::new(1, 1, vec![255, 0, 0, 0]).unwrap()).unwrap();
    let images = [("inks".to_string(), inks), ("rgb".to_string(), ImageBlob::new("image/png", png))].into_iter().collect();
    let image = |key: &str| {
        let xf = kurbo::Affine::IDENTITY;
        let im = ImageObject { key: key.into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        Node::new(NodeId(0), NodeKind::Image(Box::new(im)))
    };
    let square = |c: Color| {
        let look = Appearance::basic(Paint::solid(c), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
    };
    let cases = [(image("inks"), true), (image("rgb"), false), (square(Color::cmyk(1.0, 0.0, 0.0, 0.0)), true), (square(Color::WHITE), false)];
    for (art, holds_inks) in cases {
        let (own, noted) = watch_inks(|| colors.mask_inks(&art, &images));
        assert!(own.is_none(), "the file has no profile");
        assert_eq!(noted.is_some_and(|noted| noted.settings().is_some()), holds_inks, "{:?}", art.kind);
    }
}

#[test]
fn colour_spaces_are_read_from_the_interpreters_debug_form() {
    let pdf = craft::pdf::syntax::Pdf::new(pdf(&[PdfPage::new(10.0, 10.0, "")], None)).unwrap();
    let mut c = Colors::new(&pdf, vec![]);
    for (text, n, want) in [
        ("ColorSpace(DeviceCmyk)", 4, Space::Cmyk),
        ("ColorSpace(DeviceGray)", 1, Space::Gray),
        ("ColorSpace(DeviceRgb)", 3, Space::Rgb),
        ("ColorSpace(ICCBased(ICCColor {..}))", 4, Space::Cmyk),
        ("ColorSpace(ICCBased(ICCColor {..}))", 1, Space::Gray),
        ("ColorSpace(ICCBased(ICCColor {..}))", 3, Space::Profiled),
        ("ColorSpace(Indexed(Indexed { base: ColorSpace(DeviceRgb), present: 2 }))", 1, Space::Rgb),
        ("ColorSpace(Indexed(Indexed { base: ColorSpace(DeviceCmyk), present: 2 }))", 1, Space::Other),
        // The interpreter names the profile fallbacks of a space beside it.
        ("ColorSpace(DeviceRgb, None)", 3, Space::Rgb),
        ("ColorSpace(Indexed(Indexed { base: ColorSpace(DeviceRgb, None), present: 2 }), None)", 1, Space::Rgb),
        ("ColorSpace(Indexed(Indexed { base: ColorSpace(DeviceCmyk, None), present: 2 }), None)", 1, Space::Other),
        ("ColorSpace(Separation(Separation { alternate_space: ColorSpace(DeviceRgb, None), tint_transform: Function(..) }), None)", 1, Space::Rgb),
        ("ColorSpace(Lab(Lab { range: [] }))", 3, Space::Other),
        ("ColorSpace(Separation(Separation { tint_transform: Function(Type2(..)) }))", 1, Space::Other),
        ("ColorSpace(DeviceCmyk)", 3, Space::Other),
    ] {
        assert_eq!(c.space_of(text, n, None), want, "{text}");
    }
    let t = "Color { color_space: ColorSpace(DeviceCmyk), components: [0.101960786, 0.2, 0.3, 0.4], opacity: 1.0 }";
    let (space, comps) = crate::import_color::split_color(t).unwrap();
    assert_eq!((space, comps), ("ColorSpace(DeviceCmyk)", vec![0.101960786, 0.2, 0.3, 0.4]));
    assert_eq!(crate::import_color::split_color("Color { color_space: X, components: [NaN], opacity: 1.0 }"), None);
}

/// A dictionary value the reader can't parse (a name with a broken `#` escape, a number with a
/// stray `-`) is left out when the file's ink spaces are looked for, and the inks after it are found.
#[test]
fn inks_are_found_past_dictionary_values_the_reader_cannot_parse() {
    use craft::pdf::interpret::Function;
    use craft::pdf::syntax::object::{FromBytes, Object};
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>";
    let key = format!("{:?}", Function::new(&Object::from_bytes(tint.as_bytes()).unwrap()).unwrap());
    for junk in ["/#zz", "12-.5"] {
        let page = page_with(&format!("/A {junk} /CS0 [/Separation /Gold /DeviceCMYK {tint}]"), &[("CS0", "1")]);
        // Opened by the reader alone, without the checks of `pages::open`.
        let pdf = craft::pdf::syntax::Pdf::new(pdf(&[page], None)).unwrap();
        let mut c = Colors::new(&pdf, vec![]);
        let space = c.space_of(&format!("ColorSpace(Separation(Separation {{ tint_transform: {key} }}))"), 1, None);
        assert_eq!(space, Space::Inks(0), "{junk}");
        let gold = c.native(space, &[1.0]).unwrap();
        assert_eq!(gold.link, Some(("Gold".to_string(), 1.0)), "{junk}");
        assert!(near(gold.color, Color::cmyk(0.0, 0.0, 1.0, 0.0)), "{junk}: {:?}", gold.color);
    }
}

/// Spot colours defined in Lab can have an ICC Lab profile as their alternate space, `[/ICCBased
/// profile]` with 3 components: the tint transform gives Lab values, which are not RGB (#1032). The
/// profile is told by its `Alternate` (`[/Lab …]`), else by its header's data colour space.
#[test]
fn spot_colours_with_an_icc_lab_alternate_keep_their_lab_values() {
    let f = first_extra(1);
    // A profile's first 20 bytes: size, CMM, version, class, then the data colour space.
    let profile = |head: &str, alternate: &str| format!("<< /N 3 {alternate} /Length {} >>\nstream\n{head}\nendstream", head.len());
    let lab_header = profile("0000none0000spacLab XYZ ", "");
    let lab_alternate = profile("0000none0000spacXYZ XYZ ", "/Alternate [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]");
    let rgb = profile("0000none0000mntrRGB XYZ ", "");
    let tint = |c1: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [{c1}] /N 1 >>");
    let spaces = format!(
        "/CS0 [/Separation /Plum [/ICCBased {f} 0 R] {}] /CS1 [/Separation /Sky [/ICCBased {} 0 R] {}] /CS2 [/Separation /Leafy [/ICCBased {} 0 R] << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.5 0.9 0.1] /N 1 >>]",
        tint("32.9412 45 -18"),
        f + 1,
        tint("51 -26 -45"),
        f + 2
    );
    let page = page_with(&spaces, &[("CS0", "1"), ("CS1", "0.5"), ("CS2", "1")]);
    let d = import(&pdf_with(&[page], &[&lab_header, &lab_alternate, &rgb], None)).unwrap();
    let f = fills(&d);
    assert_eq!(solid(&f[0]).1, Some("Plum"));
    assert!(near(d.swatch("Plum").unwrap().paint.color().unwrap(), Color::lab(32.941, 45.0, -18.0)), "{:?}", d.swatch("Plum"));
    assert_eq!((solid(&f[1]).1, solid(&f[1]).2), (Some("Sky"), 0.5));
    assert!(near(d.swatch("Sky").unwrap().paint.color().unwrap(), Color::lab(51.0, -26.0, -45.0)), "{:?}", d.swatch("Sky"));
    // An RGB profile stays RGB.
    assert!(near(d.swatch("Leafy").unwrap().paint.color().unwrap(), Color::rgb(0.5, 0.9, 0.1)), "{:?}", d.swatch("Leafy"));
}

#[test]
fn rgb_numbers_stand_in_editor_documents_only() {
    // GUARDS: an editor's document keeps its `ICCBased` RGB numbers; a PDF's profile stands.
    let f = first_extra(1);
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::PROPHOTO_RGB).unwrap();
    let hex: String = icc.iter().map(|b| format!("{b:02x}")).collect();
    let profile = format!("<< /N 3 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{hex}>\nendstream", hex.len() + 1);
    let mut page = page_with(&format!("/CS0 [/ICCBased {f} 0 R]"), &[("CS0", "0.2 0.6 0.4")]);
    page.entries = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into();
    let bytes = pdf_with(&[page], &[&profile], None);
    let color = |uncalibrated_rgb| {
        solid(&fills(&import_with_report(&bytes, &ImportOptions { uncalibrated_rgb, ..Default::default() }).unwrap().document)[0]).0
    };
    assert!(near(color(true), Color::rgb(0.2, 0.6, 0.4)), "{:?}", color(true));
    assert!(!near(color(false), Color::rgb(0.2, 0.6, 0.4)), "{:?}", color(false));
}

/// The report tells when colors came in as sRGB numbers, as those in a calibrated RGB space and in
/// Lab do: not for DeviceRGB, for a profile marked as sRGB, or when an editor's document keeps its
/// numbers, which in CalRGB it doesn't.
#[test]
fn colors_read_as_srgb_are_reported() {
    use vectorcraft_color::cms::{self, DISPLAY_P3, SRGB};
    let f = first_extra(1);
    let calibrated = "/CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8] >>]";
    let icc = format!("/CS0 [/ICCBased {f} 0 R]");
    let p3 = cms::icc_bytes(DISPLAY_P3).unwrap().to_vec();
    // The device model field of the profile's header marks it.
    let mut srgb = cms::icc_bytes(SRGB).unwrap().to_vec();
    srgb[52..56].copy_from_slice(b"sRGB");
    for (what, spaces, profile, uncalibrated_rgb, want) in [
        ("an ICC profile", icc.as_str(), &p3, false, true),
        ("CalRGB", calibrated, &p3, false, true),
        ("CalRGB, numbers kept", calibrated, &p3, true, true),
        ("Lab", "/CS0 [/Lab << /WhitePoint [0.9505 1 1.089] >>]", &p3, false, true),
        ("numbers kept", icc.as_str(), &p3, true, false),
        ("the sRGB profile", icc.as_str(), &srgb, false, false),
        ("DeviceRGB", "/CS0 /DeviceRGB", &p3, false, false),
    ] {
        let object = vectorcraft_testkit::pdf::rgb_profile_object(profile);
        let mut page = page_with(spaces, &[("CS0", "0.8 0.3 0.3")]);
        page.entries = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into();
        let bytes = pdf_with(&[page], &[&object], None);
        let read = import_with_report(&bytes, &ImportOptions { uncalibrated_rgb, ..Default::default() }).unwrap();
        assert_eq!(read.srgb_but.is_some(), want, "{what}: {:?}", fills(&read.document));
    }
}

/// Beside colors that came in as sRGB numbers, those of DeviceRGB, through a palette too, of an ink
/// and of several inks over DeviceRGB are told apart, with the ones a gradient's opacity adds between
/// its own. A color in an ICC profile has its own numbers for a document of that profile only, when
/// the profile was looked for.
#[test]
fn the_files_own_rgb_numbers_are_told_from_srgb_ones() {
    use crate::IccDigest;
    use vectorcraft_color::cms::{self, DISPLAY_P3};
    let f = first_extra(1);
    let p3 = cms::icc_bytes(DISPLAY_P3).unwrap().to_vec();
    let leafy = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.7 0.1] /N 1 >>";
    let both = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Length 10 >>\nstream\n{ 0.25 }  \nendstream";
    let spaces = format!(
        "/CS0 [/ICCBased {f} 0 R] /CS1 /DeviceRGB /CS2 [/Separation /Leafy [/ICCBased {f} 0 R] {leafy}] \
         /CS3 [/DeviceN [/Rust /Moss] /DeviceRGB {} 0 R] /CS4 [/Indexed /DeviceRGB 1 <000000336699>]",
        f + 1
    );
    let page = page_with(&spaces, &[("CS0", "0.1 0.9 0.2"), ("CS1", "0.4 0.5 0.6"), ("CS2", "1"), ("CS3", "0.5 0.75"), ("CS4", "1")]);
    let bytes = pdf_with(&[page], &[&vectorcraft_testkit::pdf::rgb_profile_object(&p3), both], None);
    let of = IccDigest::of(&p3);
    let other = IccDigest::of(&p3[1..]);
    for (placed, profile, first) in
        [(true, Some(of), Some(Color::rgb(0.1, 0.9, 0.2))), (true, Some(other), None), (true, None, None), (false, Some(of), None)]
    {
        let read = import_with_report(&bytes, &ImportOptions { placed, ..Default::default() }).unwrap();
        let numbers = read.srgb_but.unwrap();
        let colors: Vec<Color> = fills(&read.document).iter().map(|p| solid(p).0).collect();
        let kept: Vec<Option<Color>> = colors.iter().map(|c| numbers.of(c, profile)).collect();
        let mut want: Vec<Option<Color>> = colors.iter().copied().map(Some).collect();
        want[0] = first;
        assert_eq!((kept.len(), &kept), (5, &want), "{placed} {profile:?}");
    }

    let pdf = craft::pdf::syntax::Pdf::new(bytes).unwrap();
    let mut c = Colors::new(&pdf, vec![]);
    let stop = |c: &mut Colors<'_>, space, offset, rgb| GradientStop::new(offset, c.interpreted(space, &[], rgb));
    let device = [stop(&mut c, Space::Rgb, 0.0, [0.2, 0.0, 0.0]), stop(&mut c, Space::Rgb, 1.0, [0.6, 0.0, 0.0])];
    let calibrated = [stop(&mut c, Space::Other, 0.0, [0.0, 0.2, 0.0]), stop(&mut c, Space::Other, 1.0, [0.0, 0.6, 0.0])];
    let mut mixed = [GradientStop::new(0.5, Color::rgb(0.4, 0.0, 0.0)), GradientStop::new(0.5, Color::rgb(0.0, 0.4, 0.0))];
    c.note_mixed(&Gradient::new(GradientKind::Linear, device.to_vec()), &mut mixed[..1]);
    c.note_mixed(&Gradient::new(GradientKind::Linear, calibrated.to_vec()), &mut mixed[1..]);
    let numbers = c.srgb_but(|| None).unwrap();
    assert_eq!(mixed.map(|s| numbers.of(&s.color, None).is_some()), [true, false]);
}

/// The background that a shading in an ICC profile shows past its ends has its own numbers for a
/// document of that profile, as the shading's colors do.
#[test]
fn a_shadings_background_keeps_its_own_numbers_in_a_profile() {
    use crate::IccDigest;
    use vectorcraft_color::cms::{self, DISPLAY_P3};
    let p3 = cms::icc_bytes(DISPLAY_P3).unwrap().to_vec();
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace [/ICCBased {} 0 R] /Coords [10 0 40 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.2 0.3 0.4] \
         /C1 [0.7 0.6 0.5] /N 1 >> /Background [0.1 0.9 0.2] >>",
        first_extra(1)
    );
    let resources = format!("/Pattern << /P0 << /PatternType 2 /Shading {shading} >> >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 50.0, "/Pattern cs /P0 scn 0 0 50 50 re f") };
    let bytes = pdf_with(&[page], &[&vectorcraft_testkit::pdf::rgb_profile_object(&p3)], None);
    let read = import_with_report(&bytes, &ImportOptions { placed: true, ..Default::default() }).unwrap();
    let mut solids = vec![];
    let color = |i: &AppearanceItem| if let Paint::Solid { color, .. } = i.paint() { Some(*color) } else { None };
    read.document.layers.iter().for_each(|l| l.walk(&mut |n| solids.extend(n.appearance.items.iter().filter_map(color))));
    let numbers = read.srgb_but.unwrap();
    let own: Vec<Option<Color>> = solids.iter().map(|c| numbers.of(c, Some(IccDigest::of(&p3)))).collect();
    assert_eq!(own, [Some(Color::rgb(0.1, 0.9, 0.2))], "{solids:?}");
}

/// Colors of the file that come in as the same sRGB numbers keep their own, in either order: one in
/// DeviceRGB beside one in an ICC profile or of a Lab space, and two that a profile puts outside
/// sRGB. The document has them equal, and the one they are told apart in differs by less than any
/// output shows. A PDF that isn't placed has no such document.
#[test]
fn colors_that_come_in_the_same_keep_their_own_numbers() {
    use crate::IccDigest;
    use vectorcraft_color::cms::{self, DISPLAY_P3};
    let p3 = cms::icc_bytes(DISPLAY_P3).unwrap().to_vec();
    let of = Some(IccDigest::of(&p3));
    let spaces =
        format!("/CS0 [/ICCBased {} 0 R] /CS1 /DeviceRGB /CS2 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-128 127 -128 127] >>]", first_extra(1));
    let read = |paints: &[(&str, &str)], placed: bool| {
        let bytes = pdf_with(&[page_with(&spaces, paints)], &[&vectorcraft_testkit::pdf::rgb_profile_object(&p3)], None);
        let read = import_with_report(&bytes, &ImportOptions { placed, ..Default::default() }).unwrap();
        let colors = |doc: &Document| -> Vec<Color> { fills(doc).iter().map(|p| solid(p).0).collect() };
        let plain = colors(&read.document);
        assert!(plain.len() == paints.len() && plain.iter().all(|c| *c == plain[0]), "{paints:?}: {plain:?}");
        assert_eq!(read.apart.is_some(), placed && paints.len() > 1, "{paints:?}");
        (read.apart.map_or(plain, |doc| colors(&doc)), read.srgb_but.unwrap())
    };
    let calibrated = Color::rgb(0.5, 0.6, 0.4);
    for (space, comps, own) in [("CS0", "0.5 0.6 0.4", Some(calibrated)), ("CS2", "60 20 -10", None)] {
        let (alone, _) = read(&[(space, comps)], true);
        let Color::Rgb { r, g, b } = alone[0] else { panic!("{alone:?}") };
        let same = format!("{r} {g} {b}");
        let (first, second) = ((space, comps), ("CS1", same.as_str()));
        for paints in [[first, second], [second, first]] {
            let at = usize::from(paints[0] != first);
            let (colors, numbers) = read(&paints, true);
            assert!(colors.len() == 2 && colors.iter().all(|c| near(*c, alone[0])), "{paints:?}: {colors:?}");
            assert_eq!((numbers.of(&colors[at], of), numbers.of(&colors[at], None)), (own, None), "{paints:?}");
            assert_eq!([of, None].map(|profile| numbers.of(&colors[1 - at], profile)), [Some(alone[0]); 2], "{paints:?}");
            assert_eq!(read(&paints, false).0, [alone[0]; 2], "{paints:?}");
        }
    }
    let (colors, numbers) = read(&[("CS0", "0 1 0"), ("CS0", "0.02 1 0"), ("CS0", "0 1 0")], true);
    let kept: Vec<_> = colors.iter().map(|c| numbers.of(c, of)).collect();
    assert_eq!(kept, [Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.02, 1.0, 0.0), Color::rgb(0.0, 1.0, 0.0)].map(Some));
}

/// A gradient in an ICC profile has a stop where its numbers there turn or jump, though all of it is
/// one color in sRGB. One where they do at more places than it takes stops for has its two ends, as
/// in a PDF that isn't placed.
#[test]
fn a_profiled_gradient_has_stops_where_its_color_changes_outside_srgb() {
    use crate::IccDigest;
    use vectorcraft_color::cms::{self, DISPLAY_P3};
    let p3 = cms::icc_bytes(DISPLAY_P3).unwrap().to_vec();
    let of = Some(IccDigest::of(&p3));
    let half = |a: f32, b: f32| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{a} 1 0] /C1 [{b} 1 0] /N 1 >>");
    let axial = |first: String, second: String| {
        format!("{AXIAL} /Function << /FunctionType 3 /Domain [0 1] /Functions [{first} {second}] /Bounds [0.5] /Encode [0 1 0 1] >>")
    };
    // 41 steps.
    let step = "{ 20.6 mul dup truncate sub 0.5 lt { 0 } { 0.3 } ifelse 1 0 }";
    let steps = format!("<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Length {} >>\nstream\n{step}\nendstream", step.len());
    let stepped = format!("{AXIAL} /Function {} 0 R", first_extra(1) + 1);
    let read = |entries: &str, placed: bool| {
        let resources = format!("/Shading << /Sh0 << {entries} /ColorSpace [/ICCBased {} 0 R] >> >>", first_extra(1));
        let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "q 0 0 100 100 re W n /Sh0 sh Q") };
        let bytes = pdf_with(&[page], &[&vectorcraft_testkit::pdf::rgb_profile_object(&p3), &steps], None);
        import_with_report(&bytes, &ImportOptions { placed, ..Default::default() }).unwrap()
    };
    for (what, entries, want) in [
        ("a turn", axial(half(0.0, 0.3), half(0.3, 0.0)), vec![(0.0, 0.0), (0.5, 0.3), (1.0, 0.0)]),
        ("a jump", axial(half(0.0, 0.0), half(0.3, 0.3)), vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.3), (1.0, 0.3)]),
        ("many jumps", stepped, vec![(0.0, 0.0), (1.0, 0.3)]),
    ] {
        let report = read(&entries, true);
        // The document without the profile has the one color, at the ends.
        assert_eq!(gradient_stops(&report.document).iter().map(|s| s.offset).collect::<Vec<_>>(), [0.0, 1.0], "{what}");
        let numbers = report.srgb_but.unwrap();
        let stops = gradient_stops(&report.apart.unwrap());
        assert_eq!(stops.len(), want.len(), "{what}: {stops:?}");
        for (stop, (offset, r)) in stops.iter().zip(want) {
            assert!((stop.offset - offset).abs() < 1e-3, "{what}: {stops:?}");
            assert!(near(stop.color, Color::rgb(0.0, 1.0, 0.0)), "{what}: {stops:?}");
            assert_eq!(numbers.of(&stop.color, of), Some(Color::rgb(r, 1.0, 0.0)), "{what}: {stops:?}");
        }
        assert_eq!(gradient_stops(&read(&entries, false).document).len(), 2, "{what}");
    }
}

/// Different colors with the same sRGB numbers come in apart, but with the same 8-bit values: 0.1, 0.3,
/// 0.5, 0.7 and 0.9 lie halfway between two of them.
#[test]
fn colors_kept_apart_have_the_same_8_bit_values() {
    let pdf = craft::pdf::syntax::Pdf::new(pdf(&[PdfPage::new(10.0, 10.0, "")], None)).unwrap();
    let mut c = Colors::new(&pdf, vec![]);
    c.rgb_apart = true;
    let bytes = |c: Color| c.to_rgb().map(|v| (v * 255.0).round() as u8);
    for (rgb, free) in [([0.1, 0.3, 0.5], 3u8), ([0.7, 0.9, 0.7], 3), ([0.0, 1.0, 0.0], 2), ([0.0, 1.0, 1.0], 1), ([0.999, 1.0, 1.0], 1)] {
        let plain = c.interpreted(Space::Rgb, &[], rgb);
        let mut seen = vec![plain];
        // As many as the numbers that aren't full leave room for.
        for n in 0..64 * free {
            let color = c.interpreted(Space::Profiled, &[f32::from(n) / 200.0, 0.5, 0.5], rgb);
            assert_eq!(bytes(color), bytes(plain), "{rgb:?} {n}");
            assert!(!seen.contains(&color), "{rgb:?} {n}: {color:?}");
            seen.push(color);
        }
    }
}

/// Many colors in a profile that come in as the same sRGB numbers keep their own, also when they are
/// painted again. Past the most that are told apart, a color has the numbers of the nearest one, not
/// those of the first. A color that isn't in the profile then has numbers of its own, or is read from
/// sRGB.
#[test]
fn many_colors_that_come_in_the_same_keep_their_own_numbers() {
    let pdf = craft::pdf::syntax::Pdf::new(pdf(&[PdfPage::new(10.0, 10.0, "")], None)).unwrap();
    let of = Some(IccDigest::of(b"a profile"));
    let own = |full: [f32; 3], n: u16| if full[0] < 1.0 { [f32::from(n) / 1000.0, 1.0, 0.0] } else { [1.0, 1.0, f32::from(n) / 1000.0] };
    let color = |[r, g, b]: [f32; 3]| Some(Color::rgb(r, g, b));
    // One number of three that isn't full leaves room for 65 colors.
    for (rgb, count, last) in [([0.0, 1.0, 0.0], 200u16, 199), ([1.0, 1.0, 0.0], 70, 64)] {
        for (space, comps, want) in
            [(Space::Rgb, None, color(rgb)), (Space::Other, None, None), (Space::Profiled, Some(own(rgb, 3)), color(own(rgb, 3)))]
        {
            let mut c = Colors::new(&pdf, vec![]);
            c.rgb_apart = true;
            let mut read = |n: u16| c.interpreted(Space::Profiled, &own(rgb, n), rgb);
            let colors: Vec<Color> = (0..count).map(&mut read).collect();
            let again: Vec<Color> = (0..count).map(&mut read).collect();
            assert_eq!(colors, again);
            let other = c.interpreted(space, comps.as_ref().map_or(&[][..], |comps| &comps[..]), rgb);
            let late = c.interpreted(Space::Profiled, &own(rgb, 0), rgb);
            let numbers = c.srgb_but(|| of).unwrap();
            assert_eq!(numbers.of(&other, of), want, "{rgb:?} {space:?}");
            // Without room, a color in another space takes the numbers of the first one, which then has
            // those of the next.
            let replaced = last + 1 < count && space != Space::Profiled;
            assert_eq!(numbers.of(&late, of), color(own(rgb, u16::from(replaced))), "{rgb:?} {space:?}");
            let kept: Vec<_> = colors.iter().map(|c| numbers.of(c, of)).collect();
            let mut wanted: Vec<_> = (0..count).map(|n| color(own(rgb, n.min(last)))).collect();
            if replaced {
                wanted[0] = want;
            }
            assert_eq!(kept, wanted, "{rgb:?} {space:?}");
            let back: Vec<_> = colors.iter().map(|c| Some(numbers.moved_back(c))).collect();
            assert_eq!(back, vec![color(rgb); usize::from(count)], "{rgb:?} {space:?}");
        }
    }
}

/// The profile of a PDF's colors is the document's when only bytes past the size its header gives
/// differ, so the colors have their own numbers there.
#[test]
fn colors_in_a_padded_profile_keep_their_numbers_in_the_profile_it_pads() {
    let p3 = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::DISPLAY_P3).unwrap().to_vec();
    let padded = [&p3[..], &[0; 3]].concat();
    let f = first_extra(1);
    let page = page_with(&format!("/CS0 [/ICCBased {f} 0 R] /CS1 [/ICCBased {} 0 R]", f + 1), &[("CS0", "0.1 0.9 0.2"), ("CS1", "0.2 0.3 0.4")]);
    let profiles = [&padded, &p3].map(|icc| vectorcraft_testkit::pdf::rgb_profile_object(icc));
    let bytes = pdf_with(&[page], &[&profiles[0], &profiles[1]], None);
    let read = import_with_report(&bytes, &ImportOptions { placed: true, ..Default::default() }).unwrap();
    let numbers = read.srgb_but.unwrap();
    let own: Vec<_> = fills(&read.document).iter().map(|p| numbers.of(&solid(p).0, Some(IccDigest::of(&p3)))).collect();
    assert_eq!(own, [Some(Color::rgb(0.1, 0.9, 0.2)), Some(Color::rgb(0.2, 0.3, 0.4))]);
}

/// Art that isn't put in a profile loses a stop that only its numbers in the file's profile set apart,
/// where its opacity is on the line between its neighbors. A bend, a hard change and a gentle curve
/// of opacity keep the stops that make them.
#[test]
fn a_stop_that_changes_nothing_goes_when_colors_move_back() {
    let pdf = craft::pdf::syntax::Pdf::new(pdf(&[PdfPage::new(10.0, 10.0, "")], None)).unwrap();
    let mut c = Colors::new(&pdf, vec![]);
    c.rgb_apart = true;
    let colors = [0.25, 0.75].map(|v| c.interpreted(Space::Profiled, &[v, 0.5, 0.5], [0.5, 0.25, 0.75]));
    assert_ne!(colors[0], colors[1]);
    let numbers = c.srgb_but(|| None).unwrap();
    let moved_back = |opacity: &[(f32, f32)]| {
        let stops = opacity.iter().enumerate().map(|(k, &(offset, opacity))| GradientStop { opacity, ..GradientStop::new(offset, colors[k % 2]) });
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.collect()))));
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut node = Node::path(NodeId(1), square, Appearance::basic(paint, Paint::None, 0.0));
        numbers.move_back(&mut node);
        let fill = node.appearance.items.iter().find_map(|i| if let AppearanceItem::Fill(f) = i { Some(f.paint.clone()) } else { None });
        let Some(Paint::Gradient(g)) = fill else { panic!("{node:?}") };
        assert!(g.gradient.stops.iter().all(|s| s.color == g.gradient.stops[0].color), "{:?}", g.gradient.stops);
        g.gradient
    };
    for (what, opacity, want) in [
        ("even", vec![(0.0, 1.0), (0.5, 1.0), (1.0, 1.0)], 2),
        ("on the line", vec![(0.0, 0.0), (0.3, 0.3), (0.6, 0.6), (1.0, 1.0)], 2),
        ("rounded", vec![(0.0, 0.0), (0.5, 0.501), (1.0, 1.0)], 2),
        ("a bend", vec![(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)], 3),
        ("a hard change", vec![(0.0, 1.0), (0.5, 1.0), (0.5, 0.0), (1.0, 0.0)], 4),
    ] {
        assert_eq!(moved_back(&opacity).stops.len(), want, "{what}");
    }
    // Each stop is within the slack of the line between its neighbors.
    let curve: Vec<(f32, f32)> = (0..=40u8).map(|k| f32::from(k) / 40.0).map(|t| (t, t * t)).collect();
    let kept = moved_back(&curve);
    assert!(kept.stops.len() < curve.len());
    for (offset, opacity) in curve {
        assert!((kept.sample(offset).1 - opacity).abs() < 0.003, "{offset}: {kept:?}");
    }
}

/// The stop that a mask adds to a gradient in an ICC profile has the numbers in that profile halfway
/// between those of its neighbors, and a color with the same sRGB numbers keeps its own.
#[test]
fn a_stop_that_opacity_adds_to_a_profiled_gradient_has_its_numbers_in_the_profile() {
    use crate::IccDigest;
    use crate::import_shading::{fold_stop_opacity, note_added_stops};
    let digest = IccDigest::of(b"a profile");
    let pdf = craft::pdf::syntax::Pdf::new(pdf(&[PdfPage::new(10.0, 10.0, "")], None)).unwrap();
    let mut c = Colors::new(&pdf, vec![]);
    c.rgb_apart = true;
    let device = c.interpreted(Space::Rgb, &[], [0.5, 0.0, 0.25]);
    let painted = |stops: Vec<GradientStop>| {
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        g.geom = Some(GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None });
        let mut fill = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
        fill.items.retain(|i| matches!(i, AppearanceItem::Fill(_)));
        Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), fill)
    };
    let ends = [(0.0, [0.75, 0.25, 0.5], [1.0, 0.0, 0.5]), (1.0, [0.25, 0.5, 0.0], [0.0, 0.0, 0.0])];
    let ends = ends.map(|(offset, comps, rgb)| GradientStop::new(offset, c.interpreted(Space::Profiled, &comps, rgb)));
    let mask = OpacityMask::new(painted([0.0, 0.5, 1.0].map(|t| GradientStop::new(t, Color::gray(t))).to_vec()), true);
    let gradient = painted(ends.to_vec());
    let mut folded = fold_stop_opacity(&gradient, &mask).unwrap();
    note_added_stops(&gradient, &mut folded, &mut c);
    let Some(Paint::Gradient(g)) = folded.appearance.items.first().map(AppearanceItem::paint) else { panic!("{folded:?}") };
    let stops: Vec<Color> = g.gradient.stops.iter().map(|s| s.color).collect();
    let numbers = c.srgb_but(|| Some(digest)).unwrap();
    let kept: Vec<_> = stops.iter().map(|c| numbers.of(c, Some(digest))).collect();
    assert_eq!(kept, [Color::rgb(0.75, 0.25, 0.5), Color::rgb(0.5, 0.375, 0.25), Color::rgb(0.25, 0.5, 0.0)].map(Some));
    assert!(near(stops[1], device), "{stops:?}");
    assert_eq!(numbers.of(&device, Some(digest)), Some(device));
}

/// The space the scan of a page holding colour spaces `spaces` finds for a Gold Separation (tint
/// transform [`GOLD_TINT`]).
fn gold_space(spaces: &str) -> Space {
    use craft::pdf::interpret::Function;
    use craft::pdf::syntax::object::{FromBytes, Object};
    let key = format!("{:?}", Function::new(&Object::from_bytes(GOLD_TINT.as_bytes()).unwrap()).unwrap());
    let pdf = craft::pdf::syntax::Pdf::new(pdf(&[page_with(spaces, &[])], None)).unwrap();
    Colors::new(&pdf, vec![]).space_of(&format!("ColorSpace(Separation(Separation {{ tint_transform: {key} }}))"), 1, None)
}

const GOLD_TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>";

/// The scan for ink spaces looks 32 levels into an object and no deeper.
#[test]
fn ink_spaces_nested_past_the_scan_depth_are_not_found() {
    let gold = format!("[/Separation /Gold /DeviceCMYK {GOLD_TINT}]");
    let nested = |levels: usize| format!("/A {}{gold}{}", "[".repeat(levels), "]".repeat(levels));
    assert_eq!(gold_space(&nested(20)), Space::Inks(0));
    assert_eq!(gold_space(&nested(40)), Space::Other);
}

/// The scan keeps 4,096 ink spaces: a space after that many others is not found.
#[test]
fn ink_spaces_past_the_scan_count_are_not_found() {
    let filler = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let spaces = |n: usize| -> String {
        let fillers: String = (0..n).map(|i| format!("[/Separation /Ink{i} /DeviceCMYK {filler}]")).collect();
        format!("/A [{fillers}[/Separation /Gold /DeviceCMYK {GOLD_TINT}]]")
    };
    assert_eq!(gold_space(&spaces(4095)), Space::Inks(4095));
    assert_eq!(gold_space(&spaces(4096)), Space::Other);
}

/// A one-ink image of more pixels than a CMYK image may have is refused before its samples are
/// decoded; the same samples read at a smaller size are not.
#[test]
fn one_ink_images_past_the_pixel_cap_are_refused() {
    use std::io::Write;
    let side = u32::try_from(vectorcraft_doc::cmyk::MAX_CMYK_PIXELS.isqrt() + 1).unwrap();
    assert!(u64::from(side).pow(2) > vectorcraft_doc::cmyk::MAX_CMYK_PIXELS);
    let row = (side as usize).div_ceil(8);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&vec![0u8; row * side as usize]).unwrap();
    let hex: String = z.finish().unwrap().iter().map(|b| format!("{b:02x}")).collect();
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent 1 /ColorSpace [/Separation /Gold /DeviceCMYK {GOLD_TINT}] /Filter [/ASCIIHexDecode /FlateDecode] /Length {} >>\nstream\n{hex}>\nendstream",
        hex.len() + 1
    );
    let file = craft::pdf::syntax::Pdf::new(pdf_with(&[PdfPage::new(10.0, 10.0, "")], &[&image], None)).unwrap();
    let st = file
        .objects()
        .into_iter()
        .find_map(|o| match o {
            craft::pdf::syntax::object::Object::Stream(s) if s.dict().contains_key(b"Width") => Some(s),
            _ => None,
        })
        .unwrap();
    assert_eq!(crate::import_image::tint_gray(&st, None, side, side).map(|g| g.len()), Err(crate::import_image::UNREAD_TINTS));
    assert_eq!(crate::import_image::tint_gray(&st, None, 16, 2), Ok(vec![255; 32]));
}

#[test]
fn cmyk_in_one_icc_profile_tags_the_document_with_it() {
    // GUARDS: CMYK colours in `ICCBased` spaces of one profile show through it, the document is
    // tagged with it, and its bytes stay with the document.
    use vectorcraft_color::cms;
    let icc = made_up_cmyk_profile("Tagged Test");
    let f = first_extra(1);
    let numbers = "0.15 0.85 0.35 0.05";
    let page = page_with(&format!("/CS0 [/ICCBased {f} 0 R]"), &[("CS0", numbers), ("DeviceCMYK", numbers)]);
    let r = import_with_report(&pdf_with(&[page], &[&cmyk_profile_object(&icc)], None), &ImportOptions::default()).unwrap();
    let d = r.document;
    let name = d.color_profiles.cmyk.clone().expect("tagged with the file's CMYK profile");
    assert_eq!(cms::icc_bytes(&name).unwrap().as_ref(), icc.as_slice(), "the document's profile is the file's");
    assert!(d.color_profiles.rgb.is_none());
    // The numbers stay; they show through the file's profile, not the working space.
    let color = solid(&fills(&d)[0]).0;
    assert!(near(color, Color::cmyk(0.15, 0.85, 0.35, 0.05)), "{color:?}");
    let tagged = cms::for_document(None, Some(&name)).display_rgb(&color);
    let working = cms::Cms::default().display_rgb(&color);
    assert!(tagged.iter().zip(working).any(|(a, b)| (a - b).abs() > 0.02), "{tagged:?} vs {working:?}");
    // The document owns the profile: it lasts as long as the document or a copy of it.
    let copy = d.clone();
    drop(d);
    assert!(cms::profile(&name).is_some());
    drop(copy);
    assert!(cms::profile(&name).is_none(), "nothing else keeps the file's profile");
}

#[test]
fn cmyk_without_one_icc_profile_leaves_the_document_untagged() {
    // GUARDS: DeviceCMYK alone, or `ICCBased` spaces of different profiles, don't tag the document.
    let f = first_extra(1);
    let numbers = "0.15 0.85 0.35 0.05";
    let device = page_with("", &[("DeviceCMYK", numbers)]);
    let d = import(&pdf_with(&[device], &[], None)).unwrap();
    assert!(d.color_profiles.cmyk.is_none());
    let (a, b) = (made_up_cmyk_profile("Mixed Test1"), made_up_cmyk_profile("Mixed Test2"));
    let page = page_with(&format!("/CS0 [/ICCBased {f} 0 R] /CS1 [/ICCBased {} 0 R]", f + 1), &[("CS0", numbers), ("CS1", numbers)]);
    let r = import_with_report(&pdf_with(&[page], &[&cmyk_profile_object(&a), &cmyk_profile_object(&b)], None), &ImportOptions::default()).unwrap();
    assert!(r.document.color_profiles.cmyk.is_none());
    assert!(r.warnings.iter().any(|w| w == crate::import_profile::MIXED_CMYK_PROFILES), "{:?}", r.warnings);
}

#[test]
fn a_document_read_another_way_takes_the_cmyk_profile_an_import_of_the_pages_would() {
    // GUARDS: a document read without importing the pages is tagged with the CMYK profile only when
    // art on the pages paints in its spaces, as an import tags it: not for a space nothing paints
    // in, or one of an image alone.
    let profile = cmyk_profile_object(&made_up_cmyk_profile("Painted"));
    let stream = |dict: &str, data: &str| format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len());
    let f = first_extra(1);
    let space = format!("[/ICCBased {f} 0 R]");
    let device = "0.15 0.85 0.35 0.05 k 0 0 10 10 re f";
    let cell_dict = |paint_type: u8, resources: &str| {
        format!("/Type /Pattern /PatternType 1 /PaintType {paint_type} /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 /Resources << {resources} >>")
    };
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /Filter /ASCIIHexDecode /ColorSpace";
    let group = "<< /Type /OCG /Name (Off) >>".to_string();
    let off = format!("/OCProperties << /OCGs [{0} 0 R] /D << /Order [{0} 0 R] /OFF [{0} 0 R] >> >> ", f + 1);
    let shading = format!(
        "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace {space} /Coords [0 0 10 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 1 0] /N 1 >> >> >>"
    );
    let icc_fill = "/CS0 cs 0 1 1 0 scn 0 0 3 3 re f";
    let icc_cell = stream(&cell_dict(1, &format!("/ColorSpace << /CS0 {space} >>")), icc_fill);
    // A stencil (an image mask), and DeviceCMYK art under a soft mask whose group draws `art`.
    let stencil = "/CS0 cs 0 1 1 0 scn q 10 0 0 10 0 0 cm BI /W 8 /H 1 /IM true /BPC 1 /F /AHx ID 0F> EI Q";
    let masked = |kind: &str, art: &str| {
        let (g, p) = (f + 1, f + 2);
        let group = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ColorSpace << /CS0 {space} >> /Pattern << /P0 {p} 0 R >> >>"
        );
        let resources = format!("/ExtGState << /GS0 << /SMask << /Type /Mask /S /{kind} /G {g} 0 R >> >> >>");
        (format!("/GS0 gs {device}"), resources, stream(&group, art))
    };
    let stencil_cell = stream(&cell_dict(1, &format!("/ColorSpace << /CS0 {space} >>")), stencil);
    let (mask_art, alpha_mask, alpha_stencil) = masked("Alpha", stencil);
    let (_, luminosity_mask, luminosity_stencil) = masked("Luminosity", stencil);
    let (_, _, alpha_path) = masked("Alpha", icc_fill);
    let (_, _, alpha_shaded) = masked("Alpha", "/Pattern cs /P0 scn q 10 0 0 10 0 0 cm BI /W 8 /H 1 /IM true /BPC 1 /F /AHx ID 0F> EI Q");
    let (_, _, alpha_cell) = masked("Alpha", "/Pattern cs /P0 scn 0 0 10 10 re f");
    // Two groups, the second off, and a membership shown while any of them is off.
    let (on, any_off) = ("<< /Type /OCG /Name (On) >>".to_string(), format!("<< /Type /OCMD /OCGs [{} 0 R {} 0 R] /P /AnyOff >>", f + 1, f + 2));
    let one_off = format!("/OCProperties << /OCGs [{0} 0 R {1} 0 R] /D << /Order [{0} 0 R {1} 0 R] /OFF [{1} 0 R] >> >> ", f + 1, f + 2);
    // Cells that each paint with the next one, the last in the profile's space: deeper than an
    // import reads from the first, not from the last but one.
    let deep: Vec<String> = (2..=9)
        .map(|n| stream(&cell_dict(1, &format!("/Pattern << /P0 {} 0 R >>", f + n)), "/Pattern cs /P0 scn 0 0 3 3 re f"))
        .chain([icc_cell.clone()])
        .collect();
    // The art, the page's other resources, objects they name, the catalog, whether it is painted.
    let cases = [
        ("unused", device.to_string(), String::new(), vec![group.clone()], "", false),
        (
            "image",
            format!("{device} q 10 0 0 10 20 0 cm /Im0 Do Q"),
            format!("/XObject << /Im0 {} 0 R >>", f + 1),
            vec![stream(&format!("{image} {space}"), "00FFFF00>")],
            "",
            false,
        ),
        ("fill", "/CS0 cs 0 1 1 0 scn 0 0 10 10 re f".into(), String::new(), vec![group.clone()], "", true),
        ("stroke", "/CS0 CS 0 1 1 0 SCN 0 0 10 10 re S".into(), String::new(), vec![group.clone()], "", true),
        ("gradient", "/Pattern cs /P0 scn 0 0 10 10 re f".into(), format!("/Pattern << /P0 {} 0 R >>", f + 1), vec![shading.clone()], "", true),
        (
            "stencil painted with a gradient",
            "/Pattern cs /P0 scn q 10 0 0 10 0 0 cm BI /W 8 /H 1 /IM true /BPC 1 /F /AHx ID 0F> EI Q".into(),
            format!("/Pattern << /P0 {} 0 R >>", f + 1),
            vec![shading.clone()],
            "",
            true,
        ),
        ("stencil painted with a gradient in an alpha mask", mask_art.clone(), alpha_mask.clone(), vec![alpha_shaded, shading], "", true),
        ("pattern cell", "/Pattern cs /P0 scn 0 0 10 10 re f".into(), format!("/Pattern << /P0 {} 0 R >>", f + 1), vec![icc_cell], "", true),
        (
            "layer that is off",
            "/OC /MC0 BDC /CS0 cs 0 1 1 0 scn 0 0 10 10 re f EMC".into(),
            format!("/Properties << /MC0 {} 0 R >>", f + 1),
            vec![group.clone()],
            off.as_str(),
            true,
        ),
        (
            "art shown while a layer is off",
            "/OC /MC0 BDC /CS0 cs 0 1 1 0 scn 0 0 10 10 re f EMC".into(),
            format!("/Properties << /MC0 {} 0 R >>", f + 3),
            vec![on, group.clone(), any_off],
            one_off.as_str(),
            true,
        ),
        ("stencil in an alpha mask", mask_art.clone(), alpha_mask.clone(), vec![alpha_stencil, group.clone()], "", false),
        ("path in an alpha mask", mask_art.clone(), alpha_mask.clone(), vec![alpha_path, group.clone()], "", true),
        ("stencil in a cell in an alpha mask", mask_art.clone(), alpha_mask, vec![alpha_cell, stencil_cell], "", false),
        ("stencil in a luminosity mask", mask_art, luminosity_mask, vec![luminosity_stencil, group], "", true),
        (
            "uncoloured cell in another colour first",
            "/CS1 cs 0.1 0.2 0.3 0 /P0 scn 0 0 10 10 re f /CS2 cs 0 1 1 0 /P0 scn 20 0 10 10 re f".into(),
            format!("/Pattern << /P0 {} 0 R >>", f + 1),
            vec![stream(&cell_dict(2, ""), "0 0 3 3 re f")],
            "",
            true,
        ),
        (
            "cell nested too deeply first",
            "/Pattern cs /P0 scn 0 0 10 10 re f /P1 scn 20 0 10 10 re f".into(),
            format!("/Pattern << /P0 {} 0 R /P1 {} 0 R >>", f + 1, f + 8),
            deep,
            "",
            true,
        ),
    ];
    for (what, content, resources, objects, catalog, painted) in cases {
        let page = PdfPage {
            resources: format!("/ColorSpace << /CS0 {space} /CS1 [/Pattern /DeviceCMYK] /CS2 [/Pattern {space}] >> {resources}"),
            ..PdfPage::new(100.0, 50.0, &content)
        };
        let extra: Vec<&str> = std::iter::once(&profile).chain(&objects).map(String::as_str).collect();
        let file = pdf_with_catalog(&[page], &extra, catalog, None);
        let imported = import(&file).unwrap().color_profiles.cmyk;
        assert_eq!(imported.is_some(), painted, "{what}: the import");
        let (mut other, mut notes) = (Document::new(1.0, 1.0), vec![]);
        open_pdf(&file, None).unwrap().adopt_cmyk_profile(&mut other, &mut notes);
        assert_eq!(other.color_profiles.cmyk, imported, "{what}: {notes:?}");
    }
}

#[test]
fn a_file_profile_described_as_an_available_one_with_other_bytes_stays_the_files() {
    // GUARDS: a file's CMYK profile whose description names an available profile with other bytes
    // tags the document with the file's bytes, not that profile.
    use vectorcraft_color::cms;
    let known = made_up_cmyk_profile("Named Twice");
    let available = cms::register_icc(&known, None).unwrap().name;
    // The same description, other bytes (the creation date).
    let mut icc = known.clone();
    icc[30] ^= 1;
    let f = first_extra(1);
    let page = page_with(&format!("/CS0 [/ICCBased {f} 0 R]"), &[("CS0", "0.15 0.85 0.35 0.05")]);
    let d = import(&pdf_with(&[page], &[&cmyk_profile_object(&icc)], None)).unwrap();
    let tagged = d.color_profiles.cmyk.clone().expect("tagged with the file's CMYK profile");
    assert_ne!(tagged, available);
    assert_eq!(cms::icc_bytes(&tagged).unwrap().as_ref(), icc.as_slice(), "the document's profile is the file's");
    assert_eq!(cms::icc_bytes(&available).unwrap().as_ref(), known.as_slice(), "the available one is left as it was");
}
