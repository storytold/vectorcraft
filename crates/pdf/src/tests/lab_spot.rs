//! Spot inks defined in Lab keep their color in gradients and images: a DeviceN space of such inks
//! alone has a Lab alternate, as their Separation spaces do.

use std::sync::Arc;

use craft::pdf::interpret::Function;
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::Object;
use serde_json::json;
use vectorcraft_color::cms::Lab;
use vectorcraft_color::cms::lab::{lab_to_xyz, xyz_to_lab};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{ColorMode, Document};

use super::rgb_spot::{PURPLE, gradient, image, pdf, rect, reopened, spot, text};

const CORAL: Color = Color::Lab { l: 55.0, a: 60.0, b: 40.0 };
const SAGE: Color = Color::Lab { l: 70.0, a: -30.0, b: 25.0 };

/// A document of `mode` with the spot swatches "Lab Coral" and "Lab Sage", both defined in Lab.
fn doc(mode: ColorMode) -> Document {
    let mut d = super::rgb_spot::doc(mode);
    add_spot(&mut d, "Lab Coral", CORAL);
    add_spot(&mut d, "Lab Sage", SAGE);
    d
}

fn add_spot(d: &mut Document, name: &str, color: Color) {
    d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
}

fn coral() -> Paint {
    spot("Lab Coral", CORAL)
}

fn sage() -> Paint {
    spot("Lab Sage", SAGE)
}

/// Are `a` and `b` one Lab color, to a hundredth?
fn near(a: Color, b: Color) -> bool {
    let (Color::Lab { l, a, b }, Color::Lab { l: l2, a: a2, b: b2 }) = (a, b) else { return false };
    [l - l2, a - a2, b - b2].iter().all(|v| v.abs() <= 0.01)
}

#[test]
fn gradients_and_images_in_lab_spot_inks_have_a_lab_alternate() {
    let tagged = json!({"output": {"profiles": "all"}});
    for (mode, settings) in [(ColorMode::Rgb, json!({})), (ColorMode::Rgb, tagged.clone()), (ColorMode::Cmyk, json!({})), (ColorMode::Cmyk, tagged)] {
        let what = format!("{mode:?}, {settings}");
        let mut picture = doc(mode);
        image(&mut picture, coral());
        let out = pdf(&picture, settings.clone());
        let written = text(&out);
        assert!(written.contains("[/DeviceN[/Lab#20Coral][/Lab<<"), "an image, {what}: {written}");
        // The image's DeviceN space and the Separation space it lists have the same tint function.
        let function = "/Range[0 100 -128 127 -128 127]/C0[100 0 0]/C1[55 60 40]/N 1";
        assert_eq!(written.matches(function).count(), 2, "an image, {what}: {written}");
        let color = reopened(&out, "Lab Coral");
        assert!(near(color, CORAL), "an image, {what}: {color:?}");

        let mut both = doc(mode);
        rect(&mut both, gradient(coral(), sage()));
        let out = pdf(&both, settings);
        let written = text(&out);
        // A CMYK document's canvas mixes the two in CMYK, and so does the file.
        let lab = written.contains("[/DeviceN[/Lab#20Coral/Lab#20Sage][/Lab<<");
        assert_eq!(lab, mode == ColorMode::Rgb, "a gradient, {what}: {written}");
        for (name, want) in [("Lab Coral", CORAL), ("Lab Sage", SAGE)] {
            let color = reopened(&out, name);
            assert!(near(color, want), "a gradient, {what}: {name} is {color:?}");
        }
    }
}

/// The tint function that file `pdf` has for its one DeviceN space of two Lab inks, from the tints
/// of the two to a Lab or CMYK color.
fn mix_of(pdf: Vec<u8>) -> impl Fn([f32; 2]) -> Color {
    let file = Pdf::new(Arc::new(pdf)).unwrap();
    let mut functions: Vec<Function> = file
        .objects()
        .into_iter()
        .filter(|o| matches!(o, Object::Stream(s) if s.dict().get::<i32>(b"FunctionType") == Some(4)))
        .map(|o| Function::new(&o).unwrap())
        .collect();
    assert_eq!(functions.len(), 1, "calculator functions");
    let mix = functions.remove(0);
    move |tints| {
        let out = mix.eval(tints.into_iter().collect()).unwrap();
        match out[..] {
            [l, a, b] => Color::Lab { l, a, b },
            [c, m, y, k] => Color::cmyk(c, m, y, k),
            _ => panic!("{} components", out.len()),
        }
    }
}

/// A CMYK document's canvas mixes two Lab inks in the CMYK amounts they separate to, and the file
/// has the same amounts all along the gradient, with and without a profile for its CMYK colors.
#[test]
fn a_mix_of_lab_spot_inks_in_a_cmyk_document_has_the_canvas_inks() {
    let mut d = doc(ColorMode::Cmyk);
    rect(&mut d, gradient(coral(), sage()));
    let Paint::Gradient(g) = gradient(coral(), sage()) else { panic!() };
    let shown = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).expect("two inks printed over each other");
    assert!(shown.stops.len() > 2, "{:?}", shown.stops);
    for settings in [json!({}), json!({"output": {"profiles": "all"}})] {
        let color = mix_of(pdf(&d, settings.clone()));
        for s in &shown.stops {
            let written = color([1.0 - s.offset, s.offset]);
            let (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) = (written, s.color) else {
                panic!("at {}, {settings}: {written:?} and {:?}", s.offset, s.color)
            };
            // The file holds each ink's own amounts to 1/255.
            let near = [c - c2, m - m2, y - y2, k - k2].iter().all(|v| v.abs() <= 0.005);
            assert!(near, "at {}, {settings}: {written:?} is not {:?}", s.offset, s.color);
        }
    }
}

/// The tint function of a DeviceN space of two inks: paper white without ink, each ink's own color
/// at 100%, one ink's tints on the line its flat fills take, and where both print, each filters the
/// light that the other lets through.
#[test]
fn a_mix_of_lab_spot_inks_multiplies_their_light() {
    let mut d = doc(ColorMode::Rgb);
    rect(&mut d, gradient(coral(), sage()));
    let color = mix_of(pdf(&d, json!({})));
    let half_coral = Lab::new(77.5, 30.0, 20.0);
    let [paper, over, under] = [Lab::new(100.0, 0.0, 0.0), half_coral, Lab::new(70.0, -30.0, 25.0)].map(lab_to_xyz);
    let both = xyz_to_lab([0, 1, 2].map(|i| over[i] * under[i] / paper[i]));
    for (tints, want) in [
        ([0.0, 0.0], Color::Lab { l: 100.0, a: 0.0, b: 0.0 }),
        ([1.0, 0.0], CORAL),
        ([0.0, 1.0], SAGE),
        ([0.5, 0.0], Color::Lab { l: half_coral.l, a: half_coral.a, b: half_coral.b }),
        ([0.5, 1.0], Color::Lab { l: both.l, a: both.a, b: both.b }),
    ] {
        assert!(near(color(tints), want), "{tints:?}: {:?} is not {want:?}", color(tints));
    }
    // An RGB document's canvas shows the gradient in the same colors.
    let Paint::Gradient(g) = gradient(coral(), sage()) else { panic!() };
    let shown = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).expect("two inks printed over each other");
    assert!(shown.stops.len() > 2, "{:?}", shown.stops);
    for s in &shown.stops {
        let written = color([1.0 - s.offset, s.offset]);
        assert!(near(written, s.color), "at {}: {written:?} is not {:?}", s.offset, s.color);
    }
    // From no tint of coral to all of it, then to sage: the tints of the one ink show in the same colors too.
    let mut tints = g.gradient.clone();
    let mut none = tints.stops[0].clone();
    (none.tint, none.color) = (0.0, CORAL.tinted(0.0));
    tints.stops[0].offset = 0.5;
    tints.stops.insert(0, none);
    let shown = vectorcraft_doc::inks::shown_gradient(&d, &tints).expect("two inks printed over each other");
    assert!(shown.stops.len() > 3 && shown.stops.iter().any(|s| s.offset > 0.0 && s.offset < 0.5), "{:?}", shown.stops);
    for s in &shown.stops {
        let (coral, sage) = if s.offset <= 0.5 { (s.offset * 2.0, 0.0) } else { (2.0 - s.offset * 2.0, s.offset * 2.0 - 1.0) };
        let written = color([coral, sage]);
        assert!(near(written, s.color), "at {}: {written:?} is not {:?}", s.offset, s.color);
    }
}

/// A document can hold an ink past Lab's range of a and b, which `/Range` clips only once the tint
/// is worked out: its tints and its mixes are those the canvas shows.
#[test]
fn an_ink_past_the_lab_range_has_the_canvas_colors() {
    let deep = Color::Lab { l: 55.0, a: 150.0, b: 40.0 };
    let mut d = doc(ColorMode::Rgb);
    add_spot(&mut d, "Deep Red", deep);
    let paint = gradient(spot("Deep Red", deep), sage());
    rect(&mut d, paint.clone());
    let out = pdf(&d, json!({}));
    assert!(text(&out).contains("/C0[100 0 0]/C1[55 150 40]/N 1"), "{}", text(&out));
    let color = mix_of(out);
    for (tints, want) in [([0.5, 0.0], deep.tinted(0.5)), ([1.0, 0.0], Color::Lab { l: 55.0, a: 127.0, b: 40.0 })] {
        assert!(near(color(tints), want), "{tints:?}: {:?} is not {want:?}", color(tints));
    }
    let Paint::Gradient(g) = paint else { panic!() };
    let shown = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).expect("two inks printed over each other");
    let [_, between @ .., _] = &shown.stops[..] else { panic!("{:?}", shown.stops) };
    assert!(!between.is_empty());
    for s in between {
        let written = color([1.0 - s.offset, s.offset]);
        assert!(near(written, s.color), "at {}: {written:?} is not {:?}", s.offset, s.color);
    }
}

/// One alternate space serves every ink of a DeviceN space: CMYK next to a process ink or a spot
/// ink not defined in Lab. The ink's own Separation space stays Lab.
#[test]
fn a_mix_with_other_inks_keeps_a_cmyk_alternate() {
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    for (other, space) in [
        (Paint::solid(cyan), "[/DeviceN[/Cyan/Lab#20Coral]/DeviceCMYK"),
        (spot("Sky", cyan), "[/DeviceN[/Lab#20Coral/Sky]/DeviceCMYK"),
        (spot("Team Purple", PURPLE), "[/DeviceN[/Lab#20Coral/Team#20Purple]/DeviceCMYK"),
    ] {
        let mut d = doc(ColorMode::Rgb);
        add_spot(&mut d, "Sky", cyan);
        rect(&mut d, gradient(coral(), other));
        let written = text(&pdf(&d, json!({})));
        assert!(written.contains(space), "{space}: {written}");
        assert!(written.contains("[/Separation/Lab#20Coral[/Lab<<"), "{space}: {written}");
    }
}

/// PDF/X-1a allows no Lab, and a document whose Spot Colors options use CMYK values has none.
#[test]
fn an_image_in_a_lab_spot_ink_is_cmyk_where_lab_is_not_used() {
    let mut d = doc(ColorMode::Cmyk);
    let picture = image(&mut d, coral());
    let mut cmyk_values = d.clone();
    cmyk_values.spot_use_lab = false;
    // PDF/X-1a takes no soft mask, which another colorized image has.
    d.node_mut(picture).unwrap().extras_mut().colorize_opaque = true;
    for (what, d, settings) in [("PDF/X-1a", &d, json!({"standard": "pdfX1a", "compatibility": "1.3"})), ("CMYK values", &cmyk_values, json!({}))] {
        let written = text(&pdf(d, settings));
        assert!(written.contains("[/DeviceN[/Lab#20Coral]/DeviceCMYK"), "{what}: {written}");
        assert!(!written.contains("[/Lab<<"), "{what}: {written}");
    }
}

/// A spot swatch named as a process plate prints on that plate, so its spaces, which process art
/// can use too, stay CMYK.
#[test]
fn a_lab_spot_swatch_named_as_a_process_plate_stays_cmyk() {
    let mut d = doc(ColorMode::Rgb);
    add_spot(&mut d, "Cyan", SAGE);
    rect(&mut d, spot("Cyan", SAGE));
    // Process cyan that overprints is written in a DeviceN space of the plate.
    let art = image(&mut d, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    d.node_mut(art).unwrap().extras_mut().colorize_overprint = true;
    let written = text(&pdf(&d, json!({})));
    assert!(written.contains("[/Separation/Cyan/DeviceCMYK"), "{written}");
    assert!(written.contains("[/DeviceN[/Cyan]/DeviceCMYK"), "{written}");
}
