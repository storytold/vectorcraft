//! Tints of global and spot colours: applying a swatch at a tint, tints following swatch edits,
//! tint swatches, spot tints on their plate and in PDF, Adjust Color Balance's Global mode.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_render::proof;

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

/// A selected rectangle.
fn rect(s: &mut Session) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(s, "select.set", json!({"ids": [id.0]}));
    id
}

fn fill(s: &Session, id: NodeId) -> Paint {
    doc(s).node(id).unwrap().appearance.fill_paint()
}

const MAGENTA: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.2 };

/// A document with a spot swatch "Ink" (magenta + 20 % black) and a global process "Brand".
fn inks() -> Session {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": MAGENTA, "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Brand", "color": "#3366cc", "global": true}));
    s
}

fn linked(color: Color, name: &str, tint: f32) -> Paint {
    Paint::Solid { color, swatch: Some(name.into()), tint }
}

#[test]
fn a_swatch_applies_at_a_tint_and_the_tint_follows_swatch_edits() {
    let mut s = inks();
    let a = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Brand", "tint": 40}));
    let brand = Color::from_hex("#3366cc").unwrap();
    assert_eq!(fill(&s, a), linked(brand.tinted(0.4), "Brand", 0.4));
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#cc3300"}));
    assert_eq!(r["relinked"], 1);
    let red = Color::from_hex("#cc3300").unwrap();
    assert_eq!(fill(&s, a), linked(red.tinted(0.4), "Brand", 0.4), "the 40% tint follows the edit");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // Renaming keeps the tint; deleting unlinks it and the art keeps its colour.
    run(&mut s, "swatch.edit", json!({"name": "Brand", "newName": "Logo"}));
    assert_eq!(fill(&s, a), linked(red.tinted(0.4), "Logo", 0.4));
    run(&mut s, "swatch.delete", json!({"name": "Logo"}));
    assert_eq!(fill(&s, a), Paint::solid(red.tinted(0.4)), "unlinked: tint 100% of its own colour");
    // The proxies report the tint; process colours have none.
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 25}));
    assert_eq!(run(&mut s, "paint.proxies", json!({}))["fill"]["tint"], json!(0.25));
    assert!(s.execute("paint.setFill", &json!({"swatch": "Black", "tint": 50})).unwrap_err().to_string().contains("process"));
    assert!(s.execute("paint.setFill", &json!({"color": "#ff0000", "tint": 50})).is_err(), "a tint needs a swatch");
}

/// Each command that takes a paint for a fill, a stroke or a part refuses a tint without a swatch, and
/// changes nothing. It takes the tint of a swatch. A saved step paints without the stray tint.
#[test]
fn commands_that_take_a_paint_refuse_a_tint_without_a_swatch() {
    let mut s = inks();
    let square = rect(&mut s);
    let parts = [rect(&mut s).0, rect(&mut s).0];
    let instance = run(&mut s, "symbol.new", json!({"name": "Pair", "ids": parts, "type": "dynamic"}))["id"].clone();
    let commands = [
        ("appearance.setItem", json!({"ids": [square.0], "index": 0}), None),
        ("symbol.instance.setAppearance", json!({"id": instance, "path": [0]}), Some("fill")),
        ("symbol.instance.setAppearance", json!({"id": instance, "path": [0]}), Some("stroke")),
        ("shapeBuilder.copyRegion", json!({"ids": [square.0], "point": [20, 20]}), Some("fill")),
        ("shapeBuilder.copyRegion", json!({"ids": [square.0], "point": [20, 20]}), Some("stroke")),
        ("shapeBuilder.merge", json!({"ids": [square.0], "points": [[20, 20]]}), Some("fill")),
    ];
    let given = |target: &Value, part: Option<&str>, paint: Value| {
        let mut p = target.clone();
        match part {
            Some(part) => p[part] = paint,
            None => p.as_object_mut().unwrap().extend(paint.as_object().unwrap().clone()),
        }
        p
    };
    let undo_len = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = (doc(&s).clone(), undo_len(&s));
    for (cmd, target, part) in &commands {
        for paint in [json!({"color": "#ff0000", "tint": 50}), json!({"tint": 50})] {
            let p = given(target, *part, paint);
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains("`tint` goes with"), "{cmd} {p}: {e}");
            assert!((doc(&s).clone(), undo_len(&s)) == before, "{cmd} {p} changed something");
        }
    }
    let half_ink = |s: &Session| {
        let mut painted = 0;
        doc(s).visit_paints(&mut |p| painted += usize::from(*p == linked(MAGENTA.tinted(0.5), "Ink", 0.5)));
        painted
    };
    for (cmd, target, part) in &commands {
        assert_eq!(half_ink(&s), 0, "before {cmd}");
        run(&mut s, cmd, given(target, *part, json!({"swatch": "Ink", "tint": 50})));
        assert!(half_ink(&s) > 0, "{cmd} {part:?} paints with half the ink");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    for (color, tint) in [("#ff0000", json!(50)), ("#00ff00", json!("50"))] {
        s.replay("appearance.setItem", &json!({"ids": [square.0], "index": 0, "color": color, "tint": tint})).unwrap();
        assert_eq!(fill(&s, square), Paint::solid(Color::from_hex(color).unwrap()));
    }
}

#[test]
fn new_swatch_saves_a_tint_swatch_linked_to_its_base() {
    let mut s = inks();
    let a = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 40}));
    let r = run(&mut s, "swatch.new", json!({}));
    assert_eq!(r["name"], "Ink 40%");
    let w = doc(&s).swatch("Ink 40%").unwrap();
    assert_eq!((w.tint_of(), w.global, w.spot), (Some(("Ink", 0.4)), false, false), "its kind is its base's");
    let listed = run(&mut s, "swatch.list", json!({}));
    let row = listed["swatches"].as_array().unwrap().iter().find(|w| w["name"] == "Ink 40%").unwrap().clone();
    assert_eq!((row["tintOf"].clone(), row["tint"].clone()), (json!("Ink"), json!(40.0)));
    // `tint` alone: that tint of the fill's swatch.
    assert_eq!(run(&mut s, "swatch.new", json!({"tint": 70}))["name"], "Ink 70%");
    assert_eq!(run(&mut s, "swatch.new", json!({"swatch": "Brand", "tint": 10}))["name"], "Brand 10%");
    // Applying a tint swatch links to the base at that tint.
    let b = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Ink 70%"}));
    assert_eq!(fill(&s, b), linked(MAGENTA.tinted(0.7), "Ink", 0.7));
    // Editing the base recolours the tint swatch and the art; the tint swatch only takes a name.
    run(&mut s, "swatch.edit", json!({"name": "Ink", "color": {"c": 1, "m": 0, "y": 0, "k": 0}}));
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    assert_eq!(doc(&s).swatch("Ink 70%").unwrap().paint, linked(cyan.tinted(0.7), "Ink", 0.7));
    assert_eq!(fill(&s, a), linked(cyan.tinted(0.4), "Ink", 0.4));
    assert!(s.execute("swatch.edit", &json!({"name": "Ink 70%", "color": "#ff0000"})).is_err());
    run(&mut s, "swatch.edit", json!({"name": "Ink 70%", "newName": "Pale Ink"}));
    // A tint swatch is used where its tint of its base is.
    let unused = run(&mut s, "swatch.unused", json!({}));
    let names: Vec<&str> = unused["names"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(!names.contains(&"Pale Ink") && !names.contains(&"Ink 40%") && names.contains(&"Brand 10%"), "{names:?}");
    // A tint asked for in another mode, or as a global colour, is a process copy.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let r = run(&mut s, "swatch.new", json!({"global": true}));
    assert!(doc(&s).swatch(r["name"].as_str().unwrap()).unwrap().tint_of().is_none());
}

#[test]
fn spot_tints_print_their_percentage_of_the_plate() {
    let mut s = inks();
    rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 40}));
    let d = doc(&s);
    let c = vectorcraft_color::cms::active();
    let Paint::Solid { color, .. } = fill(&s, s.doc().unwrap().selection.objects[0]) else { panic!() };
    let ink = proof::inks(d, &c, &color, Some(("Ink", 0.4)), proof::Intent::RelativeColorimetric);
    assert_eq!((ink.cmyk, ink.spot), ([0.0; 4], Some(("Ink".to_string(), 0.4))));
    // A process colour linked to a global swatch separates into process inks.
    assert!(proof::inks(d, &c, &color, Some(("Brand", 0.4)), proof::Intent::RelativeColorimetric).spot.is_none());
    // PDF: the Separation value is the tint (102 / 255 = 0.4).
    let bytes = vectorcraft_pdf::export(d, &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() }).unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/Separation/Ink/DeviceCMYK"), "a spot tint is a Separation");
    assert!(pdf.contains("cs 0.4 scn"), "the tint is the Separation value");
}

/// Extrude & Bevel (Classic) with Preserve Spot Colors keeps a spot fill's plate in PDF: the faces
/// are tints of the Separation, and with the option off they are process colors.
#[test]
fn classic_3d_preserve_spot_colors_keeps_the_spot_plate_in_pdf() {
    let pdf = |preserve: bool| {
        let mut s = inks();
        rect(&mut s);
        run(&mut s, "paint.setFill", json!({"swatch": "Ink"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let params = json!({"preserveSpotColors": preserve, "highlightIntensity": 100, "highlightSize": 100, "lightHeight": 60});
        run(&mut s, "effect.apply", json!({"effect": "threeD.classicExtrude", "params": params}));
        let bytes =
            vectorcraft_pdf::export(doc(&s), &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() })
                .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // The Separation values the page sets ("/CS1 cs 0.6 scn").
    let tints = |pdf: &str| -> std::collections::BTreeSet<String> {
        pdf.split(" scn").filter_map(|s| s.rsplit("cs ").next().filter(|t| t.parse::<f32>().is_ok()).map(str::to_string)).collect()
    };
    let kept = pdf(true);
    assert!(kept.contains("/Separation/Ink/DeviceCMYK"), "the faces print on the Ink plate");
    assert!(tints(&kept).len() > 1, "the highlight prints lighter tints of the ink: {:?}", tints(&kept));
    assert!(kept.contains("/Multiply"), "the shading is black multiplied over the ink");
    // Off, only a face left unshaded keeps the swatch, at its full tint.
    assert!(tints(&pdf(false)).len() <= 1, "without the option shaded faces are process mixes");
}

#[test]
fn global_mode_shifts_tints_of_linked_colours_only() {
    let mut s = inks();
    let a = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 50}));
    run(&mut s, "paint.setStroke", json!({"color": "#808080"}));
    let b = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Brand"}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "edit.colors.adjustBalance", json!({"tint": -30}));
    assert_eq!(r["changed"], 2, "two linked fills; the grey stroke isn't global");
    let tint_of = |p: Paint| match p {
        Paint::Solid { color, swatch, tint } => (color, swatch, tint),
        _ => panic!("{p:?}"),
    };
    let (color, swatch, tint) = tint_of(fill(&s, a));
    assert!((tint - 0.2).abs() < 1e-6 && swatch.as_deref() == Some("Ink") && color == MAGENTA.tinted(tint), "{tint}");
    let brand = Color::from_hex("#3366cc").unwrap();
    let (color, swatch, tint) = tint_of(fill(&s, b));
    assert!((tint - 0.7).abs() < 1e-6 && swatch.as_deref() == Some("Brand") && color == brand.tinted(tint), "{tint}");
    assert_eq!(doc(&s).node(a).unwrap().appearance.stroke_paint(), Paint::solid(Color::from_hex("#808080").unwrap()));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // Clamped at 100%; nothing left to change leaves the document alone.
    let r = run(&mut s, "edit.colors.adjustBalance", json!({"mode": "global", "tint": 100}));
    assert_eq!(r["changed"], 2);
    assert_eq!(fill(&s, a), linked(MAGENTA, "Ink", 1.0));
    let r = run(&mut s, "edit.colors.adjustBalance", json!({"mode": "global", "tint": 10}));
    assert_eq!(r["changed"], 0);
}

/// Every command that paints with a swatch refuses a tint outside 0 to 100, without changing the
/// document or recording an undo step, and takes both ends of the range.
#[test]
fn a_tint_outside_0_to_100_is_refused_by_every_command_that_takes_one() {
    let mut s = inks();
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Ab"}))["id"].clone();
    rect(&mut s);
    run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 1}));
    let mesh = s.doc().unwrap().selection.objects[0].0;
    rect(&mut s);
    let stops = |tint: f64| json!([{"offset": 0, "swatch": "Ink", "tint": tint}, {"offset": 1, "color": "#ffffff"}]);
    let calls = |tint: f64| -> [(&str, Value); _] {
        [
            ("paint.setFill", json!({"swatch": "Ink", "tint": tint})),
            ("paint.setStroke", json!({"swatch": "Ink", "tint": tint})),
            ("paint.setFill", json!({"gradient": {"stops": stops(tint)}})),
            ("paint.editGradient", json!({"stops": stops(tint)})),
            ("appearance.setItem", json!({"index": 0, "swatch": "Ink", "tint": tint})),
            ("swatch.new", json!({"swatch": "Ink", "tint": tint})),
            ("swatch.new", json!({"colors": [{"swatch": "Ink", "tint": tint}]})),
            ("text.setRangeStyle", json!({"id": text, "fill": {"swatch": "Ink", "tint": tint}})),
            ("object.mesh.setPointColor", json!({"id": mesh, "index": 0, "swatch": "Ink", "tint": tint})),
        ]
    };
    let recolor = |tint: f64| ("recolor.apply", json!({"map": [{"from": "#ffffff", "to": "#ff0000", "tint": tint}]}));
    for tint in [-1.0, 100.5, 1e300] {
        for (command, p) in calls(tint).into_iter().chain([recolor(tint)]) {
            let before = doc(&s).clone();
            let undo = s.doc().unwrap().history.undo.len();
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains("`tint` must be from 0 to 100"), "{command} {p}: {error}");
            assert!(*doc(&s) == before, "{command} {p}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{command} {p}");
        }
    }
    for tint in [0.0, 100.0] {
        for (command, p) in calls(tint) {
            run(&mut s, command, p);
        }
    }
}

/// A saved step recorded with a tint outside the range plays with the nearest end of it.
#[test]
fn a_saved_step_with_a_tint_outside_the_range_still_plays() {
    let mut s = inks();
    let a = rect(&mut s);
    for (tint, want) in [(140, 1.0), (-5, 0.0)] {
        s.replay("paint.setFill", &json!({"swatch": "Ink", "tint": tint})).unwrap();
        assert_eq!(fill(&s, a), linked(MAGENTA.tinted(want), "Ink", want), "{tint}");
    }
}

/// A tint swatch whose base swatch is not in the document has no tint to change: a tint given for it is
/// refused, and without one it paints with the color it keeps.
#[test]
fn a_tint_of_a_tint_swatch_without_its_base_is_refused() {
    let mut s = inks();
    let a = rect(&mut s);
    run(&mut s, "swatch.new", json!({"swatch": "Ink", "tint": 40}));
    s.edit("Test", |d, _| {
        d.swatches.retain(|w| w.name != "Ink");
        Ok(())
    })
    .unwrap();
    let kept = doc(&s).swatch("Ink 40%").unwrap().paint.clone();
    let before = doc(&s).clone();
    for command in ["paint.setFill", "paint.setStroke", "swatch.new"] {
        let error = s.execute(command, &json!({"swatch": "Ink 40%", "tint": 20})).unwrap_err().to_string();
        assert!(error.contains("`Ink 40%`") && error.contains("`Ink`"), "{command}: {error}");
        assert!(*doc(&s) == before, "{command}");
    }
    run(&mut s, "paint.setFill", json!({"swatch": "Ink 40%"}));
    assert_eq!(fill(&s, a), kept);
    // A step saved when the tint was dropped plays as it did then.
    run(&mut s, "paint.setFill", json!({"color": "#000000"}));
    s.replay("paint.setFill", &json!({"swatch": "Ink 40%", "tint": 20})).unwrap();
    assert_eq!(fill(&s, a), kept);
}

#[test]
fn tints_round_trip_through_the_native_format() {
    let mut s = inks();
    rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 35}));
    run(&mut s, "swatch.new", json!({}));
    let d = doc(&s).clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(back.node(id).unwrap().appearance.fill_paint(), fill(&s, id));
    assert_eq!(back.swatch("Ink 35%"), d.swatch("Ink 35%"));
}

#[test]
fn converting_the_document_colour_mode_keeps_tints_exact() {
    let mut s = inks();
    let a = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Brand", "tint": 30}));
    run(&mut s, "object.convertDocumentColorMode", json!({"mode": "cmyk"}));
    let base = doc(&s).global_color("Brand").unwrap();
    assert!(matches!(base, Color::Cmyk { .. }));
    assert_eq!(fill(&s, a), linked(base.tinted(0.3), "Brand", 0.3), "30 % of the converted swatch's inks");
}
