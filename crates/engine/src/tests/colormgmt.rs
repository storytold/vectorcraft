//! Colour management: document colour mode through the CMS, gamut checks, profiles, proofing,
//! overprint preview, separations and CMYK/spot PDF output.

use std::sync::Mutex;

use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self};

use crate::*;

include!("support/shared/colormgmt.rs");
include!("support/colormgmt.rs");

/// Graphic styles need the same matching pass; unmatched and unreadable overrides remain usable.
#[test]
fn brush_key_conversion_handles_styles_unmatched_and_unreadable_keys() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (s, stroke, base) = tint_key_document();
    let original = &s.doc().unwrap().doc;
    let independent = Color::rgb(0.9, 0.1, 0.3);
    for (brush, key) in [
        (Some("Tint Bar"), json!(base.tinted(0.5))),
        (Some("Tint Bar"), json!(independent)),
        (Some("Missing"), json!(independent)),
        (None, json!(independent)),
        (Some("Tint Bar"), json!("invalid")),
    ] {
        let mut d = (**original).clone();
        let n = d.node_mut(stroke).unwrap();
        let st = n.appearance.stroke_mut().unwrap();
        st.brush = brush.map(str::to_string);
        st.brush_options.insert("colorization".into(), json!({"method": "hueShift", "key": key}));
        let appearance = (*n.appearance).clone();
        d.graphic_styles.push(vectorcraft_doc::GraphicStyle::new("Brushed", appearance));
        cmd::colormgmt::convert_art_and_style_colors(&mut d, &|c| to_cmyk(*c), &|c| *c, false);
        for appearance in [&d.node(stroke).unwrap().appearance, &d.graphic_styles.last().unwrap().appearance] {
            let actual = &appearance.stroke().unwrap().brush_options["colorization"]["key"];
            if key.is_string() {
                assert_eq!(actual, &key, "unreadable overrides stay unchanged");
            } else {
                let want = if key == json!(base.tinted(0.5)) { to_cmyk(base).tinted(0.5) } else { to_cmyk(independent) };
                assert_eq!(serde_json::from_value::<Color>(actual.clone()).unwrap(), want, "brush: {brush:?}");
            }
        }
    }
}

/// The stops of character and paragraph styles and of gradient swatches keep the source of their
/// converted ink, and their tints are mixed from it.
#[test]
fn style_and_swatch_gradient_stops_follow_the_converted_tint_source() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
    use vectorcraft_doc::{ColorMode, Document, TextStyleDef};

    let (old, new) = (Color::cmyk(0.2, 0.9, 0.4, 0.1), Color::cmyk(0.1, 0.8, 0.4, 0.0));
    let (rgb, converted) = (Color::rgb(0.7, 0.2, 0.5), Color::rgb(0.6, 0.3, 0.5));
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(old), global: true, spot: true });
    d.set_tint_source("Ink", rgb);
    let mut g = Gradient::new(
        GradientKind::Linear,
        vec![
            GradientStop { swatch: Some("Ink".into()), tint: 0.5, ..GradientStop::new(0.0, rgb.tinted(0.5)) },
            GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(1.0, old) },
        ],
    );
    assert!(d.source_stops(&mut g));
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    d.swatches.push(Swatch { name: "Ink Fade".into(), paint: paint.clone(), global: false, spot: false });
    let paint = serde_json::to_value(paint).unwrap();
    let mut character = TextStyleDef::new("Ink Fill", Default::default());
    character.attrs.insert("fill".into(), paint.clone());
    d.char_styles.push(character);
    let mut paragraph = TextStyleDef::new("Ink Stroke", Default::default());
    paragraph.char_attrs.insert("stroke".into(), paint);
    d.para_styles.push(paragraph);

    cmd::colormgmt::convert_art_and_style_colors(&mut d, &|c| if *c == old { new } else { *c }, &|_| converted, false);
    let in_styles = [&d.char_styles[0].attrs["fill"], &d.para_styles[0].char_attrs["stroke"]].map(|v| serde_json::from_value(v.clone()).unwrap());
    for paint in in_styles.into_iter().chain([d.swatch("Ink Fade").unwrap().paint.clone()]) {
        let Paint::Gradient(g) = paint else { panic!("a gradient") };
        assert_eq!(g.gradient.stops[0].color, converted.tinted(0.5));
        assert_eq!(g.gradient.stops[1].color, new);
        assert!(g.gradient.stops.iter().all(|s| s.tint_source() == Some(converted)));
    }
}

/// Mixed models use the document profiles before mixing inks; shared RGB points keep their
/// authoring components, even when another document has made the working spaces active.
#[test]
fn mixed_freeform_points_store_through_the_documents_own_profiles() {
    if !super::in_own_process("tests::colormgmt::mixed_freeform_points_store_through_the_documents_own_profiles") {
        return;
    }
    use craft_geom::{Point, Rect};
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    for second in [Color::cmyk(0.1, 0.7, 0.2, 0.0), Color::rgb(0.8, 0.2, 0.1)] {
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
        g.set_freeform(Freeform {
            points: vec![FreeformPoint::new((0.0, 0.0).into(), Color::rgb(0.2, 0.6, 0.3)), FreeformPoint::new((20.0, 10.0).into(), second)],
            ..Default::default()
        });
        let bounds = Rect::new(0.0, 0.0, 20.0, 10.0);
        let at = Point::new(10.0, 5.0);
        let d = &s.doc().unwrap().doc;
        let own = cmd::colormgmt::doc_cms(d);
        let green = Color::rgb(0.2, 0.6, 0.3);
        assert_ne!(own.display_rgb(&green), cms::working().display_rgb(&green), "the assigned profile shows RGB differently");
        // Another session's document puts the working spaces in place as the active settings.
        Session::new().execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let (stored, _) = cmd::expand::gradient_sampler(&g, bounds, d)(at);
        if let Color::Rgb { r, g, b } = second {
            let Color::Rgb { r: sr, g: sg, b: sb } = stored else { panic!("shared RGB stays RGB: {stored:?}") };
            assert!(
                (sr - (0.2 + r) / 2.0).abs() < 1e-5 && (sg - (0.6 + g) / 2.0).abs() < 1e-5 && (sb - (0.3 + b) / 2.0).abs() < 1e-5,
                "mixed in the authoring model: {stored:?}"
            );
        } else {
            let Color::Cmyk { c, m, y, k } = stored else { panic!("stored as CMYK: {stored:?}") };
            // Halfway between the two points: the mean of their inks, separated through the
            // document's own profiles.
            let intent = own.settings().intent;
            let [gc, gm, gy, gk] = own.to_cmyk(&green, intent);
            let other = own.to_cmyk(&second, intent);
            let want: [f32; 4] = std::array::from_fn(|i| ([gc, gm, gy, gk][i] + other[i]) / 2.0);
            assert!([c, m, y, k].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3), "mixed as inks: {stored:?} vs {want:?}");
            let working = cms::working().to_cmyk(&green, intent);
            assert!(working.iter().zip([gc, gm, gy, gk]).any(|(a, b)| (a - b).abs() > 1e-3), "the working profiles separate green differently");
        }
    }
}

/// A linear gradient from cyan to an RGB green, sampled for a CMYK document whose assigned RGB
/// profile is not the working one, separates the green stop through the document's own profiles
/// and mixes the inks.
#[test]
fn mixed_gradient_stops_separate_through_the_documents_own_profiles() {
    if !super::in_own_process("tests::colormgmt::mixed_gradient_stops_separate_through_the_documents_own_profiles") {
        return;
    }
    use craft_geom::{Point, Rect};
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    let (cyan, green) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(0.2, 0.6, 0.3));
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, cyan), GradientStop::new(1.0, green)]));
    let bounds = Rect::new(0.0, 0.0, 20.0, 10.0);
    let d = &s.doc().unwrap().doc;
    let own = cmd::colormgmt::doc_cms(d);
    let ink = |cms: &cms::Cms| cms.to_cmyk(&green, cms.settings().intent);
    let (theirs, working) = (ink(&own), ink(&cms::working()));
    assert!(theirs.iter().zip(working).any(|(a, b)| (a - b).abs() > 0.01), "the assigned profile separates green differently");
    // Another session's document puts the working spaces in place as the active settings.
    Session::new().execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let sample = cmd::expand::gradient_sampler(&g, bounds, d);
    let inks = |p: Point| match sample(p).0 {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        c => panic!("CMYK expected: {c:?}"),
    };
    let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
    assert!(close(inks(Point::new(20.0, 5.0)), theirs), "the green stop: {:?} vs {theirs:?}", inks(Point::new(20.0, 5.0)));
    let half: [f32; 4] = std::array::from_fn(|i| ([1.0, 0.0, 0.0, 0.0][i] + theirs[i]) / 2.0);
    assert!(close(inks(Point::new(10.0, 5.0)), half), "halfway, half of each stop's inks: {:?} vs {half:?}", inks(Point::new(10.0, 5.0)));
}

/// Saving refuses a target that is not a device, bad params, a bad name and a file larger than
/// loading reads; loading refuses a file
/// that is too large, not a proof setup, newer, or whose device is a profile that is not loaded,
/// and the proof view stays as it was.
#[test]
pub(crate) fn proof_setup_files_refuse_what_they_cannot_use() {
    if !super::in_own_process("tests::colormgmt::proof_setup_files_refuse_what_they_cannot_use") {
        return;
    }
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _v = DefaultView::new();
    let dir = vectorcraft_testkit::TempDir::new("proof-setup-refused");
    let file = |n: &str| dir.join(n).to_string_lossy().to_string();
    let mut s = session();
    let path = file("a.vcproof");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "target": "protanopia"}), "`protanopia` is not a device to simulate");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "target": "rgb:Nope"}), "unknown RGB profile `Nope`");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "simulateBlack": "yes"}), "`simulateBlack` must be true or false");
    refused(&mut s, "view.proofSetup.save", json!({}), "missing `path` or `name`");
    refused(&mut s, "view.proofSetup.save", json!({"path": path, "name": "x"}), "not both");
    refused(&mut s, "view.proofSetup.save", json!({"path": " "}), "`path` is empty");
    refused(&mut s, "view.proofSetup.save", json!({"name": "x"}), "need the preferences folder");
    assert!(!std::path::Path::new(&path).exists(), "nothing is written");
    s.attach_proof_setups(dir.join("Proof Setups"));
    for bad_name in ["", "  ", "../up", "a/b", "a\\b", ".hidden", "c:d"] {
        refused(&mut s, "view.proofSetup.save", json!({"name": bad_name}), "`name`");
    }
    refused(&mut s, "view.proofSetup.save", json!({"name": "x".repeat(101)}), "longer than 100 characters");
    // A device whose name makes the file larger than load reads is refused, and nothing is written.
    let long = "Long Profile Name ".repeat(4000);
    cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some(long.clone())).unwrap();
    let refusal = s.execute("view.proofSetup.save", &json!({"path": path, "target": format!("rgb:{long}")}));
    cms::unregister_icc(&long);
    assert!(refusal.unwrap_err().to_string().contains("larger than 65536 bytes"), "a setup load can't read is refused");
    assert!(!std::path::Path::new(&path).exists(), "nothing is written");
    let before = vectorcraft_render::proof::view();
    let write = |n: &str, text: &str| {
        let p = file(n);
        std::fs::write(&p, text).unwrap();
        p
    };
    let ok = r#"{"format": "vectorcraft-proof-setup", "version": 1, "target": "workingCmyk", "intent": "relative"}"#;
    let cases = [
        (write("big.vcproof", &format!("{ok}{}", " ".repeat(64 << 10))), "larger than 65536 bytes"),
        (write("junk.vcproof", "not json"), "not a proof setup file"),
        (write("other.vcproof", r#"{"format": "other", "version": 1}"#), "not a VectorCraft proof setup file"),
        (write("newer.vcproof", &ok.replace("\"version\": 1", "\"version\": 2")), "made by a newer VectorCraft"),
        (write("missing.vcproof", &ok.replace("workingCmyk", "cmyk:Not Loaded")), "the CMYK profile `Not Loaded`, which is not loaded"),
        (write("blind.vcproof", &ok.replace("workingCmyk", "deuteranopia")), "not a device to simulate"),
        (write("intent.vcproof", &ok.replace("relative", "vivid")), "unknown intent `vivid`"),
        (write("flag.vcproof", &ok.replace("}", r#", "simulatePaper": 1}"#)), "`simulatePaper` must be true or false"),
    ];
    for (p, msg) in cases {
        for cmd in ["view.proofSetup.load", "view.proofSetup.read"] {
            refused(&mut s, cmd, json!({"path": p}), msg);
        }
    }
    refused(&mut s, "view.proofSetup.load", json!({"path": file("gone.vcproof")}), "gone.vcproof");
    assert_eq!(vectorcraft_render::proof::view(), before, "the proof view is unchanged");
    // A file of the limit's size is read.
    let padded = format!("{ok}{}", " ".repeat((64 << 10) - ok.len()));
    s.execute("view.proofSetup.load", &json!({"path": write("limit.vcproof", &padded)})).unwrap();
}
