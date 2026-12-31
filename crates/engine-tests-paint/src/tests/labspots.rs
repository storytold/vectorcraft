//! Spot colours defined in Lab: Lab swatches through Swatch Options, the Spot Colors options
//! (Lab values or CMYK equivalents for display and separations), Lab alternates in PDF, and the
//! saved setting.

use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Model};
use vectorcraft_color::{Color, Paint};
use vectorcraft_render::proof;

use crate::tests_colormgmt::GLOBAL;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

fn fill(s: &Session, id: NodeId) -> Paint {
    doc(s).node(id).unwrap().appearance.fill_paint()
}

const LAB: Color = Color::Lab { l: 55.0, a: 60.0, b: 40.0 };

fn linked(color: Color, tint: f32) -> Paint {
    Paint::Solid { color, swatch: Some("Lab Ink".into()), tint }
}

/// The working-CMYK equivalent of a Lab colour, what CMYK spot options show.
fn cmyk_of(c: Color) -> Color {
    let cms = cms::active();
    cms.convert(&c, Model::Cmyk, cms.settings().intent)
}

/// A document with the Lab spot swatch "Lab Ink" and a rectangle filled with 40 % of it.
fn lab_ink() -> (Session, NodeId) {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Lab Ink", "color": {"l": 55, "a": 60, "b": 40}, "spot": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "swatch": "Lab Ink", "tint": 40}));
    (s, id)
}

#[test]
fn swatch_options_define_spot_colours_in_lab() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 80, "y": 60, "k": 0}, "spot": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "swatch": "Ink"}));
    // Lab mode converts the swatch's colour through the CMS; linked art follows.
    run(&mut s, "swatch.edit", json!({"name": "Ink", "mode": "lab"}));
    let lab = doc(&s).swatch("Ink").unwrap().paint.color().unwrap();
    assert_eq!(lab.model(), Model::Lab);
    let back = cmyk_of(lab);
    let Color::Cmyk { c, m, y, k } = back else { panic!("{back:?}") };
    assert!(c < 0.03 && (m - 0.8).abs() < 0.03 && (y - 0.6).abs() < 0.03 && k < 0.03, "Lab of C0 M80 Y60 K0 separates back: {back:?}");
    assert_eq!(fill(&s, id), Paint::Solid { color: lab, swatch: Some("Ink".into()), tint: 1.0 });
    // Lab values given directly; the swatch list reports the model.
    let r = run(&mut s, "swatch.edit", json!({"name": "Ink", "color": {"l": 55, "a": 60, "b": 40}}));
    assert_eq!(r["relinked"], 1);
    assert_eq!(fill(&s, id).color(), Some(LAB));
    let list = run(&mut s, "swatch.list", json!({}));
    let ink = list["swatches"].as_array().unwrap().iter().find(|w| w["name"] == "Ink").unwrap();
    assert_eq!((ink["color"]["model"].as_str(), ink["spot"].as_bool()), (Some("lab"), Some(true)));
    assert!(s.execute("swatch.edit", &json!({"name": "Ink", "mode": "xyz"})).unwrap_err().to_string().contains("lab"));
}

#[test]
fn spot_colors_options_switch_lab_spots_between_lab_and_cmyk() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, id) = lab_ink();
    assert!(doc(&s).spot_use_lab, "Lab values by default");
    assert_eq!(fill(&s, id), linked(LAB.tinted(0.4), 0.4));
    // A gradient stop and a tint swatch of the ink follow too; a process swatch doesn't.
    run(&mut s, "swatch.new", json!({"swatch": "Lab Ink", "tint": 70}));
    let g = NodeId(run(&mut s, "shape.rectangle", json!({"x": 50, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [g.0], "gradient": {"stops": [{"offset": 0, "swatch": "Lab Ink"}, {"offset": 1, "color": "#ffffff"}]}}),
    );
    assert_eq!(run(&mut s, "swatch.spotOptions", json!({})), json!({"useLab": true, "relinked": 0}), "no change: a query");

    let r = run(&mut s, "swatch.spotOptions", json!({"useLab": false}));
    assert_eq!(r, json!({"useLab": false, "relinked": 3}));
    let cmyk = cmyk_of(LAB);
    assert!(matches!(cmyk, Color::Cmyk { .. }));
    assert_eq!(fill(&s, id), linked(cmyk.tinted(0.4), 0.4), "the CMYK equivalent at the same tint");
    assert_eq!(doc(&s).swatch("Lab Ink 70%").unwrap().paint, linked(cmyk.tinted(0.7), 0.7));
    let Paint::Gradient(gp) = fill(&s, g) else { panic!("gradient") };
    assert_eq!((gp.gradient.stops[0].color, gp.gradient.stops[0].swatch.as_deref()), (cmyk, Some("Lab Ink")));
    assert_eq!(doc(&s).swatch("Lab Ink").unwrap().paint.color(), Some(LAB), "the definition stays Lab");
    assert_eq!(doc(&s).global_color("Lab Ink"), Some(cmyk));
    // New art takes the CMYK equivalent; the Separations plate shows it.
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "swatch": "Lab Ink", "tint": 50}));
    assert_eq!(fill(&s, id), linked(cmyk.tinted(0.5), 0.5));
    let plate = |s: &Session| proof::plates(doc(s)).into_iter().find(|p| p.name == "Lab Ink").unwrap().rgb;
    assert_eq!(plate(&s), cmyk.to_rgb());
    // One undo step back to Lab values.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).spot_use_lab);
    assert_eq!(fill(&s, id), linked(LAB.tinted(0.4), 0.4));
    assert_eq!(plate(&s), LAB.to_rgb());
    assert!(s.execute("swatch.spotOptions", &json!({"useLab": "yes"})).is_err());
}

/// The tint, gradient and pattern art of a library come into a document with the color its Spot Colors option shows for
/// the Lab spot color they link to, whichever way the library stores them. Adding them again adds nothing.
#[test]
fn swatches_added_from_a_library_show_a_lab_spot_as_the_document_does() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    const NAMES: [&str; 5] = ["Lab Ink", "Ink Tint", "Ink Ramp", "Ink Weave", "Ink Mix"];
    for use_lab in [false, true] {
        let (mut s, id) = lab_ink();
        run(&mut s, "swatch.new", json!({"name": "Ink Tint", "swatch": "Lab Ink", "tint": 70}));
        let stops = json!([{"offset": 0, "swatch": "Lab Ink"}, {"offset": 1, "color": "#ffffff"}]);
        run(&mut s, "swatch.new", json!({"name": "Ink Ramp", "gradient": {"stops": stops}}));
        s.edit("Pattern", |d, _| {
            let art = std::sync::Arc::new(d.node(id).unwrap().clone());
            d.patterns.push(vectorcraft_doc::PatternDef::new("Ink Weave", vec![art]));
            let paint = Paint::Pattern { pattern: "Ink Weave".into(), xf: Default::default() };
            d.swatches.push(vectorcraft_color::Swatch { name: "Ink Weave".into(), paint, global: false, spot: false });
            Ok(())
        })
        .unwrap();
        run(&mut s, "swatch.spotOptions", json!({ "useLab": !use_lab }));
        // A gradient whose first stop prints the ink with some black.
        let mixed = Color::Cmyk { c: 0.1, m: 0.7, y: 0.6, k: 0.5 };
        s.edit("Mix", |d, _| {
            let mut mix = d.swatch("Ink Ramp").unwrap().clone();
            mix.name = "Ink Mix".into();
            let Paint::Gradient(g) = &mut mix.paint else { panic!("a gradient swatch") };
            (g.gradient.stops[0].color, g.gradient.stops[0].plates) = (mixed, Some([0.0, 0.0, 0.0, 0.5]));
            let weave = d.patterns.iter_mut().find(|p| p.name == "Ink Weave").unwrap();
            let mut art = vectorcraft_doc::Node::clone(&weave.art[0]);
            art.id = vectorcraft_doc::NodeId(9_000);
            art.appearance.set_fill(mix.paint.clone());
            weave.art.push(std::sync::Arc::new(art));
            d.swatches.push(mix);
            Ok(())
        })
        .unwrap();
        let data = run(&mut s, "document.serialize", json!({}))["dataBase64"].clone();
        let library = run(&mut s, "swatch.library.load", json!({"dataBase64": data, "name": "Inks.vectorcraft"}))["library"].clone();

        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.spotOptions", json!({ "useLab": use_lab }));
        let r = run(&mut s, "swatch.library.add", json!({"library": library, "names": NAMES}));
        assert_eq!(r["added"], json!(NAMES), "Lab values {use_lab}");
        let shown = if use_lab { LAB } else { cmyk_of(LAB) };
        let d = doc(&s);
        assert_eq!(d.swatch("Lab Ink").unwrap().paint, Paint::solid(LAB), "Lab values {use_lab}: the definition stays Lab");
        assert_eq!(d.swatch("Ink Tint").unwrap().paint, linked(shown.tinted(0.7), 0.7), "Lab values {use_lab}");
        let Paint::Gradient(ramp) = &d.swatch("Ink Ramp").unwrap().paint else { panic!("a gradient swatch") };
        let stop = &ramp.gradient.stops[0];
        assert_eq!((stop.color, stop.swatch.as_deref()), (shown, Some("Lab Ink")), "Lab values {use_lab}");
        let Paint::Gradient(mix) = &d.swatch("Ink Mix").unwrap().paint else { panic!("a gradient swatch") };
        assert_eq!(mix.gradient.stops[0].color, mixed, "Lab values {use_lab}: the ink with black keeps its color");
        let weave = d.pattern("Ink Weave").unwrap().art[0].appearance.fill_paint();
        assert_eq!(weave, linked(shown.tinted(0.4), 0.4), "Lab values {use_lab}: the pattern's art");
        let Paint::Gradient(mix) = d.pattern("Ink Weave").unwrap().art[1].appearance.fill_paint() else { panic!("a gradient fill") };
        assert_eq!(mix.gradient.stops[0].color, mixed, "Lab values {use_lab}: the ink with black in the pattern's art");

        let before = d.clone();
        let r = run(&mut s, "swatch.library.add", json!({"library": library, "names": NAMES}));
        assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(NAMES)), "Lab values {use_lab}");
        assert_eq!(*doc(&s), before, "Lab values {use_lab}: nothing added again");
    }
}

/// Libraries of colors on screen hold a Lab spot color as the document shows it; the native format
/// keeps its Lab values.
#[test]
fn saved_libraries_hold_a_lab_spot_as_the_spot_colors_option_shows_it() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, _) = lab_ink();
    // A green that the working CMYK space can't hold.
    const GREEN: Color = Color::Lab { l: 87.0, a: -86.0, b: 83.0 };
    run(&mut s, "swatch.edit", json!({"name": "Lab Ink", "color": {"l": 87, "a": -86, "b": 83}}));
    let cmyk = cmyk_of(GREEN);
    assert_ne!(GREEN.to_rgba8(1.0), cmyk.to_rgba8(1.0), "the two show different colors");
    for (use_lab, shown) in [(true, GREEN), (false, cmyk)] {
        run(&mut s, "swatch.spotOptions", json!({ "useLab": use_lab }));
        let save = |s: &mut Session, format: &str| {
            let r = run(s, "swatch.library.save", json!({"format": format, "names": ["Lab Ink"]}));
            r["data"].as_str().unwrap().to_string()
        };
        let [r, g, b, _] = shown.to_rgba8(1.0);
        let css = save(&mut s, "css");
        assert!(css.contains(&format!("  --lab-ink: #{r:02x}{g:02x}{b:02x};")), "Lab values {use_lab}: {css}");
        for (format, want) in [("gpl", Color::rgb8(r, g, b)), ("vcswatches", GREEN)] {
            let lib = vectorcraft_color::palette_io::read(&save(&mut s, format), "Saved").unwrap();
            let got = lib.swatch("Lab Ink").unwrap().paint.color().unwrap();
            assert_eq!((got.model(), got.to_rgba8(1.0)), (want.model(), want.to_rgba8(1.0)), "{format}, Lab values {use_lab}");
        }
        let ase = run(&mut s, "swatch.library.save", json!({"format": "ase", "names": ["Lab Ink"]}));
        let bytes = vectorcraft_format::base64_decode(ase["dataBase64"].as_str().unwrap()).unwrap();
        let lib = vectorcraft_color::palette_io::read_bytes(&bytes, "Saved").unwrap();
        let ink = lib.swatch("Lab Ink").unwrap();
        assert!(ink.spot, "ASE, Lab values {use_lab}");
        let got = ink.paint.color().unwrap();
        let (Color::Lab { l, a, b }, Color::Lab { l: want_l, a: want_a, b: want_b }) = (got, GREEN) else {
            panic!("ASE, Lab values {use_lab}: {got:?}");
        };
        assert!([l - want_l, a - want_a, b - want_b].iter().all(|delta| delta.abs() < 0.01), "ASE, Lab values {use_lab}: {got:?}");
    }
}

/// The colors of a saved library and of CSS rules are those of their own document's profiles, also
/// right after a command in another session whose document has none.
#[test]
fn saved_libraries_and_css_rules_use_the_documents_own_profiles() {
    // The commands make each document's profiles active in the whole process.
    if !crate::tests::in_own_process("tests::labspots::saved_libraries_and_css_rules_use_the_documents_own_profiles") {
        return;
    }
    let save = |s: &mut Session| {
        let r = run(s, "swatch.library.save", json!({"format": "css", "names": ["Press"], "name": "Kit"}));
        r["data"].as_str().unwrap().to_string()
    };
    let css = |s: &mut Session| {
        let r = run(s, "css.generate", json!({}));
        r["css"].as_str().unwrap().to_string()
    };
    let [mut own, mut other] = [Some(cms::FOGRA51_CMYK), None].map(|profile| {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "Press", "color": {"c": 90, "m": 20, "y": 60, "k": 10}, "spot": true}));
        if let Some(profile) = profile {
            run(&mut s, "edit.assignProfile", json!({ "cmyk": profile }));
        }
        let rect = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}));
        run(&mut s, "paint.setFill", json!({"ids": [rect["id"]], "swatch": "Press"}));
        s
    });
    run(&mut own, "swatch.list", json!({}));
    let want_library = save(&mut own);
    let want_css = css(&mut own);
    assert!(want_css.contains("background-color:"), "{want_css}");
    run(&mut other, "swatch.list", json!({}));
    assert_eq!(save(&mut own), want_library, "library after the other session's command");
    run(&mut other, "swatch.list", json!({}));
    assert_eq!(css(&mut own), want_css, "CSS rules after the other session's command");
    run(&mut other, "swatch.list", json!({}));
    assert_ne!(save(&mut other), want_library, "the profiles show different library colors");
    assert_ne!(css(&mut other), want_css, "the profiles show different fill colors");
}

#[test]
fn colour_values_parse_lab() {
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "color": {"l": 50, "a": -20, "b": 30.5}}));
    assert_eq!(fill(&s, id).color(), Some(Color::lab(50.0, -20.0, 30.5)));
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "color": {"model": "lab", "l": 20, "a": 1, "b": 2}}));
    assert_eq!(fill(&s, id).color(), Some(Color::lab(20.0, 1.0, 2.0)));
    // Lab colours keep their model through colour operations.
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.complement", json!({}));
    assert_eq!(fill(&s, id).color(), Some(Color::lab(20.0, -1.0, -2.0))); // A Lab swatch is named by its values.
    let r = run(&mut s, "swatch.new", json!({"color": {"l": 50.4, "a": -20, "b": -0.2}}));
    assert_eq!(r["name"], "L=50 a=-20 b=0");
}

#[test]
fn spot_options_and_lab_colours_round_trip() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, id) = lab_ink();
    let saved = vectorcraft_format::save(doc(&s), false);
    assert!(!String::from_utf8_lossy(&saved).contains("spot_use_lab"), "the default isn't written");
    run(&mut s, "swatch.spotOptions", json!({"useLab": false}));
    let d = doc(&s).clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    assert!(!back.spot_use_lab);
    assert_eq!(back.swatch("Lab Ink").unwrap().paint.color(), Some(LAB));
    assert_eq!(back.node(id).unwrap().appearance.fill_paint(), d.node(id).unwrap().appearance.fill_paint());
    // Files from before the option use Lab values.
    let mut v: Value = serde_json::to_value(&d).unwrap();
    v.as_object_mut().unwrap().remove("spot_use_lab");
    assert!(serde_json::from_value::<vectorcraft_doc::Document>(v).unwrap().spot_use_lab);
}

fn pdf_bytes(s: &Session) -> Vec<u8> {
    let opts = vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    vectorcraft_pdf::export(doc(s), &opts).unwrap()
}

/// Every in-use cross-reference entry points at its object, and `startxref` at the table.
fn assert_xref_valid(pdf: &[u8]) {
    let sx = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
    let xref: usize = std::str::from_utf8(&pdf[sx + 9..]).unwrap().split_whitespace().next().unwrap().parse().unwrap();
    assert!(pdf[xref..].starts_with(b"xref\n0 "), "startxref → the table");
    // The table and trailer are ASCII.
    let mut lines = std::str::from_utf8(&pdf[xref..]).unwrap().lines().skip(1);
    let count: usize = lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    for (id, e) in lines.take(count).enumerate() {
        if e.trim_end().ends_with('n') {
            let off: usize = e[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{id} 0 obj").as_bytes()), "object {id} at {off}");
        }
    }
}

#[test]
fn lab_spots_export_with_a_lab_alternate() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, _) = lab_ink();
    // A tint gradient of the ink is a Separation shading of the same space.
    let g = NodeId(run(&mut s, "shape.rectangle", json!({"x": 50, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [g.0], "gradient": {"stops": [{"offset": 0, "swatch": "Lab Ink"}, {"offset": 1, "color": "#ffffff"}]}}),
    );
    let pdf = pdf_bytes(&s);
    let text = String::from_utf8_lossy(&pdf);
    assert!(
        text.contains("[/Separation/Lab#20Ink[/Lab<</WhitePoint[0.9642 1 0.8252]/Range[-128 127 -128 127]>>]<</FunctionType 2/Domain[0 1]/Range[0 100 -128 127 -128 127]/C0[100 0 0]/C1[55 60 40]/N 1>>]"),
        "a Lab alternate running from paper white to the Lab values"
    );
    assert!(!text.contains("/Separation/Lab#20Ink/DeviceCMYK"));
    assert!(text.contains("/ShadingType 2"), "the gradient is still a shading");
    assert_xref_valid(&pdf);
    // The file reads back: the 40 % tint shows as that tint of the Lab colour.
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    let mut fills = vec![];
    back.visit_paints(&mut |p| fills.extend(p.color()));
    let want = LAB.tinted(0.4).to_rgba8(1.0);
    // test-lint: allow all-unguarded `to_rgba8` gives a `[u8; 4]`, never empty
    assert!(fills.iter().any(|c| c.to_rgba8(1.0).iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3)), "{fills:?} has {want:?}");
    // CMYK values: a DeviceCMYK alternate, as for process-defined spots.
    run(&mut s, "swatch.spotOptions", json!({"useLab": false}));
    let pdf = pdf_bytes(&s);
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Separation/Lab#20Ink/DeviceCMYK") && !text.contains("/Lab<<"));
    assert_xref_valid(&pdf);
}

/// An image of a gradient of the ink alone (a dithered fill) has the Lab alternate its flat fills and
/// its shadings have.
#[test]
fn lab_spots_in_gradient_images_keep_the_lab_alternate() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, id) = lab_ink();
    let stops = json!([{"offset": 0, "swatch": "Lab Ink"}, {"offset": 1, "color": "#ffffff"}]);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"stops": stops, "dither": true}}));
    let pdf = pdf_bytes(&s);
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Subtype/Image"), "an image");
    assert!(text.contains("[/DeviceN[/Lab#20Ink][/Lab<</WhitePoint[0.9642 1 0.8252]"), "a Lab alternate");
    assert!(!text.contains("/DeviceN[/Lab#20Ink]/DeviceCMYK") && text.contains("/C0[100 0 0]/C1[55 60 40]/N 1>>"), "the function to it");
    assert_xref_valid(&pdf);
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    assert_eq!(back.swatch("Lab Ink").and_then(|s| s.paint.color()), Some(LAB), "the ink reads back as Lab");
    // The same where a profile tags CMYK colors, beside a flat fill of the ink; a title that looks
    // like the space stays as it is.
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 10, "width": 30, "height": 30}));
    run(&mut s, "paint.setFill", json!({"swatch": "Lab Ink", "tint": 40}));
    let title = "[/DeviceN[/Lab#20Ink]/DeviceCMYK 1 0 R]";
    let mut opts = vectorcraft_pdf::PdfOptions { created: Some(0), title: Some(title.into()), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    opts.settings.output.profiles = Some(vectorcraft_pdf::ProfileInclusion::All);
    let pdf = vectorcraft_pdf::export(doc(&s), &opts).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains(title), "the title");
    assert!(text.contains("0.4 scn"), "the flat fill at 40% of the ink");
    for space in ["[/DeviceN[/Lab#20Ink]", "[/Separation/Lab#20Ink"] {
        let alternates: Vec<&str> = text.split(space).skip(1).filter(|t| !t.starts_with("/DeviceCMYK 1 0 R]")).collect();
        assert!(!alternates.is_empty(), "{space}");
        assert!(alternates.iter().all(|t| t.starts_with("[/Lab<<")), "{space}: a Lab alternate");
    }
    assert_xref_valid(&pdf);
    run(&mut s, "swatch.spotOptions", json!({"useLab": false}));
    assert!(String::from_utf8_lossy(&pdf_bytes(&s)).contains("/DeviceN[/Lab#20Ink]/DeviceCMYK"), "CMYK values: a CMYK alternate");
}

#[test]
fn lab_spots_in_device_n_gradients_keep_one_alternate() {
    let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, _) = lab_ink();
    let g = NodeId(run(&mut s, "shape.rectangle", json!({"x": 50, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [g.0], "gradient": {"stops": [{"offset": 0, "swatch": "Lab Ink"}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0.6, "k": 0}}]}}),
    );
    let pdf = pdf_bytes(&s);
    let text = String::from_utf8_lossy(&pdf);
    // One Separation space for the ink, with the Lab alternate: the flat fill paints in it, and the
    // gradient's DeviceN space names it as the ink's colorant.
    assert_eq!(text.matches("[/Separation/Lab#20Ink").count(), 1, "one Separation space for the ink");
    assert!(!text.contains("/Separation/Lab#20Ink/DeviceCMYK"), "no CMYK Separation space for the ink");
    let at = text.find("[/Separation/Lab#20Ink[/Lab<<").expect("the ink's Lab Separation space");
    let obj = text[..at].trim_end().strip_suffix("obj").and_then(|h| h.trim_end().rsplit('\n').next()).expect("the space's object header");
    let id = obj.split_whitespace().next().expect("the space's object number");
    assert!(text.contains("/DeviceN[/Yellow/Lab#20Ink]"), "a DeviceN shading of Yellow and the ink");
    assert!(text.contains(&format!("/Colorants<</Lab#20Ink {id} 0 R>>")), "the DeviceN space's colorant is the ink's Lab Separation space");
    assert_xref_valid(&pdf);
}
