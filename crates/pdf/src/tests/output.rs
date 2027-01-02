//! Save PDF › Output: colours converted to the destination (or their numbers preserved), ICC
//! profiles tagging them, images converted too, and the output intent and Trapped entries.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Dict, Name, ObjectIdentifier, Stream};
use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Cms, ColorSettings, DEVICE_CMYK, GENERIC_CMYK, SRGB};
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, ColorMode, Document, ImageBlob, ImageObject, Node, NodeKind, OpacityMask};

use crate::export::CMYK_KEPT_BESIDE_SPOT;
use crate::*;

/// A document of `mode` with a rectangle filled with each of `fills`, side by side.
fn doc(mode: ColorMode, fills: &[Color]) -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.color_mode = mode;
    let l = d.layers[0].id;
    for (i, c) in fills.iter().enumerate() {
        let x = 10.0 + 30.0 * i as f64;
        let n =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(Paint::solid(*c), Paint::None, 0.0));
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// The export of `d` with `settings` (content streams left readable).
fn pdf(d: &Document, settings: Value) -> ExportReport {
    let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
    settings.compression.compress_text = false;
    export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap()
}

/// The fill colours the first page's content sets: (operator, operands).
fn colours(pdf: &[u8]) -> Vec<(String, Vec<f32>)> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let pages = file.pages();
    let content = String::from_utf8_lossy(pages.iter().next().unwrap().page_stream().unwrap()).into_owned();
    let (mut nums, mut out) = (vec![], vec![]);
    for t in content.split_whitespace() {
        if let Ok(v) = t.parse::<f32>() {
            nums.push(v);
            continue;
        }
        if ["rg", "k", "g", "scn"].contains(&t) {
            out.push((t.to_string(), nums.clone()));
        }
        nums.clear();
    }
    out
}

/// RGB `v` as the writer stores it (8 bits a component). CMYK and grey are written as they are.
fn q8(v: &[f32]) -> Vec<f32> {
    v.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0).collect()
}

fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

/// The colour management of a CMYK destination, as the export builds it.
fn to_cmyk(dest: &str) -> Cms {
    Cms::new(&ColorSettings { cmyk: dest.into(), ..cms::active_settings() }).unwrap()
}

/// The ICC profiles the ICC-based colour spaces of `pdf` use: (components, profile bytes).
fn icc_profiles(pdf: &[u8]) -> Vec<(i32, Vec<u8>)> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let text = String::from_utf8_lossy(pdf);
    let mut out = vec![];
    for (at, _) in text.match_indices("[/ICCBased ") {
        let n: i32 = text[at + 11..].split(' ').next().unwrap().parse().unwrap();
        let s = file.xref().get::<Stream<'_>>(ObjectIdentifier::new(n, 0)).unwrap();
        let entry = (s.dict().get::<i32>(b"N").unwrap(), s.decoded().unwrap().into_owned());
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    out
}

#[test]
fn converting_to_a_cmyk_destination_writes_k_instead_of_rg() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let d = doc(ColorMode::Rgb, &[red]);
    assert_eq!(colours(&pdf(&d, json!({})).bytes), [("rg".to_string(), vec![1.0, 0.0, 0.0])], "without conversion");
    let ink = to_cmyk(GENERIC_CMYK).srgb_to_cmyk([1.0, 0.0, 0.0], cms::active_settings().intent);
    for conversion in ["destination", "preserveNumbers"] {
        let r = pdf(&d, json!({"output": {"conversion": conversion, "destination": GENERIC_CMYK}}));
        let c = colours(&r.bytes);
        assert!(c.len() == 1 && c[0].0 == "k" && close(&c[0].1, &ink), "{conversion}: {c:?} vs {ink:?}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
    // A blank destination is the document's profile: the RGB document's colours stay RGB.
    assert_eq!(colours(&pdf(&d, json!({"output": {"conversion": "destination"}})).bytes)[0].0, "rg");
}

#[test]
fn preserve_numbers_keeps_cmyk_values_that_destination_converts() {
    let ink = Color::cmyk(0.1, 0.2, 0.3, 0.4);
    let d = doc(ColorMode::Rgb, &[ink, Color::Gray { k: 0.25 }]);
    let numbers = [0.1, 0.2, 0.3, 0.4];
    let fills = |conversion: &str, dest: &str| colours(&pdf(&d, json!({"output": {"conversion": conversion, "destination": dest}})).bytes);
    let kept = fills("preserveNumbers", DEVICE_CMYK);
    assert!(kept[0].0 == "k" && close(&kept[0].1, &numbers), "{kept:?}");
    // Grey stays grey.
    assert!(kept[1].0 == "g" && close(&kept[1].1, &[0.75]), "{kept:?}");
    // Convert to destination: CMYK of another profile goes through Lab into the destination.
    let converted = fills("destination", DEVICE_CMYK);
    let expected = to_cmyk(DEVICE_CMYK).lab_to_cmyk(cms::active().lab(&ink), cms::active_settings().intent);
    assert!(converted[0].0 == "k" && close(&converted[0].1, &expected), "{converted:?} vs {expected:?}");
    assert!(converted[0].1.iter().zip(&numbers).any(|(a, b)| (a - b).abs() > 0.02), "the numbers change: {converted:?}");
    // …unless the destination is their own profile.
    let own = fills("destination", &cms::active_settings().cmyk);
    assert!(close(&own[0].1, &numbers), "{own:?}");
}

#[test]
fn keeps_process_numbers_tells_which_settings_write_cmyk_as_it_is() {
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let keeps = |settings: Value| keeps_process_numbers(&d, &serde_json::from_value(settings).unwrap());
    assert!(keeps(json!({})), "no conversion");
    assert!(keeps(json!({"output": {"conversion": "preserveNumbers", "destination": DEVICE_CMYK}})), "Preserve Numbers to CMYK");
    assert!(keeps(json!({"output": {"conversion": "destination", "destination": &cms::active_settings().cmyk}})), "the document's own CMYK profile");
    assert!(!keeps(json!({"output": {"conversion": "preserveNumbers", "destination": SRGB}})), "Preserve Numbers to RGB converts CMYK");
    assert!(!keeps(json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK}})), "another CMYK profile");
    assert!(!keeps(json!({"output": {"conversion": "destination", "destination": "No Such Profile"}})), "an unusable destination");
    assert!(!keeps(json!({"output": {"profiles": "all"}})), "colours tagged with ICC profiles");
    let mut x3: PdfSettings = serde_json::from_value(json!({"standard": "pdfX3"})).unwrap();
    x3.compatibility = x3.standard.version();
    assert!(keeps_process_numbers(&d, &x3), "DeviceCMYK in the output intent's profile");
}

#[test]
fn separates_images_as_shown_tells_which_settings_give_rgb_images_the_documents_inks() {
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let separates = |settings: Value| separates_images_as_shown(&d, &serde_json::from_value(settings).unwrap());
    let own = cms::active_settings().cmyk;
    assert!(!separates(json!({})), "images stay in RGB without a conversion");
    assert!(separates(json!({"output": {"conversion": "destination", "destination": &own}})), "the document's own CMYK profile");
    assert!(!separates(json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK}})), "another CMYK profile");
    assert!(!separates(json!({"output": {"conversion": "destination", "destination": SRGB}})), "an RGB destination");
    assert!(!separates(json!({"output": {"conversion": "destination", "destination": "No Such Profile"}})), "an unusable destination");
    let mut x1a: PdfSettings = serde_json::from_value(json!({"standard": "pdfX1a"})).unwrap();
    x1a.compatibility = x1a.standard.version();
    assert!(separates_images_as_shown(&d, &x1a), "PDF/X-1a converts to the document's inks");
}

#[test]
fn converts_profiled_images_tells_when_only_images_with_the_documents_profile_change_their_inks() {
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let own = cms::active_settings().cmyk;
    let other = cms::FOGRA52_CMYK;
    assert_ne!(own, other);
    for (what, settings, converts) in [
        ("no conversion", json!({}), false),
        ("numbers kept for another CMYK profile", json!({"output": {"conversion": "preserveNumbers", "destination": other}}), true),
        ("numbers kept for the document's own CMYK profile", json!({"output": {"conversion": "preserveNumbers", "destination": &own}}), false),
        ("every color converted", json!({"output": {"conversion": "destination", "destination": other}}), false),
        ("an RGB destination", json!({"output": {"conversion": "preserveNumbers", "destination": SRGB}}), false),
        ("an unusable destination", json!({"output": {"conversion": "preserveNumbers", "destination": "No Such Profile"}}), false),
    ] {
        assert_eq!(converts_profiled_images(&d, &serde_json::from_value(settings).unwrap()), converts, "{what}");
    }
}

#[test]
fn printing_tells_which_jobs_keep_process_numbers_and_spot_plates() {
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let mut set = PrintSettings::default();
    let (profile, device, srgb) = (Some(DocumentColors::Profile), Some(DocumentColors::Device), Some(DocumentColors::Srgb));
    assert!(prints_process_numbers(&d, &set, device), "device CMYK without a printer profile");
    assert!(!prints_process_numbers(&d, &set, profile), "ink numbers tagged with the document's profile");
    assert!(!prints_process_numbers(&d, &set, srgb), "colors written in sRGB");
    let mut over = d.clone();
    for n in Arc::make_mut(&mut over.layers[0]).children_mut().into_iter().flatten() {
        for item in &mut Arc::make_mut(n).appearance.items {
            *item.overprint_mut() = true;
        }
    }
    assert!(prints_process_numbers(&over, &set, profile), "art that overprints stays device CMYK");
    set.color.profile = SRGB.into();
    assert!(!prints_process_numbers(&d, &set, profile), "an RGB printer profile converts CMYK");
    assert!(prints_process_numbers(&d, &set, None), "PostScript prints the document's colours");
    set.output.mode = OutputMode::Separations;
    assert!(prints_process_numbers(&d, &set, profile), "separations with Preserve CMYK Numbers");
    set.color.preserve_numbers = false;
    assert!(!prints_process_numbers(&d, &set, None), "separations that separate CMYK again");
    let mut d = d;
    // Names no default swatch has.
    for name in ["Ink A", "Ink B"] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    }
    let inks = |set: &PrintSettings, colors: Option<DocumentColors>| {
        spots_printed_as_process(&d, set, colors).into_iter().filter(|n| n.starts_with("Ink ")).collect::<Vec<_>>()
    };
    let converted = |set: &PrintSettings| inks(set, profile);
    assert!(converted(&set).is_empty(), "spot inks on their own plates");
    set.output.inks = vec![InkSettings { name: "Ink A".into(), convert_to_process: true, ..Default::default() }];
    assert_eq!(converted(&set), ["Ink A"], "one ink set to convert");
    set.output.spots_to_process = true;
    assert_eq!(converted(&set), ["Ink A", "Ink B"], "Convert All Spot Colors to Process");
    set.output.mode = OutputMode::Composite;
    assert!(converted(&set).is_empty(), "composite output");
    assert!(inks(&set, srgb).is_empty(), "a printer profile decides how spot inks print");
    set.color.profile.clear();
    assert_eq!(inks(&set, srgb), ["Ink A", "Ink B"], "colors written in sRGB");
}

#[test]
fn cmyk_inks_grey_and_spot_tints_are_written_as_the_document_holds_them() {
    let fills = [Color::cmyk(0.75, 0.0, 1.0, 0.0), Color::cmyk(0.04, 0.04, 0.04, 0.04), Color::Gray { k: 0.04 }];
    let mut d = doc(ColorMode::Cmyk, &fills);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    let gold = Paint::Solid { color: Color::cmyk(0.0, 0.15, 0.6, 0.075), swatch: Some("Gold".into()), tint: 0.75 };
    let l = d.layers[0].id;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 10.0, 120.0, 30.0)), Appearance::basic(gold, Paint::None, 0.0));
    d.insert(Some(l), 3, n).unwrap();
    let c = colours(&pdf(&d, json!({})).bytes);
    let expected = [("k", vec![0.75, 0.0, 1.0, 0.0]), ("k", vec![0.04; 4]), ("g", vec![1.0 - 0.04]), ("scn", vec![0.75])];
    assert_eq!(c, expected.map(|(op, v)| (op.to_string(), v)), "C75 is 0.75, not 191/255");
}

#[test]
fn spot_alternates_and_device_n_gradient_inks_are_written_as_the_document_holds_them() {
    let mut d = doc(ColorMode::Cmyk, &[]);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    let mut gold = GradientStop::new(0.0, Color::cmyk(0.0, 0.2, 0.8, 0.1));
    gold.swatch = Some("Gold".into());
    gold.tint = 0.75;
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![gold, GradientStop::new(1.0, Color::cmyk(0.75, 0.0, 0.0, 0.04))]));
    let l = d.layers[0].id;
    let n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    d.insert(Some(l), 0, n).unwrap();
    // A solid fill in the spot color, in its own Separation space.
    let solid = Paint::Solid { color: Color::cmyk(0.0, 0.15, 0.6, 0.075), swatch: Some("Gold".into()), tint: 0.75 };
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 40.0, 30.0, 60.0)), Appearance::basic(solid, Paint::None, 0.0));
    d.insert(Some(l), 1, n).unwrap();
    let text = String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned();
    let exact = "[/Separation/Gold/DeviceCMYK<</FunctionType 2/Domain[0 1]/Range[0 1 0 1 0 1 0 1]/C0[0 0 0 0]/C1[0 0.2 0.8 0.1]/N 1>>]";
    let spaces = text.matches("[/Separation/Gold/").count();
    assert!(spaces > 0 && text.matches(exact).count() == spaces, "K10 is 0.1, not 26/255, in every Gold space: {text}");
    assert!(text.contains("[/DeviceN[/Cyan/Black/Gold]"), "{text}");
    assert!(text.contains("/C0[0 0 0.75]/C1[0.75 0.04 0]"), "the stops' C75, K4 and 75% Gold are written as they are");
}

#[test]
fn blend_steps_between_spot_gradients_with_process_plates_print_both_inks() {
    let stop = |offset: f32, tint: f32, plates: Option<[f32; 4]>| {
        let mut s = GradientStop::new(offset, Color::cmyk(0.0, 0.2, 0.8, 0.1).tinted(tint));
        s.swatch = Some("Gold".into());
        s.tint = tint;
        s.plates = plates;
        s
    };
    let gradient = |tint: f32, plates: Option<[f32; 4]>| {
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0, tint, plates), stop(1.0, tint, plates)]))))
    };
    let step_pdf = |a: &Paint, b: &Paint| {
        let mut d = doc(ColorMode::Cmyk, &[]);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
        let step = vectorcraft_doc::blend::lerp_paint(a, b, 0.5);
        let l = d.layers[0].id;
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(step, Paint::None, 0.0));
        d.insert(Some(l), 0, n).unwrap();
        String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned()
    };
    // The middle step prints 60% Gold over 30% Cyan, in one DeviceN shading of both inks.
    let text = step_pdf(&gradient(0.2, Some([0.2, 0.0, 0.0, 0.0])), &gradient(1.0, Some([0.4, 0.0, 0.0, 0.0])));
    assert!(text.contains("[/DeviceN[/Cyan/Gold]"), "{text}");
    assert!(text.contains("/C0[0.3 0.6]/C1[0.3 0.6]"), "{text}");
    // Without plates the step is a Separation shading of Gold alone.
    let text = step_pdf(&gradient(0.2, None), &gradient(1.0, None));
    assert!(!text.contains("/DeviceN") && text.contains("[/Separation/Gold/"), "{text}");
}

/// A spot swatch's Separation space with alternate C0 M20 Y80 K10 under `colorant` (a PDF name).
fn gold_separation(colorant: &str) -> String {
    format!("[/Separation{colorant}/DeviceCMYK<</FunctionType 2/Domain[0 1]/Range[0 1 0 1 0 1 0 1]/C0[0 0 0 0]/C1[0 0.2 0.8 0.1]/N 1>>]")
}

#[test]
fn spot_inks_named_all_or_none_are_written_under_names_of_their_own() {
    let solid = |name: &str, color: Color| Paint::Solid { color, swatch: Some(name.into()), tint: 0.5 };
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let rect = |d: &mut Document, i: usize, y: f64, paint: Paint, stroke: Paint| {
        let l = d.layers[0].id;
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, y, 140.0, y + 20.0)), Appearance::basic(paint, stroke, 1.0));
        d.insert(Some(l), i, n).unwrap();
    };
    let stop = |offset: f32, ink: &str, tint: f32| {
        let mut s = GradientStop::new(offset, gold.tinted(tint));
        s.swatch = Some(ink.into());
        s.tint = tint;
        s
    };
    let gradient = |stops| Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    for (name, colorant) in [("All", "/All#20Spot"), ("None", "/None#20Spot")] {
        let mut d = doc(ColorMode::Cmyk, &[]);
        for ink in [name, "Gold"] {
            d.swatches.push(Swatch { name: ink.into(), paint: Paint::solid(gold), global: true, spot: true });
        }
        // A fill of the spot ink with a Registration stroke, a gradient of the spot ink's tints,
        // and a gradient from Gold to the spot ink.
        let registration = solid(vectorcraft_color::swatch::REGISTRATION, Color::cmyk(1.0, 1.0, 1.0, 1.0));
        rect(&mut d, 0, 10.0, solid(name, gold), registration);
        rect(&mut d, 1, 40.0, gradient(vec![stop(0.0, name, 1.0), stop(1.0, name, 0.25)]), Paint::None);
        rect(&mut d, 2, 70.0, gradient(vec![stop(0.0, "Gold", 1.0), stop(1.0, name, 1.0)]), Paint::None);
        let text = String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned();
        let spaces = text.matches(&format!("[/Separation{colorant}/")).count();
        assert!(spaces > 0 && text.matches(&gold_separation(colorant)).count() == spaces, "{name}: {text}");
        assert!(!text.contains(&gold_separation(&format!("/{name}"))), "{name} is not the colorant: {text}");
        assert!(text.contains("[/Separation/All/DeviceCMYK<<"), "Registration prints on every plate: {text}");
        assert!(text.contains(&format!("[/DeviceN[/Gold{colorant}]")), "{name}: {text}");
    }

    // A spot swatch already named All Spot keeps its name, and All is numbered past it.
    let mut d = doc(ColorMode::Cmyk, &[]);
    for name in ["All", "All Spot"] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(gold), global: true, spot: true });
    }
    rect(&mut d, 0, 10.0, solid("All", gold), solid("All Spot", gold));
    let text = String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned();
    assert!(text.contains(&gold_separation("/All#20Spot#202")) && text.contains(&gold_separation("/All#20Spot")), "{text}");
}

#[test]
fn a_lab_spot_ink_named_all_keeps_its_lab_alternate() {
    let mut d = doc(ColorMode::Cmyk, &[]);
    let lab = Color::Lab { l: 60.0, a: 40.0, b: 50.0 };
    d.swatches.push(Swatch { name: "All".into(), paint: Paint::solid(lab), global: true, spot: true });
    let fill = Paint::Solid { color: lab, swatch: Some("All".into()), tint: 1.0 };
    let l = d.layers[0].id;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 40.0, 30.0, 60.0)), Appearance::basic(fill, Paint::None, 0.0));
    d.insert(Some(l), 0, n).unwrap();
    let text = String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned();
    assert!(text.contains("[/Separation/All#20Spot[/Lab<<"), "{text}");
    assert!(!text.contains("[/Separation/All/") && !text.contains("[/Separation/All["), "{text}");
}

/// Add a rectangle filled with all of spot swatch `name` of `color`, a new swatch.
fn add_spot(d: &mut Document, name: &str, color: Color) {
    d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    let fill = Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
    let (layer, at) = (d.layers[0].id, d.node_count());
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 40.0, 30.0, 60.0)), Appearance::basic(fill, Paint::None, 0.0));
    d.insert(Some(layer), at, n).unwrap();
}

/// Two spot inks whose names share their first 127 bytes, the most a PDF name has, are written
/// under a name each, the same in the Separation spaces and the DeviceN space of a gradient.
#[test]
fn spot_inks_with_names_past_127_bytes_have_one_shortened_name_each() {
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let stem = "v".repeat(127);
    let long = [format!("{stem}A"), format!("{stem}B")];
    let mut d = doc(ColorMode::Cmyk, &[]);
    for name in &long {
        add_spot(&mut d, name, gold);
    }
    let stop = |offset: f32, name: &String| GradientStop { swatch: Some(name.clone()), ..GradientStop::new(offset, gold) };
    let both = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0, &long[0]), stop(1.0, &long[1])]));
    let look = Appearance::basic(Paint::Gradient(Box::new(both)), Paint::None, 0.0);
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 70.0, 140.0, 90.0)), look);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 2, n).unwrap();
    let out = pdf(&d, json!({}));
    let text = String::from_utf8_lossy(&out.bytes);
    let numbered = format!("{}#202", "v".repeat(115));
    assert!(text.contains(&gold_separation(&format!("/{stem}"))) && text.contains(&gold_separation(&format!("/{numbered}"))), "{text}");
    assert!(text.contains(&format!("[/DeviceN[/{stem}/{numbered}]")), "{text}");
    assert!(!text.contains(&"v".repeat(128)) && !text.contains(&format!("/{stem}A")), "no name is past 127 bytes: {text}");
    let shortened: Vec<&String> = out.warnings.iter().filter(|w| w.contains("PDF's 127 bytes")).collect();
    assert_eq!(shortened.len(), 2, "one warning an ink: {:?}", out.warnings);
    assert!(shortened[0].contains(&format!("`{stem}`")) && shortened[1].contains(&format!("`{} 2`", "v".repeat(115))), "{shortened:?}");
}

/// A name is cut between two characters. One of up to 127 bytes is whole, however many characters
/// its `#` escapes take.
#[test]
fn an_ink_name_is_cut_only_past_127_bytes() {
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    for (name, written) in [("é".repeat(64), "#C3#A9".repeat(63)), ("é".repeat(63), "#C3#A9".repeat(63)), ("v".repeat(127), "v".repeat(127))] {
        let mut d = doc(ColorMode::Cmyk, &[]);
        add_spot(&mut d, &name, gold);
        let out = pdf(&d, json!({}));
        let text = String::from_utf8_lossy(&out.bytes);
        assert!(text.contains(&gold_separation(&format!("/{written}"))), "{name}: {text}");
        assert_eq!(out.warnings.iter().filter(|w| w.contains("127 bytes")).count(), usize::from(name.len() > 127), "{name}: {:?}", out.warnings);
    }
}

/// A gradient placed past the coordinates a PDF holds isn't written, so its ink isn't shortened.
#[test]
fn a_gradient_that_is_not_written_warns_of_no_shortened_ink() {
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let name = "v".repeat(128);
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        for (end, shortened) in [(100.0, 1), (2e9, 0)] {
            for (other, from) in [(Color::WHITE, "one ink"), (Color::cmyk(1.0, 0.0, 0.0, 0.0), "an ink and cyan")] {
                let mut d = doc(ColorMode::Cmyk, &[]);
                d.swatches.push(Swatch { name: name.clone(), paint: Paint::solid(gold), global: true, spot: true });
                let stop = GradientStop { swatch: Some(name.clone()), ..GradientStop::new(0.0, gold) };
                let mut g = GradientPaint::new(Gradient::new(kind, vec![stop, GradientStop::new(1.0, other)]));
                g.geom = Some(GradientGeom { start: Point::new(10.0, 50.0), end: Point::new(end, 50.0), aspect: 1.0, focal: None });
                let look = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
                let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), look);
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, n).unwrap();
                let out = pdf(&d, json!({}));
                let text = String::from_utf8_lossy(&out.bytes);
                assert_eq!(text.contains(&name[..127]), shortened == 1, "{kind:?} to {end}, {from}");
                let warned = out.warnings.iter().filter(|w| w.contains("PDF's 127 bytes")).count();
                assert_eq!(warned, shortened, "{kind:?} to {end}, {from}: {:?}", out.warnings);
            }
        }
    }
}

/// The Lab and RGB alternates are written into the spaces that have the shortened names.
#[test]
fn a_spot_ink_with_a_shortened_name_keeps_its_lab_or_rgb_alternate() {
    let name = "v".repeat(128);
    let lab = Color::Lab { l: 60.0, a: 40.0, b: 50.0 };
    for (mode, color, alternate) in [(ColorMode::Cmyk, lab, "[/Lab<<"), (ColorMode::Rgb, Color::rgb(0.25, 0.0, 0.5), "/DeviceRGB<<")] {
        let mut d = doc(mode, &[]);
        add_spot(&mut d, &name, color);
        let out = pdf(&d, json!({}));
        let text = String::from_utf8_lossy(&out.bytes);
        assert!(text.contains(&format!("[/Separation/{}{alternate}", &name[..127])), "{text}");
    }
}

/// The middle of a gradient between two colors in inks has half of each one's inks when its midpoint is
/// moved, as it has in the center: black ink alone between two blacks, also when a stop with other inks
/// follows the grays.
#[test]
fn a_moved_midpoint_between_inks_mixes_the_inks() {
    let k = |k| Color::cmyk(0.0, 0.0, 0.0, k);
    let moved = |a| GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, a) };
    let to_half = "/C0[0 0 0 0]/C1[0 0 0 0.5]";
    for (stops, ramps) in [
        (vec![moved(Color::gray(0.0)), GradientStop::new(1.0, Color::gray(1.0))], ["/C0[1]/C1[0.5]", "/C0[0.5]/C1[0]"]),
        (vec![moved(k(0.0)), GradientStop::new(1.0, k(1.0))], [to_half, "/C0[0 0 0 0.5]/C1[0 0 0 1]"]),
        (
            vec![moved(Color::gray(0.0)), GradientStop::new(0.5, Color::gray(1.0)), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.0, 0.0))],
            [to_half, "/C0[0 0 0 1]/C1[1 0 0 0]"],
        ),
        (
            vec![moved(Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.0))],
            ["/C0[1 0 0 0]/C1[0.5 0 0.5 0]", "/C0[0.5 0 0.5 0]/C1[0 0 1 0]"],
        ),
        (
            vec![moved(Color::gray(1.0)), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.0, 0.0))],
            ["/C0[0 0 0 1]/C1[0.5 0 0 0.5]", "/C0[0.5 0 0 0.5]/C1[1 0 0 0]"],
        ),
    ] {
        let text = gold_gradient_pdf(stops.clone(), false);
        for ramp in ramps {
            assert!(text.contains(ramp), "{stops:?}: no {ramp} in {text}");
        }
    }
}

/// In an RGB document, a moved midpoint between two CMYK colors mixes their inks, as a centered one does. Between a
/// gray and a CMYK color it is the display mix, as on the canvas: the gradient is written in RGB there.
#[test]
fn a_moved_midpoint_in_an_rgb_document_mixes_as_a_centered_one() {
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let file = |a: Color, b: Color| {
        let mut d = gold_gradient_doc(vec![GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, a) }, GradientStop::new(1.0, b)], false);
        d.color_mode = ColorMode::Rgb;
        String::from_utf8_lossy(&pdf(&d, json!({})).bytes).into_owned()
    };
    let text = file(cyan, Color::cmyk(0.0, 0.0, 1.0, 0.0));
    assert!(text.contains("/C0[1 0 0 0]/C1[0.5 0 0.5 0]"), "{text}");
    let text = file(Color::gray(1.0), cyan);
    let end = |key: &str, at: usize| -> Vec<f32> {
        let list = text.split(key).nth(at).unwrap().split(']').next().unwrap();
        list.split(' ').map(|v| v.parse().unwrap()).collect()
    };
    let (black, middle, blue) = (end("/C0[", 1), end("/C1[", 1), end("/C1[", 2));
    assert_eq!([&black, &middle, &blue].map(Vec::len), [3; 3], "red, green and blue: {text}");
    for i in 0..3 {
        assert!((middle[i] - (black[i] + blue[i]) / 2.0).abs() < 0.01, "{black:?}, {middle:?}, {blue:?}");
    }
}

/// Converted to a CMYK destination, a gray stop beside cyan is black ink alone; to an RGB one, it is
/// the black a solid gray is.
#[test]
fn a_converted_gray_stop_beside_cyan_stays_black() {
    let stops = vec![GradientStop::new(0.0, Color::gray(1.0)), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.0, 0.0))];
    let d = gold_gradient_doc(stops, false);
    for (destination, black) in [(DEVICE_CMYK, "/C0[0 0 0 1]"), (SRGB, "/C0[0 0 0]")] {
        let r = pdf(&d, json!({"output": {"conversion": "destination", "destination": destination}}));
        let text = String::from_utf8_lossy(&r.bytes);
        assert!(text.contains(black), "{destination}: {text}");
    }
}

/// `settings` that convert colors to the document's own CMYK profile, which keeps CMYK numbers.
fn to_own_cmyk() -> Value {
    json!({"output": {"conversion": "destination", "destination": cms::active_settings().cmyk}})
}

/// An RGB document converted to CMYK writes a gradient's stops as it writes solid colors: a gray is black ink
/// alone beside any color, a CMYK stop keeps its inks, and a midpoint between the two mixes them. In an
/// opacity mask the gray keeps its color on screen.
#[test]
fn converted_stops_of_an_rgb_document_are_written_in_inks() {
    let (gray, red, cyan) = (Color::gray(0.8), Color::rgb(1.0, 0.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let text = |d: &Document, set: Value| String::from_utf8_lossy(&pdf(d, set).bytes).into_owned();
    let t = text(&ramp(ColorMode::Rgb, gray, red), to_own_cmyk());
    assert!(t.contains("/C0[0 0 0 0.8]"), "beside red: {t}");
    let t = text(&ramp(ColorMode::Rgb, red, cyan), to_own_cmyk());
    assert!(t.contains("/C1[1 0 0 0]"), "cyan beside red: {t}");
    let mut d = gold_gradient_doc(vec![GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, gray) }, GradientStop::new(1.0, cyan)], false);
    d.color_mode = ColorMode::Rgb;
    let t = text(&d, to_own_cmyk());
    for ink in ["/C0[0 0 0 0.8]/C1[0.5 0 0 0.4]", "/C0[0.5 0 0 0.4]/C1[1 0 0 0]"] {
        assert!(t.contains(ink), "{ink}: {t}");
    }
    // PDF/X-1a converts without being asked.
    let r = standard_pdf(&ramp(ColorMode::Rgb, gray, cyan), json!({"standard": "pdfX1a"}));
    let t = String::from_utf8_lossy(&r.bytes);
    assert!(t.contains("/C0[0 0 0 0.8]/C1[1 0 0 0]"), "PDF/X-1a: {t}");
    // Without the conversion, the gradient stays in RGB.
    let t = text(&ramp(ColorMode::Rgb, gray, red), json!({}));
    assert!(t.contains("/C1[1 0 0]") && !t.contains("/C0[0 0 0 0.8]"), "{t}");
    let mut d = doc(ColorMode::Rgb, &[red]);
    let art = Node::clone(&ramp(ColorMode::Rgb, gray, cyan).layers[0].children().unwrap()[0]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    let t = text(&d, to_own_cmyk());
    assert!(t.contains("/C0[") && !t.contains("/C0[0 0 0 0.8]") && !t.contains("/C1[1 0 0 0]"), "in a mask: {t}");
}

/// A dithered gradient between grays is written as a gray image, as one without noise is. One between RGB
/// colors, and one in an opacity mask, stay color images.
#[test]
fn dithered_grays_are_gray_images() {
    let (grays, rgb) = ([Color::gray(1.0), Color::gray(0.0)], [Color::BLACK, Color::WHITE]);
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        for kind in [GradientKind::Linear, GradientKind::Contour] {
            for (colors, in_mask, gray) in [(grays, false, true), (rgb, false, false), (grays, true, false)] {
                let mut d = ramp(mode, colors[0], colors[1]);
                let id = d.layers[0].children().unwrap()[0].id;
                let Paint::Gradient(g) = d.node_mut(id).unwrap().appearance.items[0].paint_mut() else { panic!("a gradient") };
                (g.gradient.kind, g.gradient.dither) = (kind, true);
                if in_mask {
                    let art = Node::clone(&d.layers[0].children().unwrap()[0]);
                    d = doc(mode, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
                    let id = d.layers[0].children().unwrap()[0].id;
                    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                }
                for set in [json!({}), to_own_cmyk()] {
                    let r = pdf(&d, set.clone());
                    let t = String::from_utf8_lossy(&r.bytes).into_owned();
                    // A soft mask is an image too, and always gray.
                    let spaces: Vec<bool> =
                        t.split("/Subtype/Image").skip(1).map(|i| i.split("stream").next().unwrap().contains("/ColorSpace/DeviceGray")).collect();
                    assert!(!spaces.is_empty(), "{mode:?}, {kind:?}, {set}: an image");
                    assert_eq!(spaces.iter().all(|gray| *gray), gray, "{mode:?}, {kind:?}, {set}, in a mask: {in_mask}: {colors:?}");
                }
            }
        }
    }
}

/// The image of a gradient between grays has the gray levels of solid grays with a wide RGB destination too,
/// whose conversion would change them.
#[test]
fn gray_gradient_images_keep_their_levels_with_an_rgb_destination() {
    for (kind, method, dither) in [
        (GradientKind::Linear, GradientMethod::Perceptual, false),
        (GradientKind::Linear, GradientMethod::Classic, true),
        (GradientKind::Contour, GradientMethod::Classic, true),
    ] {
        let mut d = ramp(ColorMode::Rgb, Color::gray(1.0), Color::gray(0.0));
        let id = d.layers[0].children().unwrap()[0].id;
        let Paint::Gradient(g) = d.node_mut(id).unwrap().appearance.items[0].paint_mut() else { panic!("a gradient") };
        (g.gradient.kind, g.gradient.method, g.gradient.dither) = (kind, method, dither);
        let images = |set: Value| -> Vec<Vec<u8>> {
            let file = import(&pdf(&d, set).bytes).unwrap();
            file.images.values().map(|image| image.bytes.to_vec()).collect()
        };
        let kept = images(json!({}));
        let converted = images(json!({"output": {"conversion": "destination", "destination": cms::PROPHOTO_RGB}}));
        assert_eq!(kept.len(), 1, "{kind:?}, {method:?}: an image");
        assert!(kept == converted, "{kind:?}, {method:?}: the levels");
    }
}

/// A gradient in an opacity mask keeps its colors on screen: a gray black beside a CMYK white is not
/// black ink alone, which is brighter.
#[test]
fn a_gray_stop_in_an_opacity_mask_is_not_black_ink_alone() {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::gray(1.0))];
    let mut d = gold_gradient_doc(stops, false);
    assert!(String::from_utf8_lossy(&pdf(&d, json!({})).bytes).contains("/C1[0 0 0 1]"), "outside a mask");
    let l = d.layers[0].id;
    let art = Node::clone(&d.children_mut(Some(l)).unwrap()[0]);
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    n.appearance = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0).into();
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    let text = String::from_utf8_lossy(&pdf(&d, json!({})).bytes).into_owned();
    assert!(text.contains("/C0[") && !text.contains("/C1[0 0 0 1]"), "{text}");
}

/// [`gold_gradient_doc`] with spot swatches of `names` too, each orange, whatever its name.
fn named_inks_doc(names: &[&str], stops: Vec<GradientStop>, perceptual: bool) -> Document {
    let mut d = gold_gradient_doc(stops, perceptual);
    d.swatches.retain(|w| !names.contains(&w.name.as_str()));
    d.swatches.extend(names.iter().map(|&name| Swatch { name: name.into(), paint: Paint::solid(ORANGE), global: true, spot: true }));
    d
}

const ORANGE: Color = Color::Cmyk { c: 0.0, m: 0.5, y: 1.0, k: 0.0 };

/// A gradient stop at `offset` linked to spot swatch `name` of [`named_inks_doc`] at `tint`.
fn named_stop(name: &str, offset: f32, tint: f32) -> GradientStop {
    GradientStop { swatch: Some(name.into()), tint, ..GradientStop::new(offset, ORANGE.tinted(tint)) }
}

/// A spot ink named for a process plate is that process ink in a gradient with other inks, which
/// keep their plates: its tint is on that plate, over the amount a stop has there already.
#[test]
fn a_spot_ink_named_for_a_process_plate_joins_that_plate_in_a_gradient() {
    let process = GradientStop::new(1.0, Color::cmyk(0.5, 0.25, 0.0, 0.0));
    let text_of = |stops: Vec<GradientStop>, perceptual: bool| {
        let r = export_with_report(&named_inks_doc(&["Cyan"], stops, perceptual), &PdfOptions::uncompressed()).unwrap();
        assert!(r.warnings.is_empty(), "perceptual {perceptual}: {:?}", r.warnings);
        String::from_utf8_lossy(&r.bytes).into_owned()
    };
    for perceptual in [false, true] {
        let text = text_of(vec![gold_stop(0.0, 1.0), named_stop("Cyan", 0.5, 0.75), process.clone()], perceptual);
        assert!(text.contains("[/DeviceN[/Cyan/Magenta/Gold]"), "perceptual {perceptual}: {text}");
        assert!(!text.contains("[/Separation/Cyan"), "perceptual {perceptual}: {text}");
    }
    let text = text_of(vec![gold_stop(0.0, 1.0), named_stop("Cyan", 0.5, 0.75), process.clone()], false);
    for (key, tints) in [("/C0", [0.0, 0.0, 1.0]), ("/C1", [0.75, 0.0, 0.0]), ("/C0", [0.75, 0.0, 0.0]), ("/C1", [0.5, 0.25, 0.0])] {
        assert!(has_tints(&text, key, &tints), "{key} {tints:?}: {text}");
    }
    // Half a tint over half the plate covers three quarters of it, and the stop's black stays.
    let plated = GradientStop { plates: Some([0.5, 0.0, 0.0, 0.25]), ..named_stop("Cyan", 1.0, 0.5) };
    let text = text_of(vec![gold_stop(0.0, 1.0), plated], false);
    assert!(text.contains("[/DeviceN[/Cyan/Black/Gold]") && has_tints(&text, "/C1", &[0.75, 0.25, 0.0]), "{text}");
    // Beside process colors alone, every ink is a process ink.
    let text = text_of(vec![named_stop("Cyan", 0.0, 0.75), process], false);
    assert!(text.contains("[/DeviceN[/Cyan/Magenta]") && has_tints(&text, "/C0", &[0.75, 0.0]), "{text}");
}

/// A spot swatch named for a process plate whose paint is not a solid color is no ink: a gradient of
/// it, alone or with other inks, is in the colors its stops store.
#[test]
fn a_gradient_of_a_plate_named_swatch_without_a_solid_color_keeps_its_stored_colors() {
    let paper = || GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, ORANGE), paper()]))));
    for paint in [gradient, Paint::None] {
        for (what, stops, ends) in [
            ("alone", vec![named_stop("Cyan", 0.0, 1.0), paper()], [[0.0, 0.5, 1.0, 0.0], [0.0; 4]]),
            ("with Gold", vec![named_stop("Cyan", 0.0, 1.0), gold_stop(1.0, 1.0)], [[0.0, 0.5, 1.0, 0.0], [0.0, 0.2, 0.8, 0.1]]),
        ] {
            let mut d = named_inks_doc(&["Cyan"], stops, false);
            let Some(swatch) = d.swatches.iter_mut().find(|w| w.name == "Cyan") else { panic!("the Cyan swatch") };
            swatch.paint = paint.clone();
            let text = String::from_utf8_lossy(&pdf(&d, json!({})).bytes).into_owned();
            assert!(text.contains("/ShadingType 2") && !text.contains("/DeviceN"), "{what}, {paint:?}: {text}");
            assert!(has_tints(&text, "/C0", &ends[0]) && has_tints(&text, "/C1", &ends[1]), "{what}, {paint:?}: {text}");
        }
    }
}

/// A stop at a tint of 0 on such a swatch adds none of the ink of the color it stores.
#[test]
fn a_clear_stop_of_a_plate_named_swatch_without_a_solid_color_adds_no_ink() {
    let clear = GradientStop { color: ORANGE, ..named_stop("Cyan", 0.5, 0.0) };
    let stops = vec![gold_stop(0.0, 1.0), clear, GradientStop::new(1.0, Color::cmyk(0.5, 0.25, 0.0, 0.0))];
    let mut d = named_inks_doc(&["Cyan"], stops, false);
    let Some(swatch) = d.swatches.iter_mut().find(|w| w.name == "Cyan") else { panic!("the Cyan swatch") };
    swatch.paint = Paint::None;
    let text = String::from_utf8_lossy(&pdf(&d, json!({})).bytes).into_owned();
    assert!(text.contains("[/DeviceN[/Cyan/Magenta/Gold]"), "{text}");
    assert!(has_tints(&text, "/C1", &[0.0, 0.0, 0.0]), "{text}");
}

/// Only a process plate's exact name is that plate: a name in another case, and one of every plate or
/// of none, keep a plate of their own.
#[test]
fn a_spot_ink_named_nearly_like_a_process_plate_keeps_its_own_plate() {
    for (name, written) in [("cyan", "/cyan"), ("BLACK", "/BLACK"), ("All", "/All#20Spot"), ("None", "/None#20Spot")] {
        let stops = vec![gold_stop(0.0, 1.0), named_stop(name, 0.5, 1.0), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.0, 0.0))];
        let r = pdf(&named_inks_doc(&[name], stops, false), json!({}));
        let text = String::from_utf8_lossy(&r.bytes);
        assert!(text.contains(&format!("[/DeviceN[/Cyan/Gold{written}]")), "{name}: {text}");
        assert!(r.warnings.is_empty(), "{name}: {:?}", r.warnings);
    }
}

/// A gradient of one spot ink named for a process plate is a shading in that process ink. In PDF/A,
/// and where the file keeps the colors shown, it is a Separation shading in the swatch's color, and
/// one with other inks is in the colors of its stops.
#[test]
fn a_gradient_of_one_spot_ink_named_for_a_process_plate_is_in_that_ink() {
    let paper = GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let d = named_inks_doc(&["Black"], vec![named_stop("Black", 0.0, 0.75), paper], false);
    let r = pdf(&d, json!({}));
    let text = String::from_utf8_lossy(&r.bytes);
    assert!(text.contains("[/DeviceN[/Black]/DeviceCMYK") && !text.contains("[/Separation/Black"), "{text}");
    assert!(has_tints(&text, "/C0", &[0.75]) && has_tints(&text, "/C1", &[0.0]), "{text}");
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);

    let mixed = named_inks_doc(&["Black"], vec![named_stop("Black", 0.0, 0.75), gold_stop(1.0, 1.0)], false);
    let composite = |d: &Document| print(d, &PrintOptions { colors: DocumentColors::Profile, uncompressed: true, ..Default::default() }).unwrap();
    let archival = PdfSettings { standard: Standard::PdfA2b, compatibility: Standard::PdfA2b.version(), ..PdfOptions::uncompressed().settings };
    let archived = |d: &Document| export_with_report(d, &PdfOptions { settings: archival.clone(), ..Default::default() }).unwrap();
    let (one, two, a_one, a_two) = (composite(&d), composite(&mixed), archived(&d), archived(&mixed));
    for (what, one, two, warnings, lost) in [
        ("composite print", one.bytes, two.bytes, two.warnings, "with a spot color named for a process ink, lose the spot ink"),
        ("PDF/A", a_one.bytes, a_two.bytes, a_two.warnings, "without the spot ink in PDF/A files"),
    ] {
        let (one, two) = (String::from_utf8_lossy(&one), String::from_utf8_lossy(&two));
        assert!(one.contains("[/Separation/Black") && !one.contains("/DeviceN"), "{what}: {one}");
        assert!(two.contains("/ShadingType 2") && !two.contains("/DeviceN") && !two.contains("/Gold"), "{what}: {two}");
        assert!(warnings.iter().any(|w| w.contains(lost)), "{what}: {warnings:?}");
    }
}

/// The uncompressed PDF of [`gold_gradient_doc`].
fn gold_gradient_pdf(stops: Vec<GradientStop>, perceptual: bool) -> String {
    let d = gold_gradient_doc(stops, perceptual);
    String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned()
}

/// A CMYK document whose rectangle is filled with gradient `stops` (Perceptual when `perceptual`),
/// with spot swatch "Gold" (C0 M20 Y80 K10).
fn gold_gradient_doc(stops: Vec<GradientStop>, perceptual: bool) -> Document {
    let mut g = Gradient::new(GradientKind::Linear, stops);
    if perceptual {
        g.method = GradientMethod::Perceptual;
    }
    gold_doc(g)
}

/// [`gold_gradient_doc`] with gradient `g`.
fn gold_doc(g: Gradient) -> Document {
    let mut d = doc(ColorMode::Cmyk, &[]);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let l = d.layers[0].id;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A gradient stop at `offset` linked to "Gold" at `tint`.
fn gold_stop(offset: f32, tint: f32) -> GradientStop {
    let mut s = GradientStop::new(offset, Color::cmyk(0.0, 0.2, 0.8, 0.1).tinted(tint));
    s.swatch = Some("Gold".into());
    s.tint = tint;
    s
}

/// A midpoint stored outside 0.01..=0.99 is written where the gradient draws it, in a shading of
/// one ink and in one of two.
#[test]
fn spot_gradients_write_a_midpoint_out_of_range_where_it_is_drawn() {
    for (midpoint, bounds) in [(0.0, "/Bounds[0.01]"), (1.0, "/Bounds[0.99]")] {
        let gold = GradientStop { midpoint, ..gold_stop(0.0, 0.8) };
        let one = gold_gradient_pdf(vec![gold.clone(), gold_stop(1.0, 0.4)], false);
        assert!(one.contains("[/Separation/Gold/") && one.contains(bounds), "midpoint {midpoint}, one ink: {one}");
        let two = gold_gradient_pdf(vec![gold, GradientStop::new(1.0, Color::cmyk(0.5, 0.0, 0.0, 0.0))], false);
        assert!(two.contains("[/DeviceN[/Cyan/Gold]") && two.contains(bounds), "midpoint {midpoint}, two inks: {two}");
    }
}

/// The tints of one ink, and the inks of two, run on the curve of a Smooth midpoint: in more parts
/// than the two of a Straight one.
#[test]
fn spot_inks_follow_a_smooth_midpoint() {
    let gold = GradientStop { midpoint: 0.8, ..gold_stop(0.0, 0.8) };
    let cyan = GradientStop::new(1.0, Color::cmyk(0.5, 0.0, 0.0, 0.0));
    for (space, last) in [("[/Separation/Gold/", gold_stop(1.0, 0.4)), ("[/DeviceN[/Cyan/Gold]", cyan)] {
        let straight = Gradient::new(GradientKind::Linear, vec![gold.clone(), last]);
        let smooth = Gradient { midpoints: vectorcraft_color::MidpointCurve::Smooth, ..straight.clone() };
        let [two, many] = [straight, smooth].map(|g| {
            let text = String::from_utf8_lossy(&export(&gold_doc(g), &PdfOptions::uncompressed()).unwrap()).into_owned();
            assert!(text.contains(space), "{text}");
            text.split("/Bounds[").nth(1).and_then(|b| b.split(']').next()).map_or(0, |b| b.split_whitespace().count() + 1)
        });
        assert!(two == 2 && many > 6, "{space}: {two} and {many} parts");
    }
}

/// A gradient that repeats so often that its runs hold more Smooth midpoints between two inks than
/// are drawn Smooth is exported with them Straight, and says so.
#[test]
fn straightened_midpoints_between_repeated_inks_are_reported() {
    let ink = |i: u8| {
        let offset = f32::from(i) / 3.0;
        let stop = if i.is_multiple_of(2) { gold_stop(offset, 0.8) } else { GradientStop::new(offset, Color::cmyk(0.5, 0.0, 0.0, 0.0)) };
        GradientStop { midpoint: 0.8, ..stop }
    };
    for (repeats, reported) in [(20, false), (100, true)] {
        let g = Gradient {
            midpoints: vectorcraft_color::MidpointCurve::Smooth,
            spread: vectorcraft_color::GradientSpread::Repeat,
            repeats,
            ..Gradient::new(GradientKind::Linear, (0..4).map(ink).collect())
        };
        // Along a stroke, which is written as slices, as well as in a fill.
        let mut along = gold_doc(Gradient::default());
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
        let mut look = Appearance::basic(Paint::None, paint, 4.0);
        look.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
        let n = Node::path(along.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), look);
        along.insert(Some(along.layers[0].id), 0, n).unwrap();
        for (d, what) in [(gold_doc(g), "fill"), (along, "stroke")] {
            let r = export_with_report(&d, &PdfOptions::default()).unwrap();
            assert_eq!(r.warnings.iter().any(|w| w.contains("Smooth midpoints")), reported, "{what} {repeats}: {:?}", r.warnings);
        }
    }
}

/// With more Smooth midpoints than are drawn on their curves, a repeating gradient between a gray and a CMYK color
/// has stops on the curves. In a CMYK document they hold the two colors' inks, as the canvas shows them, and so do
/// those of an RGB document converted to CMYK.
#[test]
fn the_repeated_curves_between_a_gray_and_cyan_hold_their_inks() {
    let stop = |i: u8| {
        let color = if i.is_multiple_of(2) { Color::gray(1.0) } else { Color::cmyk(1.0, 0.0, 0.0, 0.0) };
        GradientStop { midpoint: 0.8, ..GradientStop::new(f32::from(i) / 3.0, color) }
    };
    let g = Gradient {
        midpoints: vectorcraft_color::MidpointCurve::Smooth,
        spread: vectorcraft_color::GradientSpread::Repeat,
        repeats: 100,
        ..Gradient::new(GradientKind::Linear, (0..4).map(stop).collect())
    };
    let mut d = gold_doc(g);
    for (mode, set) in [(ColorMode::Cmyk, json!({})), (ColorMode::Rgb, to_own_cmyk())] {
        d.color_mode = mode;
        let text = String::from_utf8_lossy(&pdf(&d, set).bytes).into_owned();
        let inks: Vec<Vec<f32>> = text
            .split("/C0[")
            .skip(1)
            .map(|f| f.split(']').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect())
            .filter(|v: &Vec<f32>| v.len() == 4)
            .collect();
        assert!(inks.iter().filter(|v| v[0] > 0.1 && v[3] > 0.1).count() > 2, "{mode:?}: stops between the colors: {inks:?}");
        let odd: Vec<_> = inks.iter().filter(|v| (v[0] + v[3] - 1.0).abs() > 0.01 || v[1].max(v[2]) > 0.01).collect();
        assert!(odd.is_empty(), "{mode:?}: other inks: {odd:?}");
    }
}

/// A gradient that repeats so often that its runs have no room for every stop along the curves of
/// its Smooth midpoints is exported with fewer of them, and says so.
#[test]
fn simplified_curves_of_repeated_midpoints_are_reported() {
    let stop = |i: u8| {
        let color = if i.is_multiple_of(2) { Color::BLACK } else { Color::WHITE };
        GradientStop { midpoint: 0.8, ..GradientStop::new(f32::from(i) / 129.0, color) }
    };
    // One that mirrors a turn around the hue wheel is repeated from the stops along its curve.
    let (even, mirrored) = (vectorcraft_color::GradientSpread::Repeat, vectorcraft_color::GradientSpread::Reflect);
    // A fill with it is written as an image, which leaves out no stops. Along a stroke, it is written
    // as slices of those stops.
    let cases = [
        (GradientMethod::Classic, even, 3, [false, false]),
        (GradientMethod::Classic, even, 100, [true, true]),
        (GradientMethod::HueClockwise, mirrored, 100, [false, true]),
    ];
    for (method, spread, repeats, [in_fill, along_stroke]) in cases {
        let g = Gradient {
            midpoints: vectorcraft_color::MidpointCurve::Smooth,
            method,
            spread,
            repeats,
            ..Gradient::new(GradientKind::Linear, (0..=129).map(stop).collect())
        };
        // Along a stroke, which is written as slices, as well as in a fill.
        let mut along = gold_doc(Gradient::default());
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
        let mut look = Appearance::basic(Paint::None, paint, 4.0);
        look.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
        let n = Node::path(along.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), look);
        along.insert(Some(along.layers[0].id), 0, n).unwrap();
        for (d, what, reported) in [(gold_doc(g), "fill", in_fill), (along, "stroke", along_stroke)] {
            let r = export_with_report(&d, &PdfOptions::default()).unwrap();
            let warned = r.warnings.iter().any(|w| w.contains("fewer stops along the curves of their Smooth midpoints"));
            assert_eq!(warned, reported, "{what} {method:?} {repeats}: {:?}", r.warnings);
        }
    }
}

#[test]
fn perceptual_spot_gradient_stops_keep_their_own_tints() {
    let paper = GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let text = gold_gradient_pdf(vec![gold_stop(0.0, 0.8), gold_stop(0.5, 0.4), paper], true);
    assert!(text.contains("/FunctionType 3"), "tints on the curve: {text}");
    // The one-tint ends of the stitched functions, in order along the gradient.
    let ends = |key: &str| -> Vec<String> {
        text.match_indices(key)
            .filter_map(|(i, _)| text.get(i + key.len()..)?.split(']').next())
            .filter(|v| !v.contains(' '))
            .map(str::to_string)
            .collect()
    };
    let (c0, c1) = (ends("/C0["), ends("/C1["));
    assert_eq!(c0.first().map(String::as_str), Some("0.8"), "the first stop's 80%: {c0:?}");
    assert_eq!(c1.last().map(String::as_str), Some("0"), "paper white adds no ink: {c1:?}");
    assert!(c1.iter().any(|v| v == "0.4") && c0.iter().any(|v| v == "0.4"), "the middle stop's 40%: {c0:?} {c1:?}");
}

#[test]
fn spot_gradients_keep_a_trace_of_process_ink_at_a_light_stop() {
    for light in [Color::cmyk(0.0, 0.0, 0.0, 0.001), Color::Gray { k: 0.001 }] {
        for perceptual in [false, true] {
            let text = gold_gradient_pdf(vec![gold_stop(0.0, 1.0), GradientStop::new(1.0, light)], perceptual);
            assert!(text.contains("[/DeviceN[/Black/Gold]"), "{light:?}, perceptual {perceptual}: K 0.1% is ink, not paper");
        }
    }
}

/// The export with `settings` of a document of `mode` whose rectangle is filled with a gradient
/// from spot swatch "Gold" to `other` (Perceptual when `perceptual`): its text and its warnings.
fn gold_to(mode: ColorMode, other: Color, perceptual: bool, settings: Value) -> (String, Vec<String>) {
    let mut d = doc(mode, &[]);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    let method = if perceptual { GradientMethod::Perceptual } else { GradientMethod::Classic };
    let g = Gradient { method, ..Gradient::new(GradientKind::Linear, vec![gold_stop(0.0, 1.0), GradientStop::new(1.0, other)]) };
    let l = d.layers[0].id;
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(Some(l), 0, n).unwrap();
    let r = pdf(&d, settings);
    (String::from_utf8_lossy(&r.bytes).into_owned(), r.warnings)
}

/// Does an array under `key` (`/C0` or `/C1`) of a function in `text` hold the numbers `want`?
fn has_tints(text: &str, key: &str, want: &[f32]) -> bool {
    has_numbers(text, key, want, 1e-4)
}

/// [`has_tints`] with each number less than `within` from the one wanted.
fn has_numbers(text: &str, key: &str, want: &[f32], within: f32) -> bool {
    // Every array is read before one is compared, so a value that isn't a number always fails.
    let numbers = |array: &str| array.split_whitespace().map(|v| v.parse().unwrap()).collect();
    let arrays: Vec<Vec<f32>> = text.split(&format!("{key}[")).skip(1).filter_map(|rest| rest.split(']').next()).map(numbers).collect();
    arrays.iter().any(|got| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < within))
}

/// A Gold stop at a tint of 0 whose process plates are all 0 adds no ink: beside an RGB stop the
/// gradient keeps the RGB colors its stops store. One at a tint above 0 is that tint of Gold alone.
#[test]
fn a_spot_stop_with_empty_process_plates_prints_only_its_tint() {
    let bare = |offset: f32, tint: f32, color: Color| GradientStop { color, plates: Some([0.0; 4]), ..gold_stop(offset, tint) };
    for method in [GradientMethod::Classic, GradientMethod::Perceptual] {
        let written = |stops: Vec<GradientStop>| {
            let mut d = doc(ColorMode::Rgb, &[]);
            d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
            let g = Gradient { method, ..Gradient::new(GradientKind::Linear, stops) };
            let look = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0);
            let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), look);
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let r = pdf(&d, json!({}));
            (String::from_utf8_lossy(&r.bytes).into_owned(), r.warnings)
        };
        let (text, warnings) = written(vec![bare(0.0, 0.0, Color::WHITE), GradientStop::new(1.0, Color::rgb(0.2, 0.4, 0.8))]);
        assert!(!text.contains("/Gold") && !text.contains("/DeviceN"), "{method:?}: {text}");
        if method == GradientMethod::Classic {
            assert!(has_tints(&text, "/C0", &[1.0, 1.0, 1.0]) && has_tints(&text, "/C1", &[0.2, 0.4, 0.8]), "{text}");
        }
        assert!(!warnings.iter().any(|w| w.contains("spot")), "{method:?}: {warnings:?}");
        let (text, _) = written(vec![bare(0.0, 1.0, Color::WHITE), GradientStop::new(1.0, Color::WHITE)]);
        assert!(text.contains("[/Separation/Gold") && !text.contains("/DeviceN"), "{method:?}: {text}");
    }
}

const SEPARATED: &str = "written in CMYK, so the spot ink keeps its plate";

/// Where RGB and Lab colors stay RGB and Lab, a gradient from a spot ink to one is a DeviceN
/// shading of the ink and the CMYK amounts of that color, with a warning.
#[test]
fn spot_gradients_to_rgb_and_lab_stops_keep_the_ink() {
    let to_rgb = json!({"output": {"conversion": "destination", "destination": SRGB}});
    let source = cms::active();
    for (mode, settings) in [
        (ColorMode::Rgb, json!({})),
        (ColorMode::Rgb, json!({"output": {"profiles": "all"}})),
        (ColorMode::Rgb, to_rgb.clone()),
        (ColorMode::Cmyk, to_rgb),
    ] {
        for other in [Color::rgb(0.2, 0.7, 0.4), Color::lab(50.0, 40.0, -30.0)] {
            let inks = source.to_cmyk(&other, source.settings().intent);
            let mut names = String::new();
            let (mut first, mut last) = (vec![], vec![]);
            for (name, v) in ["/Cyan", "/Magenta", "/Yellow", "/Black"].into_iter().zip(inks) {
                if v > 0.0 {
                    names.push_str(name);
                    first.push(0.0);
                    last.push(v);
                }
            }
            assert!(!last.is_empty(), "{other:?} has process ink");
            first.push(1.0);
            last.push(0.0);
            for perceptual in [false, true] {
                let what = format!("{mode:?}, {settings}, {other:?}, perceptual {perceptual}");
                let (text, warnings) = gold_to(mode, other, perceptual, settings.clone());
                assert!(text.contains(&format!("[/DeviceN[{names}/Gold]")), "{what}: {text}");
                assert!(!text.contains("/Subtype/Image"), "{what}: a shading");
                assert!(has_tints(&text, "/C0", &first), "{what}: Gold alone at the first stop: {text}");
                assert!(has_tints(&text, "/C1", &last), "{what}: {last:?} at the last stop: {text}");
                assert_eq!(warnings.iter().filter(|w| w.contains(SEPARATED)).count(), 1, "{what}: {warnings:?}");
                assert!(!warnings.iter().any(|w| w.contains("without the spot ink")), "{what}: {warnings:?}");
            }
        }
    }
}

/// A CMYK stop beside a spot ink keeps its own inks when the export converts colors to RGB, with a
/// warning. A stop of paper white has no ink to convert, a gray one is black ink with any destination,
/// and nothing is converted without a destination.
#[test]
fn spot_gradients_to_cmyk_stops_keep_the_inks_with_an_rgb_destination() {
    let cyan = Color::cmyk(0.6, 0.0, 0.0, 0.0);
    let to_rgb = json!({"output": {"conversion": "destination", "destination": SRGB}});
    let reported = |warnings: &[String]| warnings.iter().filter(|w| *w == CMYK_KEPT_BESIDE_SPOT).count();
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for perceptual in [false, true] {
            let (text, warnings) = gold_to(mode, cyan, perceptual, to_rgb.clone());
            let what = format!("{mode:?}, perceptual {perceptual}");
            assert!(text.contains("[/DeviceN[/Cyan/Gold]") && !text.contains("/Subtype/Image"), "{what}: {text}");
            assert!(has_tints(&text, "/C1", &[0.6, 0.0]), "{what}: {text}");
            assert!(!warnings.iter().any(|w| w.contains(SEPARATED)), "{what}: {warnings:?}");
            assert_eq!(reported(&warnings), 1, "{what}: {warnings:?}");
            let (_, warnings) = gold_to(mode, Color::cmyk(0.0, 0.0, 0.0, 0.0), perceptual, to_rgb.clone());
            assert_eq!(reported(&warnings), 0, "{what}, to paper: {warnings:?}");
            let (text, warnings) = gold_to(mode, Color::gray(0.5), perceptual, to_rgb.clone());
            assert!(text.contains("[/DeviceN[/Black/Gold]") && has_tints(&text, "/C1", &[0.5, 0.0]), "{what}, to gray: {text}");
            assert_eq!(reported(&warnings), 0, "{what}, to gray: {warnings:?}");
            let (_, warnings) = gold_to(mode, cyan, perceptual, json!({}));
            assert_eq!(reported(&warnings), 0, "{what}, not converted: {warnings:?}");
        }
    }
}

/// The process plates that a spot stop prints with its tint stay as they are when the export converts
/// colors to RGB, with the same warning. Plates without ink give none.
#[test]
fn the_process_plates_of_a_spot_stop_stay_with_an_rgb_destination() {
    for (plates, count) in [([0.1, 0.2, 0.3, 0.4], 1), ([0.0; 4], 0)] {
        let mut d = doc(ColorMode::Cmyk, &[]);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
        let stops = vec![GradientStop { plates: Some(plates), ..gold_stop(0.0, 0.6) }, gold_stop(1.0, 1.0)];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let l = d.layers[0].id;
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
        d.insert(Some(l), 0, n).unwrap();
        let r = pdf(&d, json!({"output": {"conversion": "destination", "destination": SRGB}}));
        let text = String::from_utf8_lossy(&r.bytes).into_owned();
        assert_eq!(has_tints(&text, "/C0", &[0.1, 0.2, 0.3, 0.4, 0.6]), count == 1, "{plates:?}: {text}");
        assert_eq!(r.warnings.iter().filter(|w| *w == CMYK_KEPT_BESIDE_SPOT).count(), count, "{plates:?}: {:?}", r.warnings);
    }
}

/// Opacity mask art, a gradient along a stroke and a composite print job show the RGB color of a
/// stop beside a spot ink as it is: no DeviceN shading, and a warning that the ink is left out.
#[test]
fn spot_gradients_to_rgb_stops_keep_the_rgb_color_where_no_plate_is_kept() {
    use vectorcraft_doc::{OpacityMask, StrokeGradientMode};
    let curve = || shapes::ellipse(Rect::new(20.0, 20.0, 100.0, 80.0));
    for method in [GradientMethod::Classic, GradientMethod::Perceptual] {
        let stops = vec![gold_stop(0.0, 1.0), GradientStop::new(1.0, Color::rgb(0.2, 0.7, 0.4))];
        let g = Gradient { method, ..Gradient::new(GradientKind::Linear, stops) };
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
        let with = |ap: Appearance, masked: bool| {
            let mut d = doc(ColorMode::Rgb, &[]);
            d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
            let mut n = Node::path(d.alloc_id(), curve(), ap);
            if masked {
                let mut object = Node::path(d.alloc_id(), curve(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                object.extras_mut().mask = Some(Box::new(OpacityMask::new(n, true)));
                n = object;
            }
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            d
        };
        let filled = Appearance::basic(paint.clone(), Paint::None, 0.0);
        let mut along = Appearance::basic(Paint::None, paint.clone(), 6.0);
        along.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
        let print_options = PrintOptions { uncompressed: true, ..Default::default() };
        let printed = print(&with(filled.clone(), false), &print_options).unwrap();
        let mask = pdf(&with(filled.clone(), true), json!({}));
        let stroke = pdf(&with(along, false), json!({}));
        for (what, bytes, warnings) in
            [("mask", mask.bytes, mask.warnings), ("along a stroke", stroke.bytes, stroke.warnings), ("print", printed.bytes, printed.warnings)]
        {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("/DeviceN"), "{what}, {method:?}: {text}");
            assert!(!warnings.iter().any(|w| w.contains(SEPARATED)), "{what}, {method:?}: {warnings:?}");
            assert!(warnings.iter().any(|w| w.contains("spot")), "{what}, {method:?}: {warnings:?}");
        }
        // The same gradient as a fill keeps the ink.
        let r = pdf(&with(filled, false), json!({}));
        assert!(String::from_utf8_lossy(&r.bytes).contains("/Gold]"), "{method:?}: {:?}", r.warnings);
    }
}

/// PDF/A allows no calculator function, which a DeviceN space needs: a gradient that mixes a spot
/// ink with other colors is written in process colors with a warning, and one of the ink alone
/// keeps its Separation shading.
#[test]
fn spot_gradients_mixed_with_other_colors_export_to_pdf_a_in_process_colors() {
    for (mode, other) in [
        (ColorMode::Cmyk, Color::cmyk(1.0, 0.0, 0.0, 0.0)),
        (ColorMode::Rgb, Color::cmyk(1.0, 0.0, 0.0, 0.0)),
        (ColorMode::Rgb, Color::rgb(0.2, 0.7, 0.4)),
    ] {
        for (perceptual, warning) in [(false, "without the spot ink in PDF/A files"), (true, "spot colors in gradients exported as images")] {
            let what = format!("{mode:?}, {other:?}, perceptual {perceptual}");
            let (text, warnings) = gold_to(mode, other, perceptual, json!({"standard": "pdfA2b"}));
            assert!(!text.contains("/DeviceN"), "{what}: {text}");
            assert!(warnings.iter().any(|w| w.contains(warning)), "{what}: {warnings:?}");
        }
    }
    for perceptual in [false, true] {
        let (text, warnings) = gold_to(ColorMode::Rgb, Color::WHITE, perceptual, json!({"standard": "pdfA2b"}));
        assert!(text.contains("[/Separation/Gold") && !text.contains("/DeviceN"), "perceptual {perceptual}: {text}");
        assert!(!warnings.iter().any(|w| w.contains("spot")), "perceptual {perceptual}: {warnings:?}");
    }
}

/// A document of `mode` whose rectangle is filled with a gradient of the spot swatches `inks` (name
/// and color), evenly spaced, with `last` after them.
fn spot_ramp_doc(mode: ColorMode, inks: &[(String, Color)], last: Option<Color>) -> Document {
    let mut d = doc(mode, &[]);
    let intervals = inks.len() - 1 + usize::from(last.is_some());
    let mut stops = vec![];
    for (i, (name, color)) in inks.iter().enumerate() {
        d.swatches.push(Swatch { name: name.clone(), paint: Paint::solid(*color), global: true, spot: true });
        stops.push(GradientStop { swatch: Some(name.clone()), ..GradientStop::new(i as f32 / intervals as f32, *color) });
    }
    stops.extend(last.map(|color| GradientStop::new(1.0, color)));
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let l = d.layers[0].id;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The first `n` of "Gold" (C0 M20 Y80 K10), "Leaf" (C100 Y100) and more orange spot inks.
fn spot_ramp_inks(n: usize) -> Vec<(String, Color)> {
    let first = [("Gold".to_string(), Color::cmyk(0.0, 0.2, 0.8, 0.1)), ("Leaf".to_string(), Color::cmyk(1.0, 0.0, 1.0, 0.0))];
    first.into_iter().chain((2..).map(|i| (format!("Spot{i}"), ORANGE))).take(n).collect()
}

/// A gradient between two spot inks that a shading can't keep (PDF/A, more than eight inks in PDF
/// 1.4, a composite print job with an RGB stop) has the color the canvas shows halfway: half of each
/// ink printed over the other, not the average of the two colors. One that keeps its inks has no such
/// stop.
#[test]
fn a_shading_without_its_spot_inks_shows_them_printed_over_each_other() {
    // Half of Gold lets 1, 0.9, 0.6 and 0.95 of the light through and half of Leaf 0.5, 1, 0.5 and 1.
    // The average of the two has 0.9 of yellow.
    let half = [0.5, 0.1, 0.7, 0.05];
    let two = spot_ramp_doc(ColorMode::Cmyk, &spot_ramp_inks(2), None);
    let nine = spot_ramp_doc(ColorMode::Cmyk, &spot_ramp_inks(9), None);
    let mut repeated = two.clone();
    let n = &mut Arc::make_mut(&mut repeated.layers[0]).children_mut().unwrap()[0];
    let Paint::Gradient(g) = Arc::make_mut(n).appearance.items[0].paint_mut() else { panic!("a gradient fill") };
    (g.gradient.spread, g.gradient.repeats) = (GradientSpread::Repeat, 2);
    for (what, report, warning) in [
        ("PDF/A", standard_pdf(&two, json!({"standard": "pdfA2b"})), "without the spot ink in PDF/A files"),
        ("repeated in PDF/A", standard_pdf(&repeated, json!({"standard": "pdfA2b"})), "without the spot ink in PDF/A files"),
        ("nine inks in PDF 1.4", pdf(&nine, json!({"compatibility": "1.4"})), "can't share a DeviceN color space"),
    ] {
        let text = String::from_utf8_lossy(&report.bytes);
        assert!(!text.contains("/DeviceN") && !text.contains("/Subtype/Image"), "{what}: a shading in process colors: {text}");
        assert!(has_tints(&text, "/C1", &half), "{what}: {text}");
        assert!(report.warnings.iter().any(|w| w.contains(warning)), "{what}: {:?}", report.warnings);
    }

    // With an RGB stop, every stop is written in RGB.
    let mixed = spot_ramp_doc(ColorMode::Rgb, &spot_ramp_inks(2), Some(Color::rgb(0.2, 0.3, 0.9)));
    let job = print(&mixed, &PrintOptions { uncompressed: true, ..Default::default() }).unwrap();
    let text = String::from_utf8_lossy(&job.bytes);
    let [c, m, y, k] = half;
    assert!(!text.contains("/DeviceN"), "print: {text}");
    assert!(has_numbers(&text, "/C1", &Color::cmyk(c, m, y, k).to_rgb(), 0.004), "print: {text}");

    let kept = pdf(&two, json!({}));
    let text = String::from_utf8_lossy(&kept.bytes);
    assert!(text.contains("[/DeviceN[/Gold/Leaf]"), "{text}");
    assert!(!has_tints(&text, "/C1", &half), "the two inks mix in the viewer: {text}");
    assert!(!kept.warnings.iter().any(|w| w.contains("spot")), "{:?}", kept.warnings);
}

/// An RGB stop beside two spot inks that a CMYK document loses in PDF/A is reported as converted to
/// CMYK, in a gradient that runs once and in one that repeats.
#[test]
fn an_rgb_stop_beside_lost_spot_inks_is_reported_as_converted() {
    let mut d = spot_ramp_doc(ColorMode::Cmyk, &spot_ramp_inks(2), Some(Color::rgb(0.2, 0.3, 0.9)));
    for spread in [GradientSpread::Pad, GradientSpread::Repeat] {
        let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        let Paint::Gradient(g) = Arc::make_mut(n).appearance.items[0].paint_mut() else { panic!("a gradient fill") };
        (g.gradient.spread, g.gradient.repeats) = (spread, 2);
        let report = standard_pdf(&d, json!({"standard": "pdfA2b"}));
        let reported = report.warnings.iter().any(|w| w.contains("1 RGB colour") && w.contains("converted to CMYK"));
        assert!(reported, "{spread:?}: {:?}", report.warnings);
    }
}

/// An RGB stop of a conic gradient whose long spot overlaps make it an image is reported as converted
/// to CMYK: with the overlaps separated for the CMYK document, and in opacity mask art, which shows
/// them in RGB, only where a CMYK destination converts the image.
#[test]
fn an_rgb_stop_of_a_conic_image_is_reported_only_when_the_image_is_converted() {
    let inks: Vec<_> = (0..17).map(|i| (format!("Spot{i}"), ORANGE)).collect();
    let mut d = spot_ramp_doc(ColorMode::Cmyk, &inks, Some(Color::rgb(0.2, 0.3, 0.9)));
    let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
    let Paint::Gradient(g) = Arc::make_mut(n).appearance.items[0].paint_mut() else { panic!("a gradient fill") };
    g.gradient.kind = GradientKind::Conic;
    let mut masked = d.clone();
    let art = Arc::make_mut(&mut masked.layers[0]).children_mut().unwrap().remove(0);
    let black = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
    let mut under = Node::path(masked.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), black);
    under.extras_mut().mask = Some(Box::new(OpacityMask::new((*art).clone(), true)));
    masked.insert(Some(masked.layers[0].id), 0, under).unwrap();
    let to_cmyk = json!({"compatibility": "1.4", "output": {"conversion": "destination", "destination": GENERIC_CMYK}});
    let to_rgb = json!({"compatibility": "1.4", "output": {"conversion": "destination", "destination": SRGB}});
    let as_is = json!({"compatibility": "1.4"});
    for (what, d, settings, converted) in [
        ("CMYK destination", &d, &to_cmyk, true),
        ("sRGB destination", &d, &to_rgb, false),
        ("no conversion", &d, &as_is, true),
        ("mask art, CMYK destination", &masked, &to_cmyk, true),
        ("mask art, no conversion", &masked, &as_is, false),
    ] {
        let report = pdf(d, settings.clone());
        let text = String::from_utf8_lossy(&report.bytes);
        assert!(text.contains("/Subtype/Image") && !text.contains("/ShadingType"), "{what}: an image: {text}");
        let reported = report.warnings.iter().any(|w| w.contains("1 RGB colour") && w.contains("converted to CMYK"));
        assert_eq!(reported, converted, "{what}: {:?}", report.warnings);
    }
}

/// The overlaps of seventeen spot inks need more stops than a conic shading holds. PDF 1.4
/// draws the overlaps in a CMYK image. PDF 1.7 keeps the inks in a DeviceN shading.
#[test]
fn a_conic_gradient_draws_long_spot_overlaps_as_an_image_when_it_loses_its_inks() {
    use craft::pdf::syntax::object::Object;

    let inks: Vec<_> = (0..17).map(|i| (format!("Spot{i}"), ORANGE)).collect();
    let mut d = spot_ramp_doc(ColorMode::Cmyk, &inks, None);
    let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
    let Paint::Gradient(g) = Arc::make_mut(n).appearance.items[0].paint_mut() else { panic!("a gradient fill") };
    g.gradient.kind = GradientKind::Conic;
    let ramp = g.gradient.clone();
    assert!(ramp.expanded().nth(97).is_none(), "the ink stops fit in a shading");
    let shown = vectorcraft_doc::inks::shown_gradient(&d, &ramp).unwrap();
    assert!(shown.expanded().nth(97).is_some(), "more stops than a conic shading holds");

    let report = pdf(&d, json!({"compatibility": "1.4"}));
    let text = String::from_utf8_lossy(&report.bytes);
    assert!(text.contains("/Subtype/Image") && !text.contains("/ShadingType") && !text.contains("/DeviceN"), "{text}");
    let file = Pdf::new(Arc::new(report.bytes.clone())).unwrap();
    let images: Vec<Vec<u8>> = file
        .objects()
        .into_iter()
        .filter_map(|object| match object {
            Object::Stream(s) if s.dict().get::<Name<'_>>(b"ColorSpace").is_some_and(|n| n.as_ref() == b"DeviceCMYK") => {
                Some(s.decoded().unwrap().into_owned())
            }
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 1, "one CMYK image");
    // Every ink is full yellow. Halfway between two, half of each lets a quarter of the light through.
    let yellow: Vec<u8> = images[0].as_chunks::<4>().0.iter().map(|&[_, _, y, _]| y).collect();
    let (least, most) = yellow.iter().fold((255, 0), |(a, b), &y| (y.min(a), y.max(b)));
    assert!((185..=200).contains(&least) && most > 245, "yellow from {least} to {most}");
    for warning in [
        "gradients whose spot inks can't share a DeviceN color space are exported without the spot inks",
        "spot colors in gradients exported as images are written in process colors where the file keeps the colors shown \
         (opacity mask art, composite print jobs, and gradients along or across strokes), in PDF/A, in freeform and contour gradients, \
         in gradients mixed around the hue wheel, and in gradients with too many stops, inks that can't share a DeviceN image, \
         or too many pixels for their inks",
        "conic gradients drawn as pixels (dithered fills, ones mixed around the hue wheel, and Perceptual ones other than spot ink shadings), \
         in a PDF/A file or with more than 97 stops are exported as images",
    ] {
        assert!(report.warnings.iter().any(|w| w == warning), "{:?}", report.warnings);
    }

    let report = pdf(&d, json!({"compatibility": "1.7"}));
    let text = String::from_utf8_lossy(&report.bytes);
    assert!(text.contains("/ShadingType 1") && text.contains("/DeviceN") && !text.contains("/Subtype/Image"), "{text}");
}

/// The canvas takes an opacity mask from the colors on screen, so in the mask art of a CMYK document
/// two RGB spot inks overlap in display RGB, and the mix is separated after that.
#[test]
fn mask_art_between_two_spot_inks_overlaps_them_in_display_rgb() {
    use vectorcraft_doc::OpacityMask;
    let inks = [("Warm".to_string(), Color::rgb(1.0, 0.3, 0.0)), ("Sky".to_string(), Color::rgb(0.2, 0.4, 1.0))];
    let mut d = spot_ramp_doc(ColorMode::Cmyk, &inks, None);
    let id = d.layers[0].children().unwrap()[0].id;
    let art = Arc::unwrap_or_clone(d.remove(id).unwrap());
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), black);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, masked).unwrap();
    let report = standard_pdf(&d, json!({"standard": "pdfA2b"}));
    let text = String::from_utf8_lossy(&report.bytes);
    // Half of Warm lets 1, 0.65 and 0.5 of the light through and half of Sky 0.6, 0.7 and 1.
    let source = cms::active();
    let half = source.to_cmyk(&Color::rgb(0.6, 0.455, 0.5), source.settings().intent);
    assert!(has_numbers(&text, "/C1", &half, 0.01), "{half:?}: {text}");
}

/// [`gold_gradient_pdf`] with spot swatch "Leaf" (C100 Y100) in the document too.
fn gold_and_leaf_gradient_pdf(stops: Vec<GradientStop>, perceptual: bool) -> String {
    let mut d = doc(ColorMode::Cmyk, &[]);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    d.swatches.push(Swatch { name: "Leaf".into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 1.0, 0.0)), global: true, spot: true });
    let mut g = Gradient::new(GradientKind::Linear, stops);
    if perceptual {
        g.method = GradientMethod::Perceptual;
    }
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let l = d.layers[0].id;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(Some(l), 0, n).unwrap();
    String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned()
}

#[test]
fn gradients_name_only_the_spot_inks_of_stops_that_color_what_draws() {
    let black = |offset: f32, opacity: f32| GradientStop { opacity, ..GradientStop::new(offset, Color::cmyk(0.0, 0.0, 0.0, 1.0)) };
    let paper = |offset: f32| GradientStop::new(offset, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let leaf = |offset: f32, tint: f32| {
        let mut s = GradientStop::new(offset, Color::cmyk(1.0, 0.0, 1.0, 0.0).tinted(tint));
        s.swatch = Some("Leaf".into());
        s.tint = tint;
        s
    };
    let clear_gold = GradientStop { opacity: 0.0, ..gold_stop(0.4, 1.0) };
    for perceptual in [false, true] {
        // Gold in a stretch where every stop is clear, and Gold out of order, where the stops at 0
        // and 0.8 cover the stretches next to it: Gold colors nothing, so no Gold plate.
        let clear = vec![black(0.0, 1.0), black(0.2, 0.0), clear_gold.clone(), black(0.6, 0.0), black(1.0, 1.0)];
        let out_of_order = vec![black(0.0, 1.0), black(0.8, 1.0), gold_stop(0.2, 1.0), black(0.4, 1.0), black(1.0, 1.0)];
        // Gold at a tint of 0 prints no Gold ink.
        let no_tint = vec![gold_stop(0.0, 0.0), black(1.0, 1.0)];
        for (what, stops) in [("clear", clear), ("out of order", out_of_order), ("tint 0", no_tint)] {
            let text = gold_gradient_pdf(stops, perceptual);
            assert!(!text.contains("/Gold"), "{what}, perceptual {perceptual}: {text}");
            assert!(!text.contains("/DeviceN") && !text.contains("/Separation"), "{what}, perceptual {perceptual}: {text}");
        }
        // Without the Gold stop out of order, Leaf's tints over paper are a Separation shading.
        let leaf_only = vec![leaf(0.0, 1.0), leaf(0.8, 0.5), gold_stop(0.2, 1.0), paper(0.4), paper(1.0)];
        let text = gold_and_leaf_gradient_pdf(leaf_only, perceptual);
        assert!(text.contains("[/Separation/Leaf/") && !text.contains("/Gold") && !text.contains("/DeviceN"), "perceptual {perceptual}: {text}");
        // A clear Gold stop next to an opaque one colors the stretch between them.
        let text = gold_gradient_pdf(vec![black(0.0, 1.0), clear_gold.clone(), black(1.0, 1.0)], perceptual);
        assert!(text.contains("[/DeviceN[/Black/Gold]"), "perceptual {perceptual}: {text}");
    }
    // Gold at a tint of 0 over a 30% cyan plate (a DeviceN gradient read from a PDF) keeps its
    // process plate in the same space.
    let plated = GradientStop { plates: Some([0.3, 0.0, 0.0, 0.0]), ..gold_stop(1.0, 0.0) };
    let text = gold_gradient_pdf(vec![GradientStop::new(0.0, Color::cmyk(0.3, 0.0, 0.0, 0.0)), plated], false);
    assert!(text.contains("[/DeviceN[/Cyan/Gold]"), "{text}");
}

/// The process plates of a spot stop are converted as the page's CMYK colors are.
#[test]
fn a_destination_converts_the_process_plates_of_a_spot_stop() {
    let ink = Color::cmyk(0.1, 0.2, 0.3, 0.4);
    let mut d = doc(ColorMode::Cmyk, &[]);
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    let stop = |offset| GradientStop { plates: Some([0.1, 0.2, 0.3, 0.4]), ..gold_stop(offset, 0.6) };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0), stop(1.0)]))));
    let l = d.layers[0].id;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(Some(l), 0, n).unwrap();
    // The inks of the DeviceN shading, those that print, and their tints at its start.
    let start = |conversion: &str, inks: [f32; 4]| -> Vec<f32> {
        let named: String = ["/Cyan", "/Magenta", "/Yellow", "/Black"].iter().zip(inks).filter(|(_, v)| *v > 0.0).map(|(name, _)| *name).collect();
        let printed = inks.iter().filter(|v| **v > 0.0).count() + 1;
        let bytes = pdf(&d, json!({"output": {"conversion": conversion, "destination": DEVICE_CMYK}})).bytes;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let starts =
            text.split("/C0[").skip(1).map(|t| t.split(']').next().unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect::<Vec<f32>>());
        assert!(text.contains(&format!("[/DeviceN[{named}/Gold]")), "{named}: {text}");
        starts.into_iter().find(|v| v.len() == printed && v.ends_with(&[0.6])).unwrap_or_else(|| panic!("no shading of {named}/Gold: {text}"))
    };
    assert!(close(&start("preserveNumbers", [0.1, 0.2, 0.3, 0.4]), &[0.1, 0.2, 0.3, 0.4, 0.6]));
    // The separation can leave a process ink out: the shading then does not name it.
    let separated = to_cmyk(DEVICE_CMYK).lab_to_cmyk(cms::active().lab(&ink), cms::active_settings().intent);
    let mut expected: Vec<f32> = separated.into_iter().filter(|v| *v > 0.0).collect();
    expected.push(0.6);
    let converted = start("destination", separated);
    assert!(close(&converted, &expected), "{converted:?} vs {expected:?}");
}

#[test]
fn converting_to_rgb_turns_cmyk_into_rg() {
    let ink = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let d = doc(ColorMode::Cmyk, &[ink]);
    assert_eq!(colours(&pdf(&d, json!({})).bytes)[0].0, "k");
    let c = colours(&pdf(&d, json!({"output": {"conversion": "preserveNumbers", "destination": SRGB}})).bytes);
    assert!(c[0].0 == "rg" && close(&c[0].1, &q8(&cms::active().display_rgb(&ink))), "{c:?}");
}

#[test]
fn an_unknown_destination_is_refused() {
    let d = doc(ColorMode::Rgb, &[Color::BLACK]);
    let set: PdfSettings = serde_json::from_value(json!({"output": {"conversion": "destination", "destination": "No Such Press"}})).unwrap();
    let profiles = ActiveProfiles::default();
    assert!(matches!(set.check(&profiles), Err(e) if e.message.contains("No Such Press")));
    assert!(export(&d, &PdfOptions { settings: set, ..Default::default() }).is_err());
    // Not converting, the destination doesn't matter.
    let set: PdfSettings = serde_json::from_value(json!({"output": {"destination": "No Such Press"}})).unwrap();
    assert!(set.check(&profiles).is_ok());
}

#[test]
fn profiles_tag_colours_with_icc_based_spaces() {
    let d = doc(ColorMode::Rgb, &[Color::rgb(0.2, 0.4, 0.6), Color::cmyk(0.1, 0.2, 0.3, 0.4), Color::Gray { k: 0.5 }]);
    let none = pdf(&d, json!({}));
    assert!(icc_profiles(&none.bytes).is_empty());
    assert!(colours(&none.bytes).iter().all(|c| c.0 != "scn"));
    let all = pdf(&d, json!({"output": {"profiles": "all"}}));
    let profiles = icc_profiles(&all.bytes);
    let mut n: Vec<i32> = profiles.iter().map(|p| p.0).collect();
    n.sort();
    assert_eq!(n, [1, 3, 4], "grey, RGB and CMYK spaces");
    assert!(profiles.iter().any(|p| p.0 == 4 && p.1 == *cms::icc_bytes(&cms::active_settings().cmyk).unwrap()), "the working CMYK profile");
    assert!(colours(&all.bytes).iter().all(|c| c.0 == "scn"), "{:?}", colours(&all.bytes));
    // The destination profile tags converted colours.
    let dest = pdf(&d, json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK, "profiles": "destination"}}));
    let profiles = icc_profiles(&dest.bytes);
    assert!(profiles.iter().any(|p| p.0 == 4 && p.1 == *cms::icc_bytes(DEVICE_CMYK).unwrap()), "the destination");
    // Tagged source profiles: only a document that was assigned profiles is tagged.
    assert!(icc_profiles(&pdf(&d, json!({"output": {"profiles": "taggedSource"}})).bytes).is_empty());
    let mut tagged = d.clone();
    tagged.color_profiles.cmyk = Some(GENERIC_CMYK.into());
    assert_eq!(icc_profiles(&pdf(&tagged, json!({"output": {"profiles": "taggedSource"}})).bytes).len(), 3);
}

#[test]
fn tagged_cmyk_documents_blend_in_the_cmyk_profile_space() {
    let mut d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    n.opacity = 0.5;
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    let r = pdf(&d, json!({"output": {"profiles": "all"}}));
    let text = String::from_utf8_lossy(&r.bytes);
    let group = text.split("/Group<<").nth(1).unwrap();
    let cs: i32 = group.split("/CS ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let space = text.split(&format!("\n{cs} 0 obj\n")).nth(1).unwrap();
    let stream: i32 = space.strip_prefix("[/ICCBased ").unwrap().split(' ').next().unwrap().parse().unwrap();
    let file = Pdf::new(Arc::new(r.bytes.clone())).unwrap();
    assert_eq!(file.xref().get::<Stream<'_>>(ObjectIdentifier::new(stream, 0)).unwrap().dict().get::<i32>(b"N"), Some(4), "{group}");
}

/// A 4 × 4 PNG of one colour.
fn png(rgb: [u8; 3]) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, rgb.repeat(16))
        .unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

fn image_doc(bytes: Vec<u8>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("img".into(), ImageBlob::new("image/png", bytes));
    let image =
        ImageObject { key: "img".into(), width: 4, height: 4, xf: Affine::scale(10.0), link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The colour of the first image of the PDF `bytes` imports as, at its first pixel.
fn first_pixel(bytes: &[u8]) -> [u8; 3] {
    let back = import(bytes).unwrap();
    let blob = back.images.values().next().unwrap();
    craft_image_codecs::decode(&blob.bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgb8()
        .get_pixel(0, 0)
        .0
}

#[test]
fn images_are_converted_too() {
    let d = image_doc(png([200, 40, 30]));
    let plain = pdf(&d, json!({}));
    assert!(String::from_utf8_lossy(&plain.bytes).contains("/ColorSpace/DeviceRGB"));
    let r = pdf(&d, json!({"output": {"conversion": "preserveNumbers", "destination": GENERIC_CMYK}}));
    assert!(String::from_utf8_lossy(&r.bytes).contains("/ColorSpace/DeviceCMYK"), "a CMYK image");
    // Converted to CMYK and compressed with JPEG: a CMYK JPEG.
    let jpeg =
        pdf(&d, json!({"compression": {"color": {"compression": "jpeg"}}, "output": {"conversion": "destination", "destination": GENERIC_CMYK}}));
    let t = String::from_utf8_lossy(&jpeg.bytes);
    assert!(t.contains("/DCTDecode") && t.contains("/ColorSpace/DeviceCMYK"), "{t}");
    assert!(jpeg.warnings.is_empty(), "{:?}", jpeg.warnings);
    // An RGB destination other than sRGB changes the pixels (unless their numbers are kept).
    assert_eq!(first_pixel(&plain.bytes), [200, 40, 30]);
    let p3 = |conversion: &str| first_pixel(&pdf(&d, json!({"output": {"conversion": conversion, "destination": cms::DISPLAY_P3}})).bytes);
    assert_ne!(p3("destination"), [200, 40, 30]);
    assert_eq!(p3("preserveNumbers"), [200, 40, 30]);
    // Grey images stay grey.
    let grey = image_doc(png([90, 90, 90]));
    let r = pdf(&grey, json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}}));
    assert!(String::from_utf8_lossy(&r.bytes).contains("/ColorSpace/DeviceGray"));
}

#[test]
fn printers_marks_keep_their_inks() {
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(0.0, 0.0, 1.0, 0.0)]);
    let r = pdf(&d, json!({"marks": {"colorBars": true}, "output": {"conversion": "destination", "destination": SRGB}}));
    let ops: Vec<String> = colours(&r.bytes).into_iter().map(|c| c.0).collect();
    assert!(ops.contains(&"rg".to_string()) && ops.contains(&"k".to_string()), "art converted, colour bars kept: {ops:?}");
}

/// The catalog's output intent of `bytes` (opened with `password`).
fn output_intent(bytes: &[u8], password: Option<&str>, f: impl FnOnce(&Dict<'_>)) {
    let file = crate::pages::open(bytes, password).unwrap();
    let xref = file.xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id()).unwrap();
    let intents = catalog.get::<Array<'_>>(b"OutputIntents").unwrap();
    f(&intents.iter::<Dict<'_>>().next().unwrap());
}

#[test]
fn the_output_intent_embeds_its_profile_and_trapped_is_written() {
    let mut d = doc(ColorMode::Cmyk, &[Color::cmyk(0.0, 0.0, 1.0, 0.0)]);
    let out = json!({"outputIntent": GENERIC_CMYK, "outputCondition": "Coated (press)", "outputConditionId": "Généric", "registry": "http://example.com", "trapped": true});
    for (title, password) in [("Poster", None), ("", None), ("Poster", Some("secret"))] {
        d.title = title.into();
        let mut set = json!({"output": out});
        if let Some(p) = password {
            set["security"] = json!({"openPassword": p});
        }
        let r = pdf(&d, set);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        output_intent(&r.bytes, password, |oi| {
            assert_eq!(oi.get::<Name<'_>>(b"S").unwrap().as_ref(), b"GTS_PDFX");
            let text = |k: &[u8]| oi.get::<craft::pdf::syntax::object::String<'_>>(k).map(|s| s.as_bytes().to_vec());
            assert_eq!(text(b"OutputCondition").unwrap(), b"Coated (press)");
            assert_eq!(text(b"RegistryName").unwrap(), b"http://example.com");
            // Non-ASCII text is UTF-16 with its byte order mark.
            let id: Vec<u8> = [0xFE, 0xFF].into_iter().chain("Généric".encode_utf16().flat_map(u16::to_be_bytes)).collect();
            assert_eq!(text(b"OutputConditionIdentifier").unwrap(), id);
            let profile = oi.get::<Stream<'_>>(b"DestOutputProfile").unwrap();
            assert_eq!(profile.dict().get::<i32>(b"N"), Some(4));
            assert_eq!(profile.decoded().unwrap().as_ref(), &*cms::icc_bytes(GENERIC_CMYK).unwrap());
        });
        if password.is_none() {
            assert!(String::from_utf8_lossy(&r.bytes).contains("/Trapped/True"), "title {title:?}");
        }
        assert_eq!(
            import_with_report(&r.bytes, &ImportOptions { password: password.map(str::to_string), ..Default::default() })
                .unwrap()
                .document
                .artboards
                .len(),
            1
        );
    }
    // A condition identifier alone (a registered printing condition) names no profile; untrapped
    // output says so.
    let r = pdf(&d, json!({"output": {"outputConditionId": "CGATS TR 001"}}));
    output_intent(&r.bytes, None, |oi| assert!(oi.get::<Stream<'_>>(b"DestOutputProfile").is_none()));
    assert!(String::from_utf8_lossy(&r.bytes).contains("/Trapped/False"));
    // Nothing asked, nothing written.
    let plain = String::from_utf8_lossy(&pdf(&d, json!({})).bytes).into_owned();
    assert!(!plain.contains("/OutputIntents") && !plain.contains("/Trapped"));
}

#[test]
fn pdf_a_keeps_its_own_output_intent() {
    let d = doc(ColorMode::Rgb, &[Color::BLACK]);
    let r = pdf(&d, json!({"standard": "pdfA2b", "output": {"outputIntent": GENERIC_CMYK, "trapped": true}}));
    let text = String::from_utf8_lossy(&r.bytes);
    assert!(text.contains("GTS_PDFA1") && !text.contains("GTS_PDFX") && !text.contains("/Trapped"));
    assert!(r.setting_notes.iter().any(|w| w.contains("PDF/A")), "{:?}", r.setting_notes);
}

#[test]
fn pdf_a_tags_cmyk_colours_with_the_cmyk_profile() {
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(0.1, 0.2, 0.3, 0.4)]);
    let r = pdf(&d, json!({"standard": "pdfA2b"}));
    assert!(icc_profiles(&r.bytes).iter().any(|p| p.0 == 4));
}

/// The streams of `bytes` that hold an ICC profile (`acsp` at offset 36), decoded.
fn icc_streams(bytes: &[u8]) -> Vec<Vec<u8>> {
    let file = Pdf::new(Arc::new(bytes.to_vec())).unwrap();
    let count = crate::patch::Xref::read(bytes).unwrap().count() as i32;
    (1..count)
        .filter_map(|n| file.xref().get::<Stream<'_>>(ObjectIdentifier::new(n, 0)))
        .map(|s| s.decoded().unwrap().into_owned())
        .filter(|data| data.get(36..40) == Some(b"acsp"))
        .collect()
}

/// [`pdf`] with the version and the creation date the standard of `settings` asks for.
fn standard_pdf(d: &Document, settings: Value) -> ExportReport {
    let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
    (settings.compatibility, settings.compression.compress_text) = (settings.standard.version(), false);
    export_with_report(d, &PdfOptions { settings, created: Some(1_700_000_000), ..Default::default() }).unwrap()
}

/// The output intent's profile, decoded, of `bytes`.
fn intent_profile(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    output_intent(bytes, None, |oi| out = oi.get::<Stream<'_>>(b"DestOutputProfile").unwrap().decoded().unwrap().into_owned());
    out
}

/// CMYK colors in the profile of a CMYK output intent are DeviceCMYK, which the output intent
/// describes: no ICC-based CMYK space carries the same profile, and it is embedded once (#1954).
#[test]
fn cmyk_colors_in_the_output_intents_profile_are_device_cmyk() {
    let ink = [0.1, 0.2, 0.3, 0.4];
    let d = doc(ColorMode::Cmyk, &[Color::cmyk(ink[0], ink[1], ink[2], ink[3])]);
    let working = cms::active_settings().cmyk;
    let icc = cms::icc_bytes(&working).unwrap();
    for set in [
        json!({"standard": "pdfX4"}),
        json!({"standard": "pdfX4", "output": {"outputIntent": working}}),
        json!({"standard": "pdfX4", "output": {"profiles": "none", "outputIntent": working}}),
        json!({"standard": "pdfX3"}),
    ] {
        let r = standard_pdf(&d, set.clone());
        assert!(r.warnings.is_empty(), "{set}: {:?}", r.warnings);
        assert!(icc_streams(&r.bytes) == [icc.to_vec()], "{set}: the working CMYK profile, once");
        assert!(icc_profiles(&r.bytes).is_empty(), "{set}: no ICC-based color space");
        let c = colours(&r.bytes);
        assert!(c.len() == 1 && c[0].0 == "k" && close(&c[0].1, &ink), "{set}: DeviceCMYK, the numbers kept: {c:?}");
        assert!(intent_profile(&r.bytes) == *icc, "{set}");
    }
    // Another output intent's profile: CMYK colors keep their own, and both are embedded.
    let other = cms::icc_bytes(DEVICE_CMYK).unwrap();
    let r = standard_pdf(&d, json!({"standard": "pdfX4", "output": {"outputIntent": DEVICE_CMYK}}));
    assert_eq!(icc_streams(&r.bytes).len(), 2);
    assert!(icc_profiles(&r.bytes) == [(4, icc.to_vec())]);
    assert!(colours(&r.bytes).iter().all(|c| c.0 == "scn"), "{:?}", colours(&r.bytes));
    assert!(intent_profile(&r.bytes) == *other);
    // With `none`, every CMYK color is DeviceCMYK, in the output intent's profile.
    for standard in ["pdfX3", "pdfX4"] {
        let set = json!({"standard": standard, "output": {"profiles": "none", "outputIntent": DEVICE_CMYK}});
        let r = standard_pdf(&d, set.clone());
        assert!(icc_streams(&r.bytes) == [other.to_vec()], "{set}");
        let c = colours(&r.bytes);
        assert!(c.len() == 1 && c[0].0 == "k" && close(&c[0].1, &ink), "{set}: {c:?}");
    }
    // With `none`, colors converted to a CMYK destination of another profile keep its tag: they
    // are in the destination's profile, not the output intent's.
    let set = json!({"standard": "pdfX4", "output": {"profiles": "none", "conversion": "destination", "destination": DEVICE_CMYK, "outputIntent": working}});
    let r = standard_pdf(&d, set.clone());
    assert!(icc_profiles(&r.bytes) == [(4, other.to_vec())], "{set}");
    assert!(colours(&r.bytes).iter().all(|c| c.0 == "scn"), "{set}: {:?}", colours(&r.bytes));
    assert!(intent_profile(&r.bytes) == *icc, "{set}");
    // Without a standard, `all` tags CMYK colors, with an output intent of their profile or none.
    for set in [json!({"output": {"profiles": "all"}}), json!({"output": {"profiles": "all", "outputIntent": working}})] {
        let r = standard_pdf(&d, set.clone());
        assert!(icc_profiles(&r.bytes) == [(4, icc.to_vec())], "{set}");
        assert!(colours(&r.bytes).iter().all(|c| c.0 == "scn"), "{set}: {:?}", colours(&r.bytes));
    }
}

/// An export uses a CMYK output profile without tables for the colorimetric intents, and names it and
/// what it lacks once: where colors of the document are read in it, where they are converted to it,
/// and as the output intent. Colors of other models aren't read in the document's CMYK profile.
#[test]
fn an_export_names_a_cmyk_output_profile_without_colorimetric_tables() {
    use ColorMode::{Cmyk, Rgb};

    const PRESS: &str = "Export Test Press Without Colorimetric Tables";
    const WARNING: &str = "the CMYK profile “Export Test Press Without Colorimetric Tables” has no A2B1 or B2A1 table, which an output profile needs for the colorimetric intents";
    let icc = vectorcraft_testkit::icc::without_tables(&cms::icc_bytes(cms::FOGRA52_CMYK).unwrap(), &[b"A2B1", b"B2A1"]);
    cms::register_icc(&icc, Some(PRESS.into())).unwrap();
    let inks = Color::cmyk(0.1, 0.2, 0.3, 0.4);
    let (red, lab) = (Color::rgb(1.0, 0.0, 0.0), Color::Lab { l: 40.0, a: 20.0, b: 30.0 });
    let plain = json!({});
    let to = |destination: &str| json!({"output": {"conversion": "destination", "destination": destination}});
    let (to_press, to_rgb) = (to(PRESS), to(SRGB));
    let described = json!({"standard": "pdfX4", "output": {"outputIntent": PRESS}});
    let every = json!({"standard": "pdfX4", "output": {"conversion": "destination", "destination": PRESS, "outputIntent": PRESS}});
    for (what, mode, color, own, settings, warns) in [
        ("a CMYK document in the profile", Cmyk, inks, true, &plain, true),
        ("the same written in RGB", Cmyk, inks, true, &to_rgb, true),
        ("a CMYK document in another profile", Cmyk, inks, false, &plain, false),
        ("the destination of a CMYK document", Cmyk, inks, false, &to_press, true),
        ("the destination of an RGB document", Rgb, red, false, &to_press, true),
        ("the output intent", Cmyk, inks, false, &described, true),
        ("the document's, the destination's and the output intent's", Cmyk, inks, true, &every, true),
        ("an RGB document of RGB colors", Rgb, red, true, &plain, false),
        ("an RGB document of grays", Rgb, Color::Gray { k: 0.5 }, true, &plain, false),
        ("an RGB document of Lab colors", Rgb, lab, true, &plain, false),
        ("an RGB document of CMYK colors", Rgb, inks, true, &plain, true),
    ] {
        let mut d = doc(mode, &[color]);
        d.color_profiles.cmyk = own.then(|| PRESS.into());
        let warnings = standard_pdf(&d, settings.clone()).warnings;
        let named: Vec<&String> = warnings.iter().filter(|w| w.contains(PRESS)).collect();
        assert_eq!(named, if warns { vec![WARNING] } else { vec![] }, "{what}");
    }
    assert!(cms::unregister_icc(PRESS));
}

/// An export of an RGB document names the document's CMYK profile for the CMYK colors and images that
/// the file holds, those in opacity masks and on the hidden and non-printing layers it keeps included.
/// Art that isn't written and an image that shows through the profile it embeds don't count.
#[test]
fn an_export_of_an_rgb_document_names_its_cmyk_profile_for_the_art_in_the_file() {
    const PRESS: &str = "Export Test Press Of Art In The File";
    let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let icc = vectorcraft_testkit::icc::without_tables(&full, &[b"A2B1", b"B2A1"]);
    cms::register_icc(&icc, Some(PRESS.into())).unwrap();
    let edited = |edit: &dyn Fn(&mut Document)| {
        let mut d = doc(ColorMode::Rgb, &[Color::rgb(1.0, 0.0, 0.0)]);
        d.color_profiles.cmyk = Some(PRESS.into());
        edit(&mut d);
        d
    };
    let add = |d: &mut Document, n: Node| {
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
    };
    let square = |d: &mut Document| {
        let look = Appearance::basic(Paint::solid(Color::cmyk(0.1, 0.2, 0.3, 0.4)), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 10.0, 70.0, 30.0)), look)
    };
    let symbol = |placed: bool| {
        edited(&|d| {
            let art = Arc::new(square(d));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Chip".into(), art, dynamic: false });
            if placed {
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Chip".into(), xf: Affine::IDENTITY });
                add(d, instance);
            }
        })
    };
    let hidden_layer = edited(&|d| {
        let n = square(d);
        add(d, n);
        Arc::make_mut(&mut d.layers[0]).visible = false;
    });
    let non_printing_layer = edited(&|d| {
        let n = square(d);
        add(d, n);
        let NodeKind::Layer { printable, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("a layer") };
        *printable = false;
    });
    let hidden_object = edited(&|d| {
        let mut n = square(d);
        n.visible = false;
        add(d, n);
    });
    let path_as_guide = edited(&|d| {
        let mut n = square(d);
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("a path") };
        *guide = true;
        add(d, n);
    });
    let masked = edited(&|d| {
        let mut n = Node::clone(&d.layers[0].children().unwrap()[0]);
        n.id = d.alloc_id();
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(square(d), true)));
        add(d, n);
    });
    let image = |icc: &[u8]| {
        edited(&|d| {
            let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![0, 102, 255, 0]).unwrap();
            d.images.insert("img".into(), inks.into_cmyk_tiff(Some(icc), None).unwrap());
            let image = ImageObject {
                key: "img".into(),
                width: 1,
                height: 1,
                xf: Affine::scale(20.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
            n.extras_mut().embedded_profile = true;
            add(d, n);
        })
    };
    // A header that names a CMYK profile, without the rest of it.
    let mut broken = [0; 128];
    broken[16..20].copy_from_slice(b"CMYK");

    let plain = json!({"compatibility": "1.5"});
    let layers = json!({"compatibility": "1.5", "createLayers": true});
    let non_printing = json!({"compatibility": "1.5", "includeNonPrinting": true});
    for (what, doc, settings, warns) in [
        ("a symbol that isn't placed", &symbol(false), &plain, false),
        ("a placed symbol", &symbol(true), &plain, true),
        ("a hidden object", &hidden_object, &layers, false),
        ("a path made into a guide", &path_as_guide, &plain, false),
        ("a hidden layer of a file with layers", &hidden_layer, &layers, true),
        ("a hidden layer of a file without", &hidden_layer, &plain, false),
        ("a layer that doesn't print, of a file with layers", &non_printing_layer, &layers, true),
        ("a layer that doesn't print, which the file includes", &non_printing_layer, &non_printing, true),
        ("a layer that doesn't print, which the file leaves out", &non_printing_layer, &plain, false),
        ("an opacity mask", &masked, &plain, true),
        ("an image in its own profile", &image(&full), &plain, false),
        ("an image whose profile can't be used", &image(&broken), &plain, true),
    ] {
        let warnings = pdf(doc, settings.clone()).warnings;
        assert_eq!(warnings.iter().any(|w| w.contains(PRESS)), warns, "{what}: {warnings:?}");
    }
    assert!(cms::unregister_icc(PRESS));
}

/// Next to DeviceCMYK colors, RGB colors stay ICC-based (a CMYK output intent leaves no room for
/// DeviceRGB), and transparency groups of a CMYK document blend in DeviceCMYK.
#[test]
fn rgb_stays_tagged_and_groups_blend_in_device_cmyk_beside_device_cmyk_colors() {
    let d = doc(ColorMode::Rgb, &[Color::rgb(0.2, 0.4, 0.6), Color::cmyk(0.1, 0.2, 0.3, 0.4)]);
    for set in [json!({"standard": "pdfX4"}), json!({"standard": "pdfX4", "output": {"profiles": "none"}})] {
        let r = standard_pdf(&d, set.clone());
        let ops: Vec<String> = colours(&r.bytes).into_iter().map(|c| c.0).collect();
        assert_eq!(ops, ["scn", "k"], "{set}");
        let n: Vec<i32> = icc_profiles(&r.bytes).iter().map(|p| p.0).collect();
        assert_eq!(n, [3], "{set}: sRGB only");
    }
    let mut d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    n.opacity = 0.5;
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
    let text = String::from_utf8_lossy(&r.bytes);
    let groups: Vec<&str> = text.split("/Group<<").skip(1).map(|g| g.split(">>").next().unwrap()).collect();
    assert!(!groups.is_empty() && groups.iter().all(|g| g.contains("/CS/DeviceCMYK")), "{groups:?}");
}

/// A document of `mode` whose one object is painted with a linear gradient from `a` to `b`.
fn ramp(mode: ColorMode, a: Color, b: Color) -> Document {
    let mut d = doc(mode, &[a]);
    let id = d.layers[0].children().unwrap()[0].id;
    let g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
    d.node_mut(id).unwrap().appearance =
        vectorcraft_doc::Shared::new(Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None, 0.0));
    d
}

/// A gray is black ink beside DeviceCMYK colors: a profile would let a RIP print it in four inks
/// (#15091). Files that tag their CMYK colors, and those without a standard, keep gray as it was.
#[test]
fn grays_are_black_ink_beside_device_cmyk_colors() {
    let working = cms::active_settings().cmyk;
    let k = |v: f32| ("k".to_string(), vec![0.0, 0.0, 0.0, v]);
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let d = doc(mode, &[Color::gray(0.5), Color::gray(1.0), Color::gray(0.0)]);
        for set in [
            json!({"standard": "pdfX4"}),
            json!({"standard": "pdfX3"}),
            json!({"standard": "pdfX4", "output": {"profiles": "none", "outputIntent": DEVICE_CMYK}}),
            // Colors of another profile are converted; a gray keeps its black.
            json!({"standard": "pdfX4", "output": {"conversion": "destination", "destination": DEVICE_CMYK, "outputIntent": DEVICE_CMYK}}),
        ] {
            let r = standard_pdf(&d, set.clone());
            assert_eq!(colours(&r.bytes), [k(0.5), k(1.0), k(0.0)], "{mode:?}, {set}");
            assert!(icc_profiles(&r.bytes).is_empty(), "{mode:?}, {set}: no gray profile");
        }
        for set in [
            json!({"standard": "pdfX4", "output": {"outputIntent": DEVICE_CMYK}}),
            json!({"standard": "pdfA2b"}),
            json!({"output": {"profiles": "all", "outputIntent": working}}),
        ] {
            let r = standard_pdf(&d, set.clone());
            assert!(colours(&r.bytes).iter().all(|c| c.0 == "scn"), "{mode:?}, {set}: {:?}", colours(&r.bytes));
            assert_eq!(icc_profiles(&r.bytes).iter().map(|p| p.0).collect::<Vec<_>>(), [1], "{mode:?}, {set}");
        }
        let plain = colours(&standard_pdf(&d, json!({})).bytes);
        assert_eq!(plain, [0.5, 0.0, 1.0].map(|v| ("g".to_string(), vec![v])), "{mode:?}");
    }
}

/// The gray stops of a gradient are black ink too, among CMYK ones as well. Among RGB stops, which
/// stay RGB, they are RGB.
#[test]
fn gray_stops_are_black_ink_beside_device_cmyk_colors() {
    let x4 = json!({"standard": "pdfX4"});
    let (gray, yellow, red) = (Color::gray(0.8), Color::cmyk(0.0, 0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
    for (mode, to, end) in
        [(ColorMode::Cmyk, Color::gray(0.0), "0 0 0 0"), (ColorMode::Rgb, Color::gray(0.0), "0 0 0 0"), (ColorMode::Cmyk, yellow, "0 0 1 0")]
    {
        let r = standard_pdf(&ramp(mode, gray, to), x4.clone());
        let t = String::from_utf8_lossy(&r.bytes).into_owned();
        assert!(t.contains("/ColorSpace/DeviceCMYK") && icc_profiles(&r.bytes).is_empty(), "{mode:?} to {to:?}");
        assert!(t.contains("[0 0 0 0.8]") && t.contains(&format!("[{end}]")), "{mode:?} to {to:?}");
    }
    // The stop that stands for a midpoint between two grays is black ink too. A Perceptual or dithered
    // gradient is written as an image, here a gray one.
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut images = vec![];
        for (perceptual, dither) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut d = ramp(mode, Color::gray(1.0), Color::gray(0.0));
            let id = d.layers[0].children().unwrap()[0].id;
            {
                let n = d.node_mut(id).unwrap();
                let Paint::Gradient(g) = n.appearance.items[0].paint_mut() else { panic!("a gradient") };
                g.gradient.dither = dither;
                if perceptual {
                    g.gradient.method = GradientMethod::Perceptual;
                } else {
                    g.gradient.stops[0].midpoint = 0.25;
                }
            }
            let r = standard_pdf(&d, x4.clone());
            let t = String::from_utf8_lossy(&r.bytes).into_owned();
            if perceptual || dither {
                let image = t.split("/Subtype/Image").nth(1).unwrap().split("endobj").next().unwrap();
                assert!(image.split("stream").next().unwrap().contains("/ColorSpace/DeviceGray"), "{mode:?}, dither: {dither}");
                images.push(image.to_string());
                continue;
            }
            assert!(icc_profiles(&r.bytes).is_empty(), "{mode:?}");
            let inks: Vec<Vec<f32>> = t
                .split("/C0[")
                .skip(1)
                .flat_map(|f| [f, f.split("/C1[").nth(1).unwrap()])
                .map(|f| f.split(']').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect())
                .filter(|v: &Vec<f32>| v.len() == 4)
                .collect();
            assert!(inks.len() >= 4, "{mode:?}: a stop in between, {inks:?}");
            assert!(inks.iter().all(|v| v[..3] == [0.0; 3]), "{mode:?}: {inks:?}");
            assert!(inks.iter().any(|v| (v[3] - 0.5).abs() < 0.01), "{mode:?}: half the ink at the midpoint, {inks:?}");
        }
        assert_ne!(images[1], images[2], "{mode:?}: the dithered image has noise");
    }
    let r = standard_pdf(&ramp(ColorMode::Rgb, gray, red), x4);
    assert_eq!(icc_profiles(&r.bytes).iter().map(|p| p.0).collect::<Vec<_>>(), [3], "an RGB shading");
}

#[test]
fn a_dithered_gray_contour_stays_gray_with_a_cmyk_destination() {
    dithered_gray_image_in_cmyk_output(ColorMode::Cmyk, GradientKind::Contour);
}

#[test]
fn a_dithered_gray_ramp_in_an_rgb_document_stays_gray_with_a_cmyk_destination() {
    dithered_gray_image_in_cmyk_output(ColorMode::Rgb, GradientKind::Linear);
}

fn dithered_gray_image_in_cmyk_output(mode: ColorMode, kind: GradientKind) {
    let mut d = ramp(mode, Color::gray(0.9), Color::gray(0.25));
    d.color_profiles.cmyk = Some(cms::FOGRA52_CMYK.into());
    let id = d.layers[0].children().unwrap()[0].id;
    let Paint::Gradient(g) = d.node_mut(id).unwrap().appearance.items[0].paint_mut() else { panic!("a gradient") };
    (g.gradient.kind, g.gradient.dither) = (kind, true);
    let r = standard_pdf(&d, json!({"output": {"conversion": "destination", "destination": cms::FOGRA51_CMYK}}));
    let t = String::from_utf8_lossy(&r.bytes);
    let mut images = t.split("/Subtype/Image").skip(1).peekable();
    assert!(images.peek().is_some(), "{t}");
    assert!(images.all(|i| i.split("stream").next().unwrap().contains("/ColorSpace/DeviceGray")), "{t}");
}

/// A gray image without a profile is DeviceGray beside DeviceCMYK colors, which prints with black
/// alone. One that carries a gray profile keeps it, and files that tag CMYK colors tag both.
#[test]
fn gray_images_are_device_gray_beside_device_cmyk_colors() {
    // As a version 2 profile, which PDF/X-4 files can embed.
    let mut gamma = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
    (gamma[8], gamma[9]) = (2, 0);
    let img = image::GrayImage::from_pixel(4, 4, image::Luma([90]));
    let mut own = vec![];
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut own);
    image::ImageEncoder::set_icc_profile(&mut encoder, gamma.clone()).unwrap();
    encoder.encode_image(&img).unwrap();
    let mut plain = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut plain), image::ImageFormat::Jpeg).unwrap();
    let jpeg = |bytes: Vec<u8>| {
        let mut d = image_doc(vec![]);
        d.color_mode = ColorMode::Cmyk;
        d.images.insert("img".into(), ImageBlob::new("image/jpeg", bytes));
        d
    };
    let space = |r: &ExportReport| {
        let t = String::from_utf8_lossy(&r.bytes).into_owned();
        let image = t.split("/Subtype/Image").nth(1).unwrap().split("stream").next().unwrap();
        image.split("/ColorSpace").nth(1).unwrap()[..11].to_string()
    };
    // Noise doesn't compress: the image's dictionary starts with a long length.
    let noise = image::GrayImage::from_fn(200, 200, |x, y| image::Luma([(x * 7919 + y * 104_729 + x * y * 31) as u8]));
    let mut large = vec![];
    noise.write_to(&mut std::io::Cursor::new(&mut large), image::ImageFormat::Png).unwrap();
    for standard in ["pdfX3", "pdfX4"] {
        let set = json!({"standard": standard});
        for d in [image_doc(grey_png(90)), image_doc(large.clone()), jpeg(plain.clone())] {
            assert_eq!(space(&standard_pdf(&d, set.clone())), "/DeviceGray", "{standard}");
        }
    }
    let r = standard_pdf(&jpeg(own), json!({"standard": "pdfX4"}));
    assert_ne!(space(&r), "/DeviceGray");
    assert!(icc_profiles(&r.bytes).contains(&(1, gamma)), "its own profile");
    let r = standard_pdf(&jpeg(plain), json!({"standard": "pdfX4", "output": {"outputIntent": DEVICE_CMYK}}));
    assert_ne!(space(&r), "/DeviceGray", "tagged as CMYK colors are");
}

/// A gray in an opacity mask masks by its brightness, which its ink would change.
#[test]
fn grays_in_an_opacity_mask_stay_gray_in_pdf_x() {
    let mut d = doc(ColorMode::Cmyk, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
    let id = d.layers[0].children().unwrap()[0].id;
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
        Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0),
    );
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
    let t = String::from_utf8_lossy(&r.bytes).into_owned();
    assert!(!t.contains("0 0 0 0.5 k"), "no ink in the mask");
    assert_eq!(icc_profiles(&r.bytes).iter().filter(|p| p.0 == 1).count(), 1, "the mask's gray");
    // So does a gray image in the mask.
    let image = image_doc(grey_png(90));
    let art = Node::clone(&image.layers[0].children().unwrap()[0]);
    d.images = image.images.clone();
    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
    let t = String::from_utf8_lossy(&r.bytes).into_owned();
    let spaces = |t: &str| -> Vec<bool> {
        t.split("/Subtype/Image").skip(1).map(|i| i.split("stream").next().unwrap().contains("/ColorSpace/DeviceGray")).collect()
    };
    assert_eq!(spaces(&t), [false], "{t}");
    // An image that the page draws too is DeviceGray there alone.
    let n = Node::clone(&image.layers[0].children().unwrap()[0]);
    let l = d.layers[0].id;
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut d = d.clone();
        d.color_mode = mode;
        d.insert(Some(l), 1, Node { id: vectorcraft_doc::NodeId(900), ..n.clone() }).unwrap();
        let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
        let mut spaces = spaces(&String::from_utf8_lossy(&r.bytes));
        spaces.sort_unstable();
        assert_eq!(spaces, [false, true], "{mode:?}: the mask's image and the page's");
        import(&r.bytes).unwrap();
    }
    // So is one in a group that the page and the mask share: a see-through image, and an image that is
    // its own mask.
    for (opacity, own) in [(0.5, false), (1.0, true), (0.5, true)] {
        let mut d = image.clone();
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().opacity = opacity;
        let art = Node::clone(&d.layers[0].children().unwrap()[0]);
        let target = if own { id } else { vectorcraft_doc::NodeId(901) };
        if !own {
            let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            d.insert(Some(d.layers[0].id), 1, Node::path(target, shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), red)).unwrap();
        }
        d.node_mut(target).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
        let t = String::from_utf8_lossy(&r.bytes).into_owned();
        // Whether each image that `drawn` names is DeviceGray.
        let found = |drawn: &std::collections::HashSet<u32>| -> Vec<bool> {
            let bodies = drawn.iter().map(|n| t.split(&format!("\n{n} 0 obj")).nth(1).unwrap().split("endobj").next().unwrap());
            bodies.flat_map(&spaces).collect()
        };
        let (inside, elsewhere) = crate::export::mask_art(&r.bytes);
        assert_eq!((found(&elsewhere), found(&inside)), (vec![true], vec![false]), "opacity {opacity}, own mask {own}: {t}");
        import(&r.bytes).unwrap();
    }
}

/// Only gray sources are DeviceGray beside DeviceCMYK colors. Pixels with equal red, green and blue from RGB
/// colors stay RGB, as a solid RGB black does: in the image of a gradient, and in an image that is resampled.
#[test]
fn neutral_rgb_images_stay_rgb_beside_device_cmyk_colors() {
    // Whether all the images are DeviceGray. A soft mask, which is an image too, always is.
    let all_gray = |r: &ExportReport| {
        let t = String::from_utf8_lossy(&r.bytes).into_owned();
        assert!(t.contains("/Subtype/Image"));
        t.split("/Subtype/Image").skip(1).all(|i| i.split("stream").next().unwrap().contains("/ColorSpace/DeviceGray"))
    };
    let grays = [Color::gray(1.0), Color::gray(0.0)];
    let rgb = [Color::BLACK, Color::WHITE];
    for (kind, perceptual) in [(GradientKind::Contour, false), (GradientKind::Linear, true), (GradientKind::Freeform, false)] {
        for (stops, gray, dither) in [(grays, true, false), (grays, true, true), (rgb, false, false), (rgb, false, true)] {
            let mut d = ramp(ColorMode::Rgb, stops[0], stops[1]);
            let id = d.layers[0].children().unwrap()[0].id;
            {
                let n = d.node_mut(id).unwrap();
                let Paint::Gradient(g) = n.appearance.items[0].paint_mut() else { panic!("a gradient") };
                (g.gradient.kind, g.gradient.dither) = (kind, dither);
                if perceptual {
                    g.gradient.method = GradientMethod::Perceptual;
                }
            }
            let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
            assert_eq!(all_gray(&r), gray, "{kind:?}, {stops:?}, dither: {dither}");
        }
    }
    // 200 x 200 pixels at 10 points a side are over the resolution the images are resampled from.
    let gray = image::GrayImage::from_fn(200, 200, |x, y| image::Luma([((x + y) / 2) as u8]));
    let color = image::RgbImage::from_fn(200, 200, |x, y| image::Rgb([((x + y) / 2) as u8; 3]));
    for codec in ["zip", "jpeg"] {
        for (img, is_gray) in [(image::DynamicImage::from(gray.clone()), true), (image::DynamicImage::from(color.clone()), false)] {
            let mut png = vec![];
            img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            let mut d = image_doc(png);
            let id = d.layers[0].children().unwrap()[0].id;
            if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
                (im.width, im.height, im.xf) = (200, 200, Affine::scale(0.05));
            }
            let rule = json!({"downsample": "bicubic", "ppi": 72.0, "abovePpi": 100.0, "compression": codec});
            let r = standard_pdf(&d, json!({"standard": "pdfX4", "compression": {"color": rule, "gray": rule}}));
            let t = String::from_utf8_lossy(&r.bytes).into_owned();
            assert!(!t.contains("/Width 200"), "{codec}: resampled");
            assert_eq!(all_gray(&r), is_gray, "{codec}, gray: {is_gray}");
        }
    }
}

/// In an opacity mask, pixels with equal red, green and blue stay gray samples where colors are converted to a
/// CMYK destination: in four inks, black in the mask would show a little of what it hides. On the page the same
/// image is converted, also when the mask draws it too.
#[test]
fn neutral_rgb_images_in_an_opacity_mask_stay_gray_with_a_cmyk_destination() {
    let set = json!({"standard": "pdfX4", "output": {"conversion": "destination", "destination": DEVICE_CMYK, "outputIntent": DEVICE_CMYK}});
    // Whether each image is in CMYK inks, those of the page and those of the mask, in a file that has a mask.
    let in_inks = |d: &Document| -> [Vec<bool>; 2] {
        let r = standard_pdf(d, set.clone());
        let t = String::from_utf8_lossy(&r.bytes).into_owned();
        let (inside, elsewhere) = crate::export::mask_art(&r.bytes);
        import(&r.bytes).unwrap();
        [elsewhere, inside].map(|drawn| {
            let bodies = drawn.iter().map(|n| t.split(&format!("\n{n} 0 obj")).nth(1).unwrap().split("endobj").next().unwrap());
            let heads = bodies.filter(|b| b.contains("/Subtype/Image")).map(|b| b.split("stream").next().unwrap());
            heads.map(|head| head.contains("/ColorSpace/DeviceCMYK")).collect()
        })
    };
    let masked = |mode, art: Node| {
        let mut d = doc(mode, &[Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        d
    };
    let first = |d: &Document| Node::clone(&d.layers[0].children().unwrap()[0]);
    let mut png = vec![];
    let neutral = image::RgbImage::from_fn(8, 8, |x, y| image::Rgb([((x + y) * 16) as u8; 3]));
    neutral.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let image = image_doc(png);
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut d = masked(mode, first(&image));
        d.images = image.images.clone();
        assert_eq!(in_inks(&d), [vec![], vec![false]], "{mode:?}: an image");
        let l = d.layers[0].id;
        d.insert(Some(l), 1, Node { id: vectorcraft_doc::NodeId(900), ..first(&image) }).unwrap();
        assert_eq!(in_inks(&d), [vec![true], vec![false]], "{mode:?}: the image on the page too");
        for (kind, method) in [(GradientKind::Contour, GradientMethod::Classic), (GradientKind::Linear, GradientMethod::Perceptual)] {
            let mut art = first(&ramp(mode, Color::BLACK, Color::WHITE));
            let Paint::Gradient(g) = art.appearance.items[0].paint_mut() else { panic!("a gradient") };
            (g.gradient.kind, g.gradient.method) = (kind, method);
            let [page, mask] = in_inks(&masked(mode, art.clone()));
            assert!(page.is_empty() && !mask.is_empty() && !mask.contains(&true), "{mode:?}, {kind:?}: {page:?}, {mask:?}");
            let mut d = masked(mode, art.clone());
            let l = d.layers[0].id;
            d.insert(Some(l), 1, Node { id: vectorcraft_doc::NodeId(900), ..art }).unwrap();
            let [page, mask] = in_inks(&d);
            assert!(page.contains(&true) && !mask.is_empty() && !mask.contains(&true), "{mode:?}, {kind:?}, on the page too: {page:?}, {mask:?}");
        }
    }
}

/// Text that looks like an opacity mask in the comment of a JPEG image is no mask: the image's data stays as
/// it is, and the image gets no copy.
#[test]
fn a_comment_of_a_gray_jpeg_that_looks_like_a_mask_stays_as_it_is() {
    let mut plain = vec![];
    image::GrayImage::from_pixel(4, 4, image::Luma([90])).write_to(&mut std::io::Cursor::new(&mut plain), image::ImageFormat::Jpeg).unwrap();
    // The file of the image with `comment` in it, right after the marker that starts it.
    let file = |comment: &str| {
        let mut jpeg = plain[..2].to_vec();
        jpeg.extend([0xff, 0xfe]);
        jpeg.extend(u16::try_from(comment.len() + 2).unwrap().to_be_bytes());
        jpeg.extend(comment.as_bytes());
        jpeg.extend(&plain[2..]);
        let mut d = image_doc(vec![]);
        d.images.insert("img".into(), ImageBlob::new("image/jpeg", jpeg.clone()));
        (standard_pdf(&d, json!({"standard": "pdfX4"})).bytes, jpeg)
    };
    let (bytes, _) = file("no mask");
    let t = String::from_utf8_lossy(&bytes).into_owned();
    let number: u32 = t.split("/Subtype/Image").next().unwrap().rsplit(" 0 obj").nth(1).unwrap().rsplit('\n').next().unwrap().parse().unwrap();
    let (bytes, jpeg) = file(&format!("<</Type/Mask/S/Luminosity/G {number} 0 R>>"));
    assert!(bytes.windows(jpeg.len()).any(|w| w == jpeg), "the image's data");
    let t = String::from_utf8_lossy(&bytes).into_owned();
    assert_eq!((t.matches("/Subtype/Image").count(), t.matches("/ColorSpace/DeviceGray").count()), (1, 1), "{t}");
    assert!(crate::export::luminosity_mask_groups(&bytes).is_empty());
    // Nor is such text in a string, next to a mask.
    let xref = crate::patch::Xref::read(&bytes).unwrap();
    let mut patch = crate::patch::Patch::new(&xref);
    patch.add_object(b"<</A(<</Type/Mask/S/Luminosity/G 1 0 R>>)/B<</Type/Mask/S/Luminosity/G 2 0 R>>>>".to_vec());
    let bytes = patch.apply(&bytes, &xref).unwrap();
    assert_eq!(crate::export::luminosity_mask_groups(&bytes).into_iter().map(|(_, n)| n).collect::<Vec<_>>(), [2]);
}

/// The profiles assigned to a document (Edit › Assign Profile) are its colour spaces whatever the
/// working spaces of the session that exports it: a document opened again in a new session,
/// which starts with the default working spaces, keeps its profiles. Its CMYK profile is the PDF/X
/// output intent, whose DeviceCMYK colors are in it, and its RGB colours separate through it.
#[test]
fn colours_are_in_the_profiles_assigned_to_the_document() {
    let working = cms::active_settings().cmyk;
    assert_ne!(working, DEVICE_CMYK, "the document is assigned another profile than the working one");
    let intent = cms::active_settings().intent;
    let grey = Color::rgb(0.5, 0.5, 0.5);
    let mut d = doc(ColorMode::Cmyk, &[Color::cmyk(0.1, 0.2, 0.3, 0.4), grey]);
    d.color_profiles.cmyk = Some(DEVICE_CMYK.into());
    let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
    assert!(!r.warnings.iter().any(|w| w.contains("profile")), "{:?}", r.warnings);
    let own = cms::icc_bytes(DEVICE_CMYK).unwrap();
    assert!(icc_streams(&r.bytes) == [own.to_vec()], "the document's CMYK profile, not the working one");
    output_intent(&r.bytes, None, |oi| assert_eq!(oi.get::<Stream<'_>>(b"DestOutputProfile").unwrap().decoded().unwrap().as_ref(), &*own));
    let c = colours(&r.bytes);
    assert!(c[0].0 == "k" && close(&c[0].1, &[0.1, 0.2, 0.3, 0.4]), "CMYK keeps its numbers: {c:?}");
    let separated = to_cmyk(DEVICE_CMYK).to_cmyk(&grey, intent);
    assert!(!close(&separated, &cms::active().to_cmyk(&grey, intent)), "the two profiles separate grey differently");
    assert!(c[1].0 == "k" && close(&c[1].1, &separated), "RGB separated through the document's profile: {c:?} vs {separated:?}");
    // A profile that isn't available leaves the working space, with a warning.
    d.color_profiles.cmyk = Some("No Such Press".into());
    let r = standard_pdf(&d, json!({"standard": "pdfX4"}));
    assert!(r.warnings.iter().any(|w| w.contains("No Such Press")), "{:?}", r.warnings);
    assert!(icc_streams(&r.bytes) == [cms::icc_bytes(&working).unwrap().to_vec()]);
}

/// A 4 × 4 greyscale PNG of one level.
/// The stops of the first gradient fill of the PDF, read with sRGB as the working space.
fn gradient_stops(bytes: &[u8]) -> Vec<[f32; 3]> {
    let mut stops = vec![];
    import(bytes).unwrap().walk(|n| {
        if let (true, Some(Paint::Gradient(g))) = (stops.is_empty(), n.appearance.fill().map(|f| &f.paint)) {
            stops = g.gradient.stops.iter().map(|s| s.color.to_rgb()).collect();
        }
    });
    stops
}

/// A gray stop among RGB ones is written in the RGB space assigned to the document, exported and
/// printed, while another RGB space is the working one.
#[test]
fn mixed_gradient_stops_are_in_the_rgb_profile_assigned_to_the_document() {
    let (rose, gray) = (Color::rgb(0.5, 0.3, 0.4), Color::gray(0.4));
    let mut d = doc(ColorMode::Rgb, &[rose]);
    d.color_profiles.rgb = Some(SRGB.into());
    let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, rose), GradientStop::new(1.0, gray)]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance =
        vectorcraft_doc::Shared::new(Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.0));
    let want = [rose.to_rgb(), gray.to_rgb()];
    let wide = Arc::new(Cms::new(&ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() }).unwrap());
    let (exported, printed) =
        cms::with_active(wide, || (export(&d, &PdfOptions::default()).unwrap(), print(&d, &PrintOptions::default()).unwrap().bytes));
    for (how, bytes) in [("exported", exported), ("printed", printed)] {
        let stops = gradient_stops(&bytes);
        assert_eq!(stops.len(), 2, "{how}");
        for (got, want) in stops.iter().flatten().zip(want.iter().flatten()) {
            assert!((got - want).abs() < 1.0 / 255.0, "{how}: {stops:?}, not {want}");
        }
    }
}

fn grey_png(level: u8) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![level; 16])
        .unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// The CMYK document warning says what happens to its RGB images (#1242): with No conversion
/// they are written in RGB, and it names the settings that write them in CMYK; with a CMYK
/// destination they are converted. Grey images stay grey either way and aren't counted.
#[test]
fn the_cmyk_document_warning_says_whether_rgb_images_are_converted() {
    let warning = |d: &Document, settings: Value| {
        let r = pdf(d, settings);
        let w: Vec<_> = r.warnings.iter().filter(|w| w.contains("this CMYK document")).cloned().collect();
        assert!(w.len() <= 1, "{w:?}");
        w.into_iter().next()
    };
    let mut d = image_doc(png([200, 30, 30]));
    d.color_mode = ColorMode::Cmyk;

    // No conversion: the image is written in RGB, and the warning doesn't say otherwise.
    let kept = warning(&d, json!({})).unwrap();
    assert!(kept.contains("1 RGB image") && kept.contains("written in RGB"), "{kept}");
    assert!(!kept.contains("converted to CMYK"), "{kept}");
    assert!(kept.contains("Convert to destination") && kept.contains("PDF/X-1a"), "{kept}");

    // A CMYK destination converts it.
    for settings in
        [json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}}), json!({"standard": "pdfX1a", "compatibility": "1.3"})]
    {
        let converted = warning(&d, settings.clone()).unwrap();
        assert!(converted.contains("1 RGB image") && converted.contains("converted to CMYK"), "{settings}: {converted}");
        assert!(!converted.contains("written in RGB"), "{settings}: {converted}");
    }

    // A grey image is not an RGB image: nothing to warn about.
    let mut grey = image_doc(grey_png(90));
    grey.color_mode = ColorMode::Cmyk;
    for settings in [json!({}), json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}})] {
        assert_eq!(warning(&grey, settings.clone()), None, "{settings}");
    }

    // RGB colours keep their wording beside images kept in RGB.
    let mut both = image_doc(png([200, 30, 30]));
    both.color_mode = ColorMode::Cmyk;
    let l = both.layers[0].id;
    let n = Node::path(
        both.alloc_id(),
        shapes::rectangle(Rect::new(50.0, 50.0, 70.0, 70.0)),
        Appearance::basic(Paint::solid(Color::Rgb { r: 0.1, g: 0.1, b: 0.1 }), Paint::None, 0.0),
    );
    both.insert(Some(l), 1, n).unwrap();
    let w = warning(&both, json!({})).unwrap();
    assert!(w.contains("1 RGB colour") && w.contains("converted to CMYK") && w.contains("rich blacks"), "{w}");
    assert!(w.contains("1 RGB image") && w.contains("written in RGB"), "{w}");
}

/// The CMYK document warning counts an RGB image by what is written: an image left out of the
/// file is not counted, and one whose pixels can't be read for the conversion, and that is written
/// as it is, is counted as written in RGB even with a CMYK destination.
#[test]
fn the_cmyk_document_warning_counts_only_rgb_images_that_are_written() {
    let warning = |d: &Document, settings: Value| {
        let r = pdf(d, settings);
        let w: Vec<_> = r.warnings.iter().filter(|w| w.contains("this CMYK document")).cloned().collect();
        assert!(w.len() <= 1, "{w:?}");
        (w.into_iter().next(), String::from_utf8_lossy(&r.bytes).into_owned())
    };
    let to_cmyk = json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}});
    let jpeg_doc = |bytes: Vec<u8>| {
        let mut d = image_doc(vec![]);
        d.images.insert("img".into(), ImageBlob::new("image/jpeg", bytes));
        d.color_mode = ColorMode::Cmyk;
        d
    };
    let mut jpeg = vec![];
    let img = image::RgbImage::from_fn(4, 4, |x, y| image::Rgb([200, 30 * x as u8, 40 * y as u8]));
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
    // The start and length of the first segment with marker `m`.
    let segment = |b: &[u8], m: u8| {
        let p = b.windows(2).position(|w| w == [0xFF, m])?;
        Some((p, 2 + usize::from(u16::from_be_bytes([*b.get(p + 2)?, *b.get(p + 3)?]))))
    };

    // Images that can't be read are left out, with or without a conversion: nothing to count.
    // One whose bytes are no image at all, and a color JPEG cut off before its scan.
    let mut unread = image_doc(vec![1, 2, 3]);
    unread.color_mode = ColorMode::Cmyk;
    let (sos, _) = segment(&jpeg, 0xDA).unwrap();
    let cut = jpeg_doc([&jpeg[..sos], &[0xFF, 0xD9]].concat());
    for (d, settings) in [(&unread, json!({})), (&unread, to_cmyk.clone()), (&cut, json!({})), (&cut, to_cmyk.clone())] {
        let (w, text) = warning(d, settings.clone());
        assert!(!text.contains("/Subtype/Image"), "{settings}: an image was written");
        assert_eq!(w, None, "{settings}");
    }

    // A color JPEG without its Huffman tables: its pixels can't be decoded for the conversion,
    // so its JPEG data is written as it is, in RGB.
    let mut untabled = jpeg.clone();
    while let Some((p, len)) = segment(&untabled, 0xC4) {
        untabled.drain(p..p + len);
    }
    let (w, text) = warning(&jpeg_doc(untabled), to_cmyk);
    assert!(
        text.contains("/Subtype/Image") && text.contains("/DCTDecode") && !text.contains("/ColorSpace/DeviceCMYK"),
        "the JPEG was not written as it is"
    );
    let w = w.unwrap();
    assert!(w.contains("1 RGB image") && w.contains("written in RGB"), "{w}");
    assert!(!w.contains("converted to CMYK"), "{w}");
}

/// Reusing an RGB mask as artwork still reports what happens to the visible image.
#[test]
fn the_cmyk_document_warning_counts_artwork_reusing_an_rgb_mask() {
    let mut d = image_doc(png([200, 30, 30]));
    d.color_mode = ColorMode::Cmyk;
    let l = d.layers[0].id;
    let mut ids = vec![];
    d.visit_images(|n, _| ids.push(n.id));
    let mask = d.node(ids[0]).unwrap().clone();
    d.remove(ids[0]).unwrap();
    let mut art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
    );
    art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask.clone(), true)));
    d.insert(Some(l), 0, art).unwrap();
    for settings in [json!({}), json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}})] {
        assert!(!pdf(&d, settings).warnings.iter().any(|w| w.contains("RGB image")));
    }
    d.insert(Some(l), 1, mask).unwrap();
    for (settings, expected) in
        [(json!({}), "written in RGB"), (json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}}), "converted to CMYK")]
    {
        let result = pdf(&d, settings);
        assert!(result.warnings.iter().any(|w| w.contains("1 RGB image") && w.contains(expected)), "{:?}", result.warnings);
    }
}

/// A CMYK document's RGB image and RGB fill converted to a CMYK destination follow the Profile
/// Inclusion Policy: the destination profile tags both with `destination` and `all`, and neither
/// with `none`, `taggedSource` (the document has no assigned profile) or the default.
#[test]
fn a_cmyk_destination_tags_converted_images_and_colors_as_profiles_says() {
    let mut d = image_doc(png([200, 30, 30]));
    d.color_mode = ColorMode::Cmyk;
    let l = d.layers[0].id;
    let n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(50.0, 50.0, 70.0, 70.0)),
        Appearance::basic(Paint::solid(Color::Rgb { r: 0.1, g: 0.5, b: 0.1 }), Paint::None, 0.0),
    );
    d.insert(Some(l), 1, n).unwrap();
    let destination = cms::icc_bytes(DEVICE_CMYK).unwrap().to_vec();
    for (profiles, tagged) in [("none", false), ("destination", true), ("all", true), ("taggedSource", false), ("default", false)] {
        let r = pdf(&d, json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK, "profiles": profiles}}));
        let text = String::from_utf8_lossy(&r.bytes).into_owned();
        let image = text.split("/Subtype/Image").nth(1).unwrap();
        let space = image.split("/ColorSpace").nth(1).unwrap();
        let fills: Vec<String> = colours(&r.bytes).into_iter().map(|c| c.0).collect();
        if tagged {
            assert_eq!(icc_profiles(&r.bytes), [(4, destination.clone())], "{profiles}");
            assert!(!space.starts_with("/DeviceCMYK"), "{profiles}: the image is tagged");
            assert_eq!(fills, ["scn"], "{profiles}");
        } else {
            assert!(icc_profiles(&r.bytes).is_empty(), "{profiles}");
            assert!(space.starts_with("/DeviceCMYK"), "{profiles}: {space:.40}");
            assert_eq!(fills, ["k"], "{profiles}");
        }
        assert!(!r.warnings.iter().any(|w| w.contains("written in RGB")), "{profiles}: {:?}", r.warnings);
    }
}

/// Only a DeviceCMYK color or a spot ink leaves the inks below an overprinting solid paint. The export
/// warns once about paints in other colors.
#[test]
fn overprinting_colors_that_are_no_ink_values_knock_out_with_a_warning() {
    use crate::export::{PDFA_KNOCKS_OUT, SOLIDS_KNOCK_OUT};
    let (cyan, red, gray) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(1.0, 0.0, 0.0), Color::gray(0.5));
    let written = |mode: ColorMode, paint: Paint, overprint: bool, set: Value| {
        let mut d = Document::new(200.0, 100.0);
        d.color_mode = mode;
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(red), global: true, spot: true });
        let l = d.layers[0].id;
        for x in [10.0, 50.0] {
            let look = Appearance::basic(paint.clone(), Paint::None, 0.0);
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), look);
            n.appearance.fill_mut().unwrap().overprint = overprint;
            d.insert(Some(l), 0, n).unwrap();
        }
        let r = standard_pdf(&d, set);
        [SOLIDS_KNOCK_OUT, PDFA_KNOCKS_OUT].map(|warning| r.warnings.iter().filter(|w| *w == warning).count())
    };
    let (rgb, cmyk) = (ColorMode::Rgb, ColorMode::Cmyk);
    let ink = Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 };
    let (plain, tagged) = (json!({}), json!({"output": {"profiles": "all"}}));
    for (case, mode, paint, overprint, set, warnings) in [
        ("RGB in an RGB document", rgb, Paint::solid(red), true, plain.clone(), [1, 0]),
        ("RGB that knocks out", rgb, Paint::solid(red), false, plain.clone(), [0, 0]),
        ("a gray in an RGB document", rgb, Paint::solid(gray), true, plain.clone(), [1, 0]),
        ("CMYK in an RGB document", rgb, Paint::solid(cyan), true, plain.clone(), [0, 0]),
        ("a spot ink in an RGB document", rgb, ink, true, plain.clone(), [0, 0]),
        ("RGB separated in a CMYK document", cmyk, Paint::solid(red), true, plain.clone(), [0, 0]),
        ("a gray in a CMYK document", cmyk, Paint::solid(gray), true, plain, [0, 0]),
        ("CMYK with a profile", cmyk, Paint::solid(cyan), true, tagged.clone(), [1, 0]),
        ("all four inks with a profile", cmyk, Paint::solid(Color::cmyk(0.5, 0.5, 0.5, 0.5)), true, tagged, [0, 0]),
        ("RGB in PDF/A", rgb, Paint::solid(red), true, json!({"standard": "pdfA2b"}), [0, 1]),
    ] {
        assert_eq!(written(mode, paint, overprint, set), warnings, "{case}");
    }
}

/// Overprinting paint at 0%, its own or that of its object, shows nothing, so the export does not warn that
/// it knocks out.
#[test]
fn clear_overprinting_paint_gives_no_warning() {
    use crate::export::{PDFA_KNOCKS_OUT, SOLIDS_KNOCK_OUT};
    let written = |paint_opacity: f32, object_opacity: f32, set: Value| {
        let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut d = Document::new(200.0, 100.0);
        d.color_mode = ColorMode::Rgb;
        let mut look = Appearance::basic(red(), red(), 4.0);
        let fill = look.fill_mut().unwrap();
        (fill.overprint, fill.opacity) = (true, paint_opacity);
        let stroke = look.stroke_mut().unwrap();
        (stroke.overprint, stroke.opacity) = (true, paint_opacity);
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look);
        n.opacity = object_opacity;
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let r = standard_pdf(&d, set);
        [SOLIDS_KNOCK_OUT, PDFA_KNOCKS_OUT].map(|warning| r.warnings.iter().filter(|w| *w == warning).count())
    };
    for (paint, object, plain, pdfa) in [(1.0, 1.0, [1, 0], [0, 1]), (0.0, 1.0, [0, 0], [0, 0]), (1.0, 0.0, [0, 0], [0, 0])] {
        let case = format!("paint at {paint}, object at {object}");
        assert_eq!(written(paint, object, json!({})), plain, "{case}");
        assert_eq!(written(paint, object, json!({"standard": "pdfA2b"})), pdfa, "{case}, PDF/A");
    }
}

/// An overprinting solid gray is written as black ink in a CMYK file: a DeviceGray one would knock out
/// the other inks below it, as only DeviceCMYK colors overprint with `/OPM 1` (#15139).
#[test]
fn overprinting_grays_are_black_ink_in_cmyk_files() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let gray = || Paint::solid(Color::gray(0.5));
    let art = |mode: ColorMode, overprint: bool| {
        let mut d = Document::new(200.0, 100.0);
        d.color_mode = mode;
        let mut look = Appearance::basic(gray(), gray(), 4.0);
        look.fill_mut().unwrap().overprint = overprint;
        look.stroke_mut().unwrap().overprint = overprint;
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look);
        let style = CharStyle { size: 20.0, fill: gray(), overprint_fill: overprint, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point((60.0, 40.0).into(), "A", style))));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, square).unwrap();
        d.insert(Some(l), 1, text).unwrap();
        d
    };
    // How many fills and strokes the file paints in black ink, and how many in DeviceGray.
    let painted = |d: &Document, set: Value| {
        let r = standard_pdf(d, set);
        let t = String::from_utf8_lossy(&r.bytes).split_whitespace().collect::<Vec<_>>().join(" ");
        [["0 0 0 0.5 k", "0 0 0 0.5 K"], ["0.5 g", "0.5 G"]].map(|ops| ops.map(|op| t.matches(&format!("{op} ")).count()))
    };
    let (ink, device_gray) = ([[2, 1], [0, 0]], [[0, 0], [2, 1]]);
    assert_eq!(painted(&art(ColorMode::Cmyk, true), json!({"standard": "pdfX4"})), ink, "beside DeviceCMYK colors");
    for set in [json!({}), json!({"standard": "pdfX1a"})] {
        assert_eq!(painted(&art(ColorMode::Cmyk, true), set.clone()), ink, "{set}");
        assert_eq!(painted(&art(ColorMode::Cmyk, false), set.clone()), device_gray, "{set}: without overprint");
    }
    assert_eq!(painted(&art(ColorMode::Rgb, true), json!({})), device_gray, "an RGB file");
    let to_cmyk = json!({"output": {"conversion": "destination", "destination": DEVICE_CMYK}});
    assert_eq!(painted(&art(ColorMode::Rgb, true), to_cmyk), ink, "an RGB document converted to CMYK");
    let tagged = json!({"output": {"profiles": "all"}});
    assert_eq!(painted(&art(ColorMode::Cmyk, true), tagged.clone()), [[0, 0]; 2], "tagged colors");
    // The gray keeps a gray profile there: in CMYK its fills would be `0 0 0 0.5 scn`.
    let r = standard_pdf(&art(ColorMode::Cmyk, true), tagged);
    let t = String::from_utf8_lossy(&r.bytes).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(t.contains(" 0.5 scn ") && !t.contains("0 0 0 0.5 scn"), "{t}");
    assert_eq!(icc_profiles(&r.bytes).iter().map(|p| p.0).collect::<Vec<_>>(), [1], "one gray profile");
}
