//! Spot inks defined in RGB keep their color in the PDFs of RGB documents: their Separation and
//! DeviceN spaces have an RGB alternate.

use std::sync::Arc;

use craft::pdf::interpret::Function;
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::Object;
use craft_geom::{Affine, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::cms::{GENERIC_CMYK, WIDE_GAMUT_RGB};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};

use crate::*;

pub(super) const PURPLE: Color = Color::Rgb { r: 74.0 / 255.0, g: 0.0, b: 123.0 / 255.0 };
const TEAL: Color = Color::Rgb { r: 0.0, g: 0.6, b: 0.4 };

/// A document of `mode` with the spot swatches "Team Purple" and "Deep Teal", both defined in RGB,
/// and no default swatches, since art links to the first swatch of a name.
pub(super) fn doc(mode: ColorMode) -> Document {
    let mut d = Document::new_with_mode(200.0, 100.0, mode);
    d.swatches.clear();
    for (name, color) in [("Team Purple", PURPLE), ("Deep Teal", TEAL)] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    d
}

pub(super) fn spot(name: &str, color: Color) -> Paint {
    Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 }
}

fn add(d: &mut Document, n: Node) -> NodeId {
    let at = d.node_count();
    d.insert(d.default_layer(), at, n).unwrap()
}

/// Add a rectangle filled with `fill`.
pub(super) fn rect(d: &mut Document, fill: Paint) {
    let x = d.node_count() as f64 * 25.0;
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(fill, Paint::None, 0.0));
    add(d, n);
}

/// Add a black and white image colorized with `paint` → its id.
pub(super) fn image(d: &mut Document, paint: Paint) -> NodeId {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let gray = Image::from_raw(2, 1, ChannelLayout::Gray, SampleType::U8, vec![0, 255]).unwrap();
    d.images.insert("pic".into(), ImageBlob::png(encode(&gray, Format::Png, &EncodeOptions::default()).unwrap()));
    let im = ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(paint));
    add(d, n)
}

/// A linear gradient from `from` to `to`.
pub(super) fn gradient(from: Paint, to: Paint) -> Paint {
    let stop = |offset: f32, paint: Paint| match paint {
        Paint::Solid { color, swatch, tint } => GradientStop { swatch, tint, ..GradientStop::new(offset, color) },
        other => panic!("{other:?}"),
    };
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0, from), stop(1.0, to)]))))
}

/// The export of `d` with `settings`, content streams left readable.
pub(super) fn pdf(d: &Document, settings: Value) -> Vec<u8> {
    let mut settings: PdfSettings = serde_json::from_value(settings).unwrap();
    settings.compression.compress_text = false;
    if settings.standard != Standard::None {
        settings.compatibility = settings.standard.version();
    }
    export_with_report(d, &PdfOptions { settings, created: Some(1_700_000_000), ..Default::default() }).unwrap().bytes
}

pub(super) fn text(pdf: &[u8]) -> String {
    String::from_utf8_lossy(pdf).into_owned()
}

/// Are `a` and `b` one RGB color, to a step of 8 bits?
fn near(a: Color, b: Color) -> bool {
    let (Color::Rgb { r, g, b }, Color::Rgb { r: r2, g: g2, b: b2 }) = (a, b) else { return false };
    [r - r2, g - g2, b - b2].iter().all(|v| v.abs() <= 1.5 / 255.0)
}

/// The color spot swatch `name` has when `pdf` is opened.
pub(super) fn reopened(pdf: &[u8], name: &str) -> Color {
    let d = import(pdf).unwrap();
    let swatch = d.swatch(name).unwrap_or_else(|| panic!("no {name} swatch"));
    assert!(swatch.spot, "{name} prints on its own plate");
    swatch.paint.color().unwrap()
}

#[test]
fn an_rgb_spot_fill_has_the_color_of_the_same_plain_fill() {
    let mut d = doc(ColorMode::Rgb);
    rect(&mut d, spot("Team Purple", PURPLE));
    rect(&mut d, Paint::solid(PURPLE));
    for settings in [
        json!({}),
        json!({"output": {"profiles": "all"}}),
        json!({"standard": "pdfA2b"}),
        json!({"output": {"conversion": "destination", "destination": WIDE_GAMUT_RGB}}),
        json!({"output": {"conversion": "destination", "destination": WIDE_GAMUT_RGB, "profiles": "all"}}),
    ] {
        let out = pdf(&d, settings.clone());
        assert!(!text(&out).contains("DeviceCMYK"), "{settings}");
        let back = import(&out).unwrap();
        let mut fills = vec![];
        back.walk(|n| {
            fills.extend(n.appearance.items.iter().filter_map(|i| match i {
                AppearanceItem::Fill(f) => f.paint.color().map(|c| (c, matches!(&f.paint, Paint::Solid { swatch: Some(_), .. }))),
                _ => None,
            }));
        });
        let [(ink, true), (plain, false)] = fills[..] else { panic!("{settings}: {fills:?}") };
        assert!(near(ink, plain), "{settings}: {ink:?} is not {plain:?}");
    }
    assert!(text(&pdf(&d, json!({}))).contains("[/Separation/Team#20Purple/DeviceRGB<<"), "an RGB alternate");
    assert!(near(reopened(&pdf(&d, json!({})), "Team Purple"), PURPLE));
}

#[test]
fn gradients_and_images_in_rgb_spot_inks_keep_their_colors() {
    let purple = || spot("Team Purple", PURPLE);
    let teal = || spot("Deep Teal", TEAL);
    let mut tint = doc(ColorMode::Rgb);
    rect(&mut tint, gradient(purple(), Paint::solid(Color::WHITE)));
    let mut picture = doc(ColorMode::Rgb);
    image(&mut picture, purple());
    let mut both = doc(ColorMode::Rgb);
    rect(&mut both, gradient(purple(), teal()));
    for settings in [json!({}), json!({"output": {"profiles": "all"}})] {
        for (what, d, space) in [
            ("a gradient of one ink", &tint, "[/Separation/Team#20Purple"),
            ("an image", &picture, "[/DeviceN[/Team#20Purple]"),
            ("a gradient of two inks", &both, "[/DeviceN[/Team#20Purple/Deep#20Teal]"),
        ] {
            let out = pdf(d, settings.clone());
            let written = text(&out);
            assert!(written.contains(space) && !written.contains("DeviceCMYK"), "{what}, {settings}: {written}");
            let color = reopened(&out, "Team Purple");
            assert!(near(color, PURPLE), "{what}, {settings}: {color:?}");
        }
        // The image's DeviceN space and the Separation space it lists have the same tint function.
        let written = text(&pdf(&picture, settings.clone()));
        let function = "/Range[0 1 0 1 0 1]/C0[1 1 1]/C1[0.2901961 0 0.48235294]/N 1";
        assert_eq!(written.matches(function).count(), 2, "{settings}: {written}");
        let color = reopened(&pdf(&both, settings.clone()), "Deep Teal");
        assert!(near(color, TEAL), "{settings}: {color:?}");
    }
}

/// The tint function of a DeviceN space of two inks: white without ink, each ink's own color at
/// 100%, and where both print, each filters what the other lets through.
#[test]
fn a_mix_of_rgb_spot_inks_multiplies_their_colors() {
    // Coral takes no red away.
    let coral = Color::Rgb { r: 1.0, g: 0.4, b: 0.2 };
    let mut d = doc(ColorMode::Rgb);
    d.swatches.push(Swatch { name: "Coral".into(), paint: Paint::solid(coral), global: true, spot: true });
    rect(&mut d, gradient(spot("Team Purple", PURPLE), spot("Coral", coral)));
    let file = Pdf::new(Arc::new(pdf(&d, json!({})))).unwrap();
    let functions: Vec<Function> = file
        .objects()
        .into_iter()
        .filter(|o| matches!(o, Object::Stream(s) if s.dict().get::<i32>(b"FunctionType") == Some(4)))
        .map(|o| Function::new(&o).unwrap())
        .collect();
    let [mix] = &functions[..] else { panic!("{} functions", functions.len()) };
    let color = |tints: [f32; 2]| -> Color {
        let out = mix.eval(tints.into_iter().collect()).unwrap();
        let [r, g, b] = out.as_slice().try_into().unwrap();
        Color::Rgb { r, g, b }
    };
    let (Color::Rgb { r, g, b }, Color::Rgb { r: r2, g: g2, b: b2 }) = (PURPLE, coral) else { panic!() };
    let half = |v: f32| (1.0 + v) / 2.0;
    for (tints, want) in [
        ([0.0, 0.0], Color::WHITE),
        ([1.0, 0.0], PURPLE),
        ([0.0, 1.0], coral),
        ([0.5, 1.0], Color::Rgb { r: half(r) * r2, g: half(g) * g2, b: half(b) * b2 }),
    ] {
        assert!(near(color(tints), want), "{tints:?}: {:?} is not {want:?}", color(tints));
    }
}

/// With tagged colors, an image in an ink uses the sRGB space of the ink's flat fills.
#[test]
fn tagged_spot_inks_share_one_srgb_space() {
    let mut d = doc(ColorMode::Rgb);
    image(&mut d, spot("Team Purple", PURPLE));
    let tagged = json!({"output": {"profiles": "all"}});
    // Alone, the image has a space added to the file, with a profile its version can hold: PDF 1.4
    // takes ICC version 2, PDF 1.7 also version 4.
    for (compatibility, major) in [("1.4", 2), ("1.7", 4)] {
        let out = pdf(&d, json!({"compatibility": compatibility, "output": {"profiles": "all"}}));
        assert!(text(&out).contains("[/DeviceN[/Team#20Purple][/ICCBased "), "{compatibility}: {}", text(&out));
        let profiles: Vec<u8> = Pdf::new(Arc::new(out))
            .unwrap()
            .objects()
            .into_iter()
            .filter_map(|o| match o {
                Object::Stream(s) if s.dict().get::<i32>(b"N") == Some(3) => s.decoded().unwrap().get(8).copied(),
                _ => None,
            })
            .collect();
        assert_eq!(profiles, [major], "{compatibility}: the major version of each RGB profile");
    }
    rect(&mut d, spot("Team Purple", PURPLE));
    let written = text(&pdf(&d, tagged));
    let after = |head: &str| {
        let (_, rest) = written.split_once(head).unwrap_or_else(|| panic!("no {head}: {written}"));
        rest.split(" R").next().unwrap().trim().to_string()
    };
    assert_eq!(after("[/DeviceN[/Team#20Purple]"), after("[/Separation/Team#20Purple"));
}

#[test]
fn rgb_spot_inks_keep_a_cmyk_alternate_for_a_press() {
    for (what, mode, settings) in [
        ("a CMYK document", ColorMode::Cmyk, json!({})),
        ("PDF/X-4", ColorMode::Rgb, json!({"standard": "pdfX4"})),
        ("a CMYK destination", ColorMode::Rgb, json!({"output": {"conversion": "destination", "destination": GENERIC_CMYK}})),
    ] {
        let mut d = doc(mode);
        rect(&mut d, spot("Team Purple", PURPLE));
        image(&mut d, spot("Team Purple", PURPLE));
        let written = text(&pdf(&d, settings));
        assert!(written.contains("[/DeviceN[/Team#20Purple]"), "{what}: {written}");
        assert!(written.contains("/C0[0 0 0 0]") && !written.contains("/C0[1 1 1]"), "{what}: {written}");
    }
}

/// A spot swatch named as a process plate prints on that plate, so its spaces, which process art
/// can use too, stay CMYK.
#[test]
fn an_rgb_spot_swatch_named_as_a_process_plate_stays_cmyk() {
    let mut d = doc(ColorMode::Rgb);
    d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(TEAL), global: true, spot: true });
    rect(&mut d, spot("Cyan", TEAL));
    // Process cyan that overprints is written in a DeviceN space of the plate.
    let art = image(&mut d, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    d.node_mut(art).unwrap().extras_mut().colorize_overprint = true;
    let written = text(&pdf(&d, json!({})));
    assert!(written.contains("[/Separation/Cyan/DeviceCMYK"), "{written}");
    assert!(written.contains("[/DeviceN[/Cyan]/DeviceCMYK"), "{written}");
}

/// One alternate space serves every ink of a DeviceN space: CMYK next to a process ink or a spot
/// ink defined in CMYK. The ink's own Separation space stays RGB.
#[test]
fn a_mix_with_cmyk_inks_keeps_a_cmyk_alternate() {
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    for (other, space) in
        [(Paint::solid(cyan), "[/DeviceN[/Cyan/Team#20Purple]/DeviceCMYK"), (spot("Sky", cyan), "[/DeviceN[/Team#20Purple/Sky]/DeviceCMYK")]
    {
        let mut d = doc(ColorMode::Rgb);
        d.swatches.push(Swatch { name: "Sky".into(), paint: Paint::solid(cyan), global: true, spot: true });
        rect(&mut d, gradient(spot("Team Purple", PURPLE), other));
        let written = text(&pdf(&d, json!({})));
        assert!(written.contains(space), "{space}: {written}");
        assert!(written.contains("[/Separation/Team#20Purple/DeviceRGB<<"), "{space}: {written}");
        assert!(!written.contains("[/Separation/Team#20Purple/DeviceCMYK"), "one definition of the ink: {written}");
    }
}
