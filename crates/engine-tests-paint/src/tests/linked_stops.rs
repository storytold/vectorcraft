//! Gradient swatches and gradient stops linked to global and spot swatches: the recorded links,
//! stops following swatch edits, spot stops on their plate and as Separation and DeviceN shadings in PDF.

use serde_json::{Value, json};
use vectorcraft_color::{Color, GradientPaint, GradientStop, Paint};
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

const INK: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };

/// A document with spot swatch "Ink" and a selected rectangle.
fn setup() -> (Session, NodeId) {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": INK, "spot": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    (s, id)
}

fn gradient(s: &Session, id: NodeId) -> GradientPaint {
    match doc(s).node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => *g,
        p => panic!("not a gradient: {p:?}"),
    }
}

/// Ink at `tint` % → white.
fn ink_to_white(tint: f64) -> Value {
    json!({"stops": [{"offset": 0, "swatch": "Ink", "tint": tint}, {"offset": 1, "color": "#ffffff"}]})
}

#[test]
fn applying_a_gradient_swatch_records_the_link_until_the_stops_change() {
    let (mut s, id) = setup();
    run(&mut s, "paint.setFill", json!({"swatch": "Sunset"}));
    assert_eq!(gradient(&s, id).swatch.as_deref(), Some("Sunset"));
    let used = run(&mut s, "swatch.unused", json!({}));
    assert!(!used["names"].as_array().unwrap().contains(&json!("Sunset")));
    run(&mut s, "paint.editGradient", json!({"angle": 45}));
    assert_eq!(gradient(&s, id).swatch.as_deref(), Some("Sunset"), "moving the vector keeps it");
    run(&mut s, "paint.editGradient", ink_to_white(100.0));
    assert_eq!(gradient(&s, id).swatch, None, "new stops are another gradient");
}

#[test]
fn stops_link_to_swatches_and_follow_their_edits() {
    let (mut s, id) = setup();
    run(&mut s, "paint.editGradient", ink_to_white(50.0));
    let st = gradient(&s, id).gradient.stops[0].clone();
    assert_eq!((st.swatch.as_deref(), st.tint, st.color), (Some("Ink"), 0.5, INK.tinted(0.5)), "the colour comes from the swatch");
    assert_eq!(gradient(&s, id).gradient.stops[1].swatch, None);
    // A tint swatch links the stop to its base at its tint; a process swatch just gives its colour.
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 40}));
    run(&mut s, "swatch.new", json!({}));
    run(&mut s, "paint.setFill", json!({"gradient": {"stops": [{"offset": 0, "swatch": "Ink 40%"}, {"offset": 1, "swatch": "Black"}]}}));
    let stops = gradient(&s, id).gradient.stops;
    assert_eq!((stops[0].swatch.as_deref(), stops[0].tint), (Some("Ink"), 0.4));
    assert_eq!((stops[1].swatch.as_deref(), stops[1].tint), (None, 1.0));
    assert!(s.execute("paint.editGradient", &json!({"stops": [{"offset": 0, "swatch": "Nope"}, {"offset": 1, "color": "#fff"}]})).is_err());
    // Editing the swatch recolours the stops (and the tint swatch) as one undo step.
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "swatch.edit", json!({"name": "Ink", "color": {"c": 1, "m": 0, "y": 0, "k": 0}}));
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    assert_eq!(gradient(&s, id).gradient.stops[0].color, cyan.tinted(0.4));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // Global mode of Adjust Color Balance shifts stop tints too.
    run(&mut s, "edit.colors.adjustBalance", json!({"tint": 60}));
    assert_eq!(gradient(&s, id).gradient.stops[0].color, cyan);
    // Recolouring a stop unlinks it; deleting the swatch unlinks the rest, which keep their colour.
    run(&mut s, "paint.editGradient", ink_to_white(25.0));
    run(&mut s, "swatch.delete", json!({"name": "Ink"}));
    let st = gradient(&s, id).gradient.stops[0].clone();
    assert_eq!((st.swatch, st.tint, st.color), (None, 1.0, cyan.tinted(0.25)));
}

#[test]
fn gradient_swatches_keep_their_stop_links_and_follow_edits() {
    let (mut s, id) = setup();
    run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": ink_to_white(100.0)}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "swatch.edit", json!({"name": "Ink", "color": {"c": 0, "m": 0, "y": 1, "k": 0}}));
    let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let Paint::Gradient(sw) = doc(&s).swatch("Glow").unwrap().paint.clone() else { panic!() };
    assert_eq!(sw.gradient.stops[0].color, yellow, "the gradient swatch's stop follows");
    let g = gradient(&s, id);
    assert_eq!((g.gradient.stops[0].color, g.swatch.as_deref()), (yellow, Some("Glow")), "so does the art, still linked to its swatch");
    assert_eq!(g.gradient, sw.gradient);
}

/// Existing imported mixed-ink display colors survive stop geometry/opacity edits, but a new color is resolved normally.
#[test]
fn editing_a_gradient_swatch_preserves_unchanged_mixed_ink_display_colors() {
    let (mut s, _) = setup();
    run(&mut s, "swatch.new", json!({"name": "Mixed", "gradient": ink_to_white(40.0)}));
    let mixed = Color::cmyk(0.3, 0.4, 0.0, 0.0);
    let second = Color::cmyk(0.1, 0.4, 0.0, 0.0);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Paint::Gradient(g) = &mut d.swatch_mut("Mixed").unwrap().paint else { panic!("gradient swatch") };
    g.gradient.stops[0].color = mixed;
    // Imported fractional tints can change bits after the documented percent serialization.
    g.gradient.stops[0].tint = 0.007;
    assert_ne!((f64::from(g.gradient.stops[0].tint * 100.0) / 100.0) as f32, g.gradient.stops[0].tint);
    g.gradient.stops[0].plates = Some([0.3, 0.0, 0.0, 0.0]);
    let mut other = g.gradient.stops[0].clone();
    other.color = second;
    // Identical ink metadata can have distinct imported display colors. Reordering must keep each supplied color.
    other.plates = g.gradient.stops[0].plates;
    other.offset = 0.5;
    g.gradient.stops.insert(1, other);
    let mut draft = g.as_ref().clone();
    draft.gradient.stops[0].offset = 0.75;
    draft.gradient.stops[0].opacity = 0.4;
    let mut params = vectorcraft_tools::params::gradient_params(&draft);
    // Invalid source indices are absent for matching purposes.
    params["stops"][0]["sourceStop"] = json!(999);
    params["stops"][1]["sourceStop"] = json!(null);
    // Another valid stop only names its swatch: that should not affect the two explicit mixed colors.
    params["stops"][2].as_object_mut().unwrap().remove("color");
    params["stops"][2]["swatch"] = json!("White");
    run(&mut s, "swatch.edit", json!({"name": "Mixed", "paint": {"gradient": params, "keepModel": true}}));
    let Paint::Gradient(edited) = &doc(&s).swatch("Mixed").unwrap().paint else { panic!("gradient swatch") };
    assert_eq!((edited.gradient.stops[0].color, edited.gradient.stops[0].plates), (second, Some([0.3, 0.0, 0.0, 0.0])));
    assert_eq!(
        (edited.gradient.stops[1].color, edited.gradient.stops[1].plates, edited.gradient.stops[1].opacity),
        (mixed, Some([0.3, 0.0, 0.0, 0.0]), 0.4)
    );
    assert_eq!(edited.gradient.stops[1].swatch.as_deref(), Some("Ink"));
    // The spot tint changes, while the independent cyan plate stays at its original amount.
    let mut tint_draft = edited.as_ref().clone();
    tint_draft.gradient.stops[0].tint = 0.6;
    let mixed_at_new_tint = Color::cmyk(0.3, 0.6, 0.0, 0.0);
    tint_draft.gradient.stops[0].color = mixed_at_new_tint;
    run(
        &mut s,
        "swatch.edit",
        json!({"name": "Mixed", "paint": {"gradient": vectorcraft_tools::params::gradient_params(&tint_draft), "keepModel": true}}),
    );
    let Paint::Gradient(tinted) = &doc(&s).swatch("Mixed").unwrap().paint else { panic!("gradient swatch") };
    let stop = &tinted.gradient.stops[0];
    assert_eq!((stop.color, stop.tint, stop.plates), (mixed_at_new_tint, 0.6, Some([0.3, 0.0, 0.0, 0.0])));
    assert_eq!(tinted.gradient.stops[1].color, mixed);
    let mut reused = tinted.as_ref().clone();
    reused.gradient.stops[1].tint = 0.6;
    run(
        &mut s,
        "swatch.edit",
        json!({"name": "Mixed", "paint": {"gradient": vectorcraft_tools::params::gradient_params(&reused), "keepModel": true}}),
    );
    let Paint::Gradient(reused) = &doc(&s).swatch("Mixed").unwrap().paint else { panic!("gradient swatch") };
    assert_eq!(reused.gradient.stops[0].color, mixed_at_new_tint);
    assert_eq!(reused.gradient.stops[1].color, mixed_at_new_tint);
    // Two imported stops can share their display color at different tints. Keep the old
    // occurrence at its own offset and recompute the stop that changes to its tint.
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Paint::Gradient(g) = &mut d.swatch_mut("Mixed").unwrap().paint else { panic!("gradient swatch") };
    g.gradient.stops[0].tint = 0.4;
    g.gradient.stops[0].color = mixed;
    g.gradient.stops[1].color = mixed;
    let mut same_color = g.as_ref().clone();
    same_color.gradient.stops[0].tint = 0.6;
    run(
        &mut s,
        "swatch.edit",
        json!({"name": "Mixed", "paint": {"gradient": vectorcraft_tools::params::gradient_params(&same_color), "keepModel": true}}),
    );
    let Paint::Gradient(reused) = &doc(&s).swatch("Mixed").unwrap().paint else { panic!("gradient swatch") };
    assert_eq!(reused.gradient.stops[0].color, mixed_at_new_tint);
    assert_eq!(reused.gradient.stops[1].color, mixed);
    let mut changed = reused.as_ref().clone();
    // A different explicit color with the same ink metadata is not one of the preserved imported colors.
    changed.gradient.stops[0].color = Color::cmyk(0.8, 0.4, 0.0, 0.0);
    changed.gradient.stops[1].set_color(Color::rgb8(10, 20, 30), None);
    run(
        &mut s,
        "swatch.edit",
        json!({"name": "Mixed", "paint": {"gradient": vectorcraft_tools::params::gradient_params(&changed), "keepModel": true}}),
    );
    let Paint::Gradient(recolored) = &doc(&s).swatch("Mixed").unwrap().paint else { panic!("gradient swatch") };
    assert_eq!(recolored.gradient.stops[1].color, Color::rgb8(10, 20, 30));
    assert_eq!(recolored.gradient.stops[1].swatch, None);
    assert_eq!(recolored.gradient.stops[1].plates, None);
    assert_eq!(recolored.gradient.stops[0].color, INK.tinted(recolored.gradient.stops[0].tint), "a new explicit color resolves normally");
    assert_eq!(recolored.gradient.stops[0].plates, Some([0.3, 0.0, 0.0, 0.0]));
}

#[test]
fn a_copied_mixed_ink_stop_preserves_the_imported_color() {
    for relocate_original in [false, true] {
        let (mut s, _) = setup();
        run(&mut s, "swatch.new", json!({"name": "Mixed Copy", "gradient": ink_to_white(40.0)}));
        let imported = Color::cmyk(0.3, 0.1, 0.0, 0.0);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Paint::Gradient(g) = &mut d.swatch_mut("Mixed Copy").unwrap().paint else { panic!("gradient swatch") };
        g.gradient.stops[0].color = imported;
        g.gradient.stops[0].plates = Some([0.3, 0.0, 0.0, 0.0]);
        let mut draft = g.as_ref().clone();
        let mut copy = draft.gradient.stops[0].clone();
        copy.offset = 0.5;
        let copy_index = if relocate_original {
            draft.gradient.stops[0].offset = 0.75;
            draft.gradient.stops.insert(0, copy);
            0
        } else {
            draft.gradient.stops.insert(1, copy);
            1
        };
        let mut params = vectorcraft_tools::params::gradient_params(&draft);
        params["stops"][copy_index]["sourceStop"] = json!(0);
        run(&mut s, "swatch.edit", json!({"name": "Mixed Copy", "paint": {"gradient": params, "keepModel": true}}));
        let Paint::Gradient(edited) = &doc(&s).swatch("Mixed Copy").unwrap().paint else { panic!("gradient swatch") };
        for stop in &edited.gradient.stops[..2] {
            assert_eq!((stop.color, stop.plates), (imported, Some([0.3, 0.0, 0.0, 0.0])));
        }
    }
}

#[test]
fn a_sourced_tint_change_does_not_take_another_stops_imported_color() {
    let (mut s, _) = setup();
    run(&mut s, "swatch.new", json!({"name": "Mixed Source", "gradient": ink_to_white(40.0)}));
    let imported = Color::cmyk(0.3, 0.4, 0.0, 0.0);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Paint::Gradient(g) = &mut d.swatch_mut("Mixed Source").unwrap().paint else { panic!("gradient swatch") };
    g.gradient.stops[0].color = imported;
    g.gradient.stops[0].plates = Some([0.3, 0.0, 0.0, 0.0]);
    let mut other = g.gradient.stops[0].clone();
    other.offset = 0.5;
    other.tint = 0.6;
    g.gradient.stops.insert(1, other);
    let mut draft = g.as_ref().clone();
    draft.gradient.stops[0].offset = 0.75;
    draft.gradient.stops[0].tint = 0.6;
    draft.gradient.stops[1].offset = 0.0;
    draft.gradient.stops.swap(0, 1);
    let mut params = vectorcraft_tools::params::gradient_params(&draft);
    params["stops"][0]["sourceStop"] = json!(1);
    params["stops"][1]["sourceStop"] = json!(0);
    run(&mut s, "swatch.edit", json!({"name": "Mixed Source", "paint": {"gradient": params, "keepModel": true}}));
    let Paint::Gradient(edited) = &doc(&s).swatch("Mixed Source").unwrap().paint else { panic!("gradient swatch") };
    assert_eq!(edited.gradient.stops[0].color, imported);
    assert_eq!(edited.gradient.stops[1].color, Color::cmyk(0.3, 0.6, 0.0, 0.0));
}

#[test]
fn spot_stops_separate_on_their_plate() {
    let (mut s, id) = setup();
    run(&mut s, "paint.editGradient", ink_to_white(60.0));
    let mut node = doc(&s).node(id).unwrap().clone();
    let mut links = vec![];
    proof::map_node_colors(&mut node, &mut |c, link| {
        links.push(link.map(|(n, t)| (n.to_string(), t)));
        *c
    });
    assert!(links.contains(&Some(("Ink".to_string(), 0.6))), "{links:?}");
    let c = vectorcraft_color::cms::active();
    let st = gradient(&s, id).gradient.stops[0].clone();
    let ink = proof::inks(doc(&s), &c, &st.color, Some(("Ink", st.tint)), proof::Intent::RelativeColorimetric);
    assert_eq!((ink.cmyk, ink.spot), ([0.0; 4], Some(("Ink".to_string(), 0.6))));
}

fn pdf_of(s: &Session) -> (String, Vec<String>) {
    let opts = vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    let r = vectorcraft_pdf::export_with_report(doc(s), &opts).unwrap();
    (String::from_utf8_lossy(&r.bytes).into_owned(), r.warnings)
}

#[test]
fn spot_gradients_export_as_separation_shadings() {
    let (mut s, _) = setup();
    run(&mut s, "paint.editGradient", ink_to_white(80.0));
    let (pdf, _) = pdf_of(&s);
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Separation/Ink/DeviceCMYK"), "an Ink → paper gradient is a Separation shading");
    // Its function runs over the tints: 80 % (204 / 255) to 0 %.
    assert!(pdf.contains("/C0[0.8]/C1[0]"), "the shading's tints");
    // An off-center midpoint adds a stop there at the mean tint, still in the one spot ink.
    run(
        &mut s,
        "paint.editGradient",
        json!({"stops": [{"offset": 0, "swatch": "Ink", "tint": 80, "midpoint": 0.3}, {"offset": 1, "color": "#ffffff"}]}),
    );
    let (pdf, _) = pdf_of(&s);
    assert!(pdf.contains("/Separation/Ink/DeviceCMYK") && !pdf.contains("/DeviceN"), "still one spot ink");
    let functions: Vec<_> = pdf.match_indices("/C0[").filter_map(|(i, _)| pdf.get(i..i + 24)).collect();
    assert!(pdf.contains("/C0[0.8]/C1[0.4]") && pdf.contains("/C0[0.4]/C1[0]"), "the tints through the midpoint: {functions:?}");
    let bounds: Vec<_> = pdf.match_indices("/Bounds").filter_map(|(i, _)| pdf.get(i..i + 16)).collect();
    assert!(pdf.contains("/Bounds[0.3]"), "the midpoint stop sits at 30 %: {bounds:?}");
    // Mixing the spot ink with an RGB color writes that color in process inks, with a warning.
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#00ff00"}]}));
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Ink]/DeviceCMYK"), "a DeviceN shading with Ink");
    assert!(warnings.iter().any(|w| w.contains("so the spot ink keeps its plate")), "{warnings:?}");
}

#[test]
fn white_stops_linked_to_process_swatches_are_paper_in_spot_gradients() {
    let (mut s, _) = setup();
    run(&mut s, "swatch.new", json!({"name": "Paper", "color": "#ffffff", "global": true}));
    let ink_to_paper = json!({"stops": [{"offset": 0, "swatch": "Ink", "tint": 80}, {"offset": 1, "swatch": "Paper"}]});
    // As Ink → unlinked white: a Separation shading from 80 % to 0 %.
    run(&mut s, "paint.editGradient", ink_to_paper.clone());
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Separation/Ink/DeviceCMYK"), "a Separation shading");
    assert!(!pdf.contains("/DeviceN") && pdf.contains("/C0[0.8]/C1[0]"), "the shading's tints");
    assert!(!warnings.iter().any(|w| w.contains("spot")), "{warnings:?}");
    // A Perceptual one too.
    run(&mut s, "paint.editGradient", with(ink_to_paper, json!({"method": "perceptual"})));
    let (pdf, _) = pdf_of(&s);
    assert!(!pdf.contains("/Subtype/Image") && !pdf.contains("/DeviceN") && pdf.contains("/Separation/Ink/DeviceCMYK"), "Perceptual");
    // With process yellow, the linked white stop adds no ink: Yellow and Ink only.
    let yellow = json!({"c": 0, "m": 0, "y": 0.6, "k": 0});
    let three =
        json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 0.5, "swatch": "Paper"}, {"offset": 1, "color": yellow}], "method": "classic"});
    run(&mut s, "paint.editGradient", three);
    let (pdf, _) = pdf_of(&s);
    assert!(pdf.contains("/DeviceN[/Yellow/Ink]/DeviceCMYK") && pdf.contains("/C0[0 1]/C1[0 0]"), "Yellow and Ink");
    // A white spot ink is an ink, not paper: a DeviceN shading of both spot inks.
    run(&mut s, "swatch.new", json!({"name": "Opaque", "color": "#ffffff", "spot": true}));
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "swatch": "Opaque"}]}));
    let (pdf, _) = pdf_of(&s);
    assert!(pdf.contains("/DeviceN[/Ink/Opaque]/DeviceCMYK"), "a white spot ink keeps its plate");
}

#[test]
fn spot_gradients_mixed_with_other_inks_export_as_device_n_shadings() {
    let (mut s, _) = setup();
    // Ink → process yellow: a DeviceN shading of Yellow and Ink, with no warning.
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0.6, "k": 0}}]}));
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("/DeviceN[/Yellow/Ink]/DeviceCMYK"), "a DeviceN shading of Yellow and Ink");
    assert!(pdf.contains("/C0[0 1]/C1[0.6 0]"), "the shading's tints: Yellow and Ink");
    assert!(!warnings.iter().any(|w| w.contains("spot")), "{warnings:?}");
    // Two spot inks, with an off-center midpoint: a stop halfway between the two inks.
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": {"c": 1, "m": 0, "y": 1, "k": 0}, "spot": true}));
    run(
        &mut s,
        "paint.editGradient",
        json!({"stops": [{"offset": 0, "swatch": "Ink", "midpoint": 30}, {"offset": 1, "swatch": "Leaf", "tint": 50}]}),
    );
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/DeviceN[/Ink/Leaf]/DeviceCMYK"), "a DeviceN shading of both spot inks");
    let functions: Vec<_> = pdf.match_indices("/C0[").filter_map(|(i, _)| pdf.get(i..i + 32)).collect();
    assert!(pdf.contains("/C0[1 0]/C1[0.5 0.25]") && pdf.contains("/C0[0.5 0.25]/C1[0 0.5]"), "the tints through the midpoint: {functions:?}");
    assert!(!warnings.iter().any(|w| w.contains("spot")), "{warnings:?}");
}

#[test]
fn spot_stops_with_process_plates_export_both_in_device_n_shadings() {
    // #3235: Ink 0 % to 100 % over a constant 30 % cyan plate, as a DeviceN gradient imported
    // from a PDF has it.
    let (mut s, id) = setup();
    let cyan = json!({"c": 0.3, "m": 0, "y": 0, "k": 0});
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "color": cyan}, {"offset": 1, "swatch": "Ink", "plates": [0.3, 0, 0, 0]}]}));
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/DeviceN[/Cyan/Ink]/DeviceCMYK"), "a DeviceN shading of Cyan and Ink");
    assert!(pdf.contains("/C0[0.3 0]/C1[0.3 1]"), "the cyan plate runs under the whole gradient");
    assert!(!warnings.iter().any(|w| w.contains("spot")), "{warnings:?}");
    let stops = gradient(&s, id).gradient.stops;
    assert_eq!((stops[1].swatch.as_deref(), stops[1].plates), (Some("Ink"), Some([0.3, 0.0, 0.0, 0.0])), "{stops:?}");
    // The plates are part of the stop's params, so moving the vector keeps them.
    run(&mut s, "paint.editGradient", json!({"angle": 45}));
    assert_eq!(gradient(&s, id).gradient.stops[1].plates, Some([0.3, 0.0, 0.0, 0.0]));
    // An unlinked stop has none.
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "color": cyan}, {"offset": 1, "color": "#ffffff", "plates": [0.3, 0, 0, 0]}]}));
    assert_eq!(gradient(&s, id).gradient.stops[1].plates, None);
}

#[test]
fn deleting_a_spot_swatch_takes_the_process_plates_of_the_stops_it_unlinks() {
    let (mut s, id) = setup();
    let plated = json!({"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "swatch": "Ink", "tint": 50, "plates": [0.3, 0, 0, 0]}]});
    run(&mut s, "paint.editGradient", plated.clone());
    run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": plated}));
    let linked = gradient(&s, id).gradient.stops[1].clone();
    assert_eq!((linked.swatch.as_deref(), linked.plates), (Some("Ink"), Some([0.3, 0.0, 0.0, 0.0])));
    run(&mut s, "swatch.delete", json!({"name": "Ink"}));
    // The art's stop and the gradient swatch's stop keep the color they show, unlinked and without plates.
    let Paint::Gradient(sw) = doc(&s).swatch("Glow").unwrap().paint.clone() else { panic!("a gradient swatch") };
    for st in [&gradient(&s, id).gradient.stops[1], &sw.gradient.stops[1]] {
        assert_eq!((st.color, st.swatch.as_deref(), st.tint, st.plates), (linked.color, None, 1.0, None), "{st:?}");
    }
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(gradient(&s, id).gradient.stops[1], linked, "undo brings back the link and the plates");
}

/// The stops of the gradients the merge test puts in place: the art's fill, gradient swatch "Glow",
/// graphic style "Style", the art of brush "Brush" and the fill new art takes.
fn merge_test_stops(s: &Session, id: NodeId) -> Vec<(&'static str, Vec<GradientStop>)> {
    let d = doc(s);
    let stops = |p: Paint| match p {
        Paint::Gradient(g) => g.gradient.stops,
        p => panic!("not a gradient: {p:?}"),
    };
    let style = d.graphic_style("Style").unwrap().appearance.items.iter().find_map(|it| match it {
        vectorcraft_doc::AppearanceItem::Fill(f) => Some(f.paint.clone()),
        vectorcraft_doc::AppearanceItem::Stroke(_) => None,
    });
    let mut brush = None;
    for n in vectorcraft_brush::find(d, "Brush").unwrap().art() {
        n.walk(&mut |m| {
            if brush.is_none() && matches!(m.appearance.fill_paint(), Paint::Gradient(_)) {
                brush = Some(m.appearance.fill_paint());
            }
        });
    }
    vec![
        ("art", stops(d.node(id).unwrap().appearance.fill_paint())),
        ("gradient swatch", stops(d.swatch("Glow").unwrap().paint.clone())),
        ("graphic style", stops(style.unwrap())),
        ("brush art", stops(brush.unwrap())),
        ("new art", stops(s.paint.fill.clone())),
    ]
}

#[test]
fn merging_swatches_takes_the_process_plates_of_the_stops_it_relinks() {
    // Kept swatch "Keep": spot, global process, and process that isn't global.
    for (spot, global) in [(true, true), (false, true), (false, false)] {
        let (mut s, id) = setup();
        run(&mut s, "swatch.new", json!({"name": "Keep", "color": "#00ff00", "spot": spot, "global": global}));
        run(&mut s, "swatch.new", json!({"name": "Other", "color": {"c": 1, "m": 0, "y": 0, "k": 0}, "spot": true}));
        // Ink at 50 % over a 30 % cyan plate, and Other over its own 20 % magenta plate, which the
        // merge leaves alone.
        let plated = json!({"stops": [
            {"offset": 0, "swatch": "Ink", "tint": 50, "plates": [0.3, 0, 0, 0]},
            {"offset": 1, "swatch": "Other", "plates": [0, 0.2, 0, 0]},
        ]});
        run(&mut s, "paint.editGradient", plated.clone());
        run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": plated}));
        run(&mut s, "graphicStyle.new", json!({"name": "Style"}));
        run(&mut s, "brush.new", json!({"type": "art", "name": "Brush"}));
        s.paint.fill = doc(&s).node(id).unwrap().appearance.fill_paint();
        let before = merge_test_stops(&s, id);
        let kept = doc(&s).linked_color(doc(&s).swatch("Keep").unwrap().paint.color().unwrap(), spot);
        assert_eq!(before.len(), 5, "{before:?}");
        assert!(before.iter().all(|(_, st)| st[0].plates == Some([0.3, 0.0, 0.0, 0.0])), "{before:?}");

        run(&mut s, "swatch.merge", json!({"names": ["Keep", "Ink"]}));
        let after = merge_test_stops(&s, id);
        // The stop shows its tint of the kept color, unlinked when the kept swatch isn't global.
        let (link, tint, color) = if global { (Some("Keep"), 0.5, kept.tinted(0.5)) } else { (None, 1.0, kept.tinted(0.5)) };
        for (place, st) in &after {
            let what = format!("spot {spot}, global {global}, {place}: {st:?}");
            assert_eq!((st[0].swatch.as_deref(), st[0].tint, st[0].plates), (link, tint, None), "{what}");
            assert_eq!(st[0].color, color, "{what}");
            assert_eq!((st[1].swatch.as_deref(), st[1].plates), (Some("Other"), Some([0.0, 0.2, 0.0, 0.0])), "{what}");
        }

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(merge_test_stops(&s, id), before, "undo brings back the links and the plates");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(merge_test_stops(&s, id), after, "redo merges again");
    }
}

#[test]
fn radial_spot_gradients_mixed_with_other_inks_export_as_device_n_shadings() {
    let (mut s, _) = setup();
    run(
        &mut s,
        "paint.editGradient",
        json!({"kind": "radial", "stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": {"c": 0, "m": 0, "y": 0.6, "k": 0}}]}),
    );
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/ShadingType 3") && pdf.contains("/DeviceN[/Yellow/Ink]/DeviceCMYK"), "a radial DeviceN shading of Yellow and Ink");
    assert!(pdf.contains("/C0[0 1]/C1[0.6 0]"), "the shading's tints: Yellow and Ink");
    assert!(!warnings.iter().any(|w| w.contains("spot")), "{warnings:?}");
}

#[test]
fn linked_stops_round_trip() {
    let (mut s, id) = setup();
    run(&mut s, "paint.editGradient", ink_to_white(30.0));
    let d = doc(&s).clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    assert_eq!(back.node(id).unwrap().appearance.fill_paint(), d.node(id).unwrap().appearance.fill_paint());
    // Stops from before links read as unlinked.
    let old: GradientStop = serde_json::from_value(json!({"offset": 0.5, "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}})).unwrap();
    assert_eq!(old, GradientStop::new(0.5, Color::rgb(1.0, 0.0, 0.0)));
    assert!(!serde_json::to_string(&old).unwrap().contains("tint"));
}

/// `stops` with `extra` (method, dither…) as a gradient edit.
fn with(mut stops: Value, extra: Value) -> Value {
    if let (Some(g), Some(e)) = (stops.as_object_mut(), extra.as_object()) {
        g.extend(e.clone());
    }
    stops
}

#[test]
fn perceptual_spot_gradients_export_as_separation_shadings() {
    let (mut s, _) = setup();
    let ink_to_tint = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "swatch": "Ink", "tint": 20}]});
    for (what, stops) in [("Ink → paper", ink_to_white(80.0)), ("Ink → Ink 20 %", ink_to_tint)] {
        run(&mut s, "paint.editGradient", with(stops, json!({"method": "perceptual"})));
        let (pdf, warnings) = pdf_of(&s);
        assert!(!pdf.contains("/Subtype/Image"), "{what}: no image");
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Separation/Ink/DeviceCMYK"), "{what}: a Separation shading");
        // The curve's stops: a stitching function of more than the two ends.
        assert!(pdf.contains("/FunctionType 3"), "{what}: tints on the curve");
        assert!(!warnings.iter().any(|w| w.contains("spot")), "{what}: {warnings:?}");
    }
    // A radial one, and one on a stroke, too.
    run(&mut s, "paint.editGradient", with(ink_to_white(100.0), json!({"method": "perceptual", "kind": "radial"})));
    let (pdf, _) = pdf_of(&s);
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/Separation/Ink/DeviceCMYK"), "radial");
    run(&mut s, "paint.setFill", json!({"color": "#ffffff"}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut s, "stroke.set", json!({"weight": 6}));
    run(&mut s, "paint.editGradient", with(ink_to_white(100.0), json!({"method": "perceptual", "stroke": true})));
    let (pdf, _) = pdf_of(&s);
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/Separation/Ink/DeviceCMYK"), "stroke");
    // A white spot ink has paper white's lightness at every tint: the stops keep their own tints.
    run(&mut s, "swatch.new", json!({"name": "Opaque", "color": "#ffffff", "spot": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let white =
        json!({"stops": [{"offset": 0, "swatch": "Opaque"}, {"offset": 1, "swatch": "Opaque", "tint": 40}], "method": "perceptual", "stroke": false});
    run(&mut s, "paint.editGradient", white);
    let (pdf, _) = pdf_of(&s);
    let at = pdf.find("/FunctionType").unwrap_or(0);
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/Separation/Opaque"), "white ink: {}", &pdf[at..(at + 200).min(pdf.len())]);
    assert!(pdf.contains("/C0[1]") && pdf.contains("/C1[0.4"), "white ink at 100% to 40%: {}", &pdf[at..(at + 200).min(pdf.len())]);
}

#[test]
fn perceptual_spot_gradients_mixed_with_other_inks_export_as_device_n_shadings() {
    let (mut s, _) = setup();
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": {"c": 1, "m": 0, "y": 1, "k": 0}, "spot": true}));
    let ink_to_cyan = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": {"c": 1, "m": 0, "y": 0, "k": 0}}]});
    let ink_to_leaf = json!({"stops": [{"offset": 0, "swatch": "Ink", "midpoint": 30}, {"offset": 1, "swatch": "Leaf", "tint": 50}]});
    for (what, edit, space) in [
        ("Ink → cyan", with(ink_to_cyan.clone(), json!({"method": "perceptual"})), "/DeviceN[/Cyan/Ink]/DeviceCMYK"),
        ("Ink → Leaf 50 %", with(ink_to_leaf, json!({"method": "perceptual"})), "/DeviceN[/Ink/Leaf]/DeviceCMYK"),
    ] {
        run(&mut s, "paint.editGradient", edit);
        let (pdf, warnings) = pdf_of(&s);
        assert!(!pdf.contains("/Subtype/Image"), "{what}: no image");
        assert!(pdf.contains("/ShadingType 2") && pdf.contains(space), "{what}: a DeviceN shading");
        // The curve's stops: a stitching function of more than the two ends.
        assert!(pdf.contains("/FunctionType 3"), "{what}: inks on the curve");
        assert!(!warnings.iter().any(|w| w.contains("spot")), "{what}: {warnings:?}");
    }
    // The curve starts at the first stop's inks: no cyan, Ink at 100 %.
    run(&mut s, "paint.editGradient", with(ink_to_cyan.clone(), json!({"method": "perceptual"})));
    let (pdf, _) = pdf_of(&s);
    assert!(pdf.contains("/C0[0 1]"), "the first stop's inks");
    // A radial one too.
    run(&mut s, "paint.editGradient", with(ink_to_cyan, json!({"method": "perceptual", "kind": "radial"})));
    let (pdf, _) = pdf_of(&s);
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/ShadingType 3") && pdf.contains("/DeviceN[/Cyan/Ink]/DeviceCMYK"), "radial");
}

#[test]
fn perceptual_spot_gradients_with_rgb_stops_in_a_cmyk_document_export_as_device_n_shadings() {
    let (mut s, id) = setup();
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#00ff00"}], "method": "perceptual"}));
    assert!(gradient(&s, id).gradient.stops.iter().any(|st| matches!(st.color, Color::Rgb { .. })), "an RGB stop");
    let (pdf, warnings) = pdf_of(&s);
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/Ink]/DeviceCMYK"), "a DeviceN shading in an RGB document");
    assert!(warnings.iter().any(|w| w.contains("so the spot ink keeps its plate")), "{warnings:?}");
    // A CMYK document, or a conversion to a CMYK destination, writes every RGB color in CMYK: no
    // warning.
    let mut cmyk = doc(&s).clone();
    cmyk.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let plain = vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    let mut converted = plain.clone();
    converted.settings.output = vectorcraft_pdf::OutputSettings {
        conversion: vectorcraft_pdf::ColorConversion::Destination,
        destination: vectorcraft_pdf::DOCUMENT_CMYK.into(),
        ..Default::default()
    };
    for (what, d, opts) in [("CMYK document", &cmyk, &plain), ("CMYK destination", doc(&s), &converted)] {
        let r = vectorcraft_pdf::export_with_report(d, opts).unwrap();
        let pdf = String::from_utf8_lossy(&r.bytes);
        assert!(!pdf.contains("/Subtype/Image"), "{what}: no image");
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Ink]/DeviceCMYK"), "{what}: a DeviceN shading with Ink");
        assert!(!r.warnings.iter().any(|w| w.contains("spot")), "{what}: {:?}", r.warnings);
    }
    // A conversion to an RGB destination keeps the ink too, with the warning.
    let mut to_rgb = plain.clone();
    to_rgb.settings.output = vectorcraft_pdf::OutputSettings {
        conversion: vectorcraft_pdf::ColorConversion::Destination,
        destination: vectorcraft_color::cms::SRGB.into(),
        ..Default::default()
    };
    let r = vectorcraft_pdf::export_with_report(&cmyk, &to_rgb).unwrap();
    let pdf = String::from_utf8_lossy(&r.bytes);
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/Ink]/DeviceCMYK"), "RGB destination: a DeviceN shading with Ink");
    assert!(r.warnings.iter().any(|w| w.contains("so the spot ink keeps its plate")), "RGB destination: {:?}", r.warnings);
}

#[test]
fn classic_spot_gradients_with_rgb_stops_in_a_cmyk_document_export_as_device_n_shadings() {
    let (mut s, _) = setup();
    run(&mut s, "paint.editGradient", json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#00ff00"}]}));
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/Ink]/DeviceCMYK"), "a DeviceN shading in an RGB document");
    assert!(warnings.iter().any(|w| w.contains("so the spot ink keeps its plate")), "{warnings:?}");
    // A CMYK document, or a conversion to a CMYK destination, writes every RGB color in CMYK: no
    // warning.
    let mut cmyk = doc(&s).clone();
    cmyk.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let plain = vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    let mut converted = plain.clone();
    converted.settings.output = vectorcraft_pdf::OutputSettings {
        conversion: vectorcraft_pdf::ColorConversion::Destination,
        destination: vectorcraft_pdf::DOCUMENT_CMYK.into(),
        ..Default::default()
    };
    for (what, d, opts) in [("CMYK document", &cmyk, &plain), ("CMYK destination", doc(&s), &converted)] {
        let r = vectorcraft_pdf::export_with_report(d, opts).unwrap();
        let pdf = String::from_utf8_lossy(&r.bytes);
        assert!(pdf.contains("/ShadingType 2") && pdf.contains("/Ink]/DeviceCMYK"), "{what}: a DeviceN shading with Ink");
        assert!(!r.warnings.iter().any(|w| w.contains("spot")), "{what}: {:?}", r.warnings);
    }
    // A conversion to an RGB destination keeps the ink too, with the warning.
    let mut to_rgb = plain.clone();
    to_rgb.settings.output = vectorcraft_pdf::OutputSettings {
        conversion: vectorcraft_pdf::ColorConversion::Destination,
        destination: vectorcraft_color::cms::SRGB.into(),
        ..Default::default()
    };
    let r = vectorcraft_pdf::export_with_report(&cmyk, &to_rgb).unwrap();
    assert!(String::from_utf8_lossy(&r.bytes).contains("/Ink]/DeviceCMYK"), "RGB destination: a DeviceN shading with Ink");
    assert!(r.warnings.iter().any(|w| w.contains("so the spot ink keeps its plate")), "RGB destination: {:?}", r.warnings);
}

/// A spot gradient that has no shading in its inks (a dithered fill, a conic one with too many
/// stops, a diamond with a translucent stop, a Perceptual one with a long curve) is an image in
/// them, without the warning that its spot colors are written in process colors.
#[test]
fn spot_gradients_drawn_as_images_keep_the_ink() {
    let (mut s, _) = setup();
    let spot_warning = |w: &[String]| w.iter().any(|w| w.contains("spot colors in gradients exported as images"));
    let ink_to_green = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#00ff00"}]});
    // More stops than a Perceptual shading holds.
    let n = 4097;
    let stops: Vec<Value> = (0..n)
        .map(|i| {
            let offset = f64::from(i) / f64::from(n - 1);
            json!({"offset": offset, "swatch": "Ink", "tint": 100.0 - 100.0 * offset})
        })
        .collect();
    let conic_stops: Vec<Value> = (0..98)
        .map(|i| {
            let offset = f64::from(i) / 97.0;
            if i % 2 == 0 { json!({"offset": offset, "swatch": "Ink"}) } else { json!({"offset": offset, "color": "#00ff00"}) }
        })
        .collect();
    let translucent = json!([{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#00ff00", "opacity": 0.5}]);
    for (what, edit) in [
        ("Classic conic Ink and RGB green, 98 stops", json!({"kind": "conic", "stops": conic_stops, "method": "classic"})),
        ("Perceptual diamond Ink → translucent RGB green", json!({"kind": "diamond", "stops": translucent, "method": "perceptual"})),
        ("dithered Perceptual Ink → RGB green", with(ink_to_green, json!({"kind": "linear", "dither": true, "method": "perceptual"}))),
        ("dithered Classic Ink → paper", with(ink_to_white(100.0), json!({"dither": true, "method": "classic"}))),
        ("dithered Perceptual Ink → paper", with(ink_to_white(100.0), json!({"dither": true, "method": "perceptual"}))),
        ("Perceptual tints of Ink, 4,097 stops", json!({"stops": stops, "dither": false, "method": "perceptual"})),
    ] {
        run(&mut s, "paint.editGradient", edit);
        let (pdf, warnings) = pdf_of(&s);
        assert!(pdf.contains("/Subtype/Image") && !pdf.contains("/ShadingType"), "{what}: an image");
        assert!(pdf.contains("/Ink]/DeviceCMYK"), "{what}: a DeviceN space with Ink");
        assert!(!spot_warning(&warnings), "{what}: {warnings:?}");
    }
    // A Perceptual gradient without spot inks is an image, without the warning.
    let blue_yellow = json!({"stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]});
    run(&mut s, "paint.editGradient", with(blue_yellow, json!({"method": "perceptual", "dither": false})));
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/Subtype/Image") && !pdf.contains("/Separation"), "a process Perceptual gradient");
    assert!(!spot_warning(&warnings), "{warnings:?}");
}

/// A spot gradient mixed around the hue wheel is an image in process colors with the warning,
/// where the same stops mixed by Perceptual are a Separation or DeviceN shading: the colors
/// between its stops are not tints or mixes of the stops' inks.
#[test]
fn hue_wheel_spot_gradients_export_as_images_and_warn() {
    let (mut s, _) = setup();
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": {"c": 1, "m": 0, "y": 1, "k": 0}, "spot": true}));
    let spot_warning = |w: &[String]| w.iter().any(|w| w.contains("spot colors in gradients exported as images"));
    let ink_to_leaf = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "swatch": "Leaf"}]});
    for method in ["hue-clockwise", "hue-counterclockwise"] {
        for (what, stops) in [("Ink → paper", ink_to_white(80.0)), ("Ink → Leaf", ink_to_leaf.clone())] {
            for kind in ["linear", "radial", "conic", "diamond"] {
                run(&mut s, "paint.editGradient", with(stops.clone(), json!({"method": method, "kind": kind})));
                let (pdf, warnings) = pdf_of(&s);
                assert!(pdf.contains("/Subtype/Image"), "{method} {kind} {what}: an image");
                assert!(!pdf.contains("/Separation") && !pdf.contains("/DeviceN"), "{method} {kind} {what}: no spot ink shading");
                assert!(spot_warning(&warnings), "{method} {kind} {what}: {warnings:?}");
            }
        }
        // Without spot inks: an image, without the warning.
        let red_blue = json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}], "kind": "linear"});
        run(&mut s, "paint.editGradient", with(red_blue, json!({"method": method})));
        let (pdf, warnings) = pdf_of(&s);
        assert!(pdf.contains("/Subtype/Image"), "{method}: a process gradient is an image");
        assert!(!spot_warning(&warnings), "{method}: {warnings:?}");
    }
}

/// The RGB color that the tints of "Ink" are mixed from in [`sourced`].
const INK_RGB: Color = Color::Rgb { r: 0.9, g: 0.1, b: 0.5 };

/// [`setup`] in a CMYK document whose ink has its tints mixed from [`INK_RGB`], as an opened `.ai` file
/// can give it.
fn sourced() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": INK, "spot": true}));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).set_tint_source("Ink", INK_RGB);
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    (s, id)
}

/// The color, tint and tint source of the first stop of `id`'s fill.
fn first_stop(s: &Session, id: NodeId) -> (Color, f32, Option<Color>) {
    let stop = gradient(s, id).gradient.stops.remove(0);
    (stop.color, stop.tint, stop.tint_source())
}

/// Tints chosen after opening are mixed from the ink's RGB color, in a solid and in a gradient, and
/// moving a stop leaves the colors between the stops as they are.
#[test]
fn new_tints_of_an_rgb_ink_are_mixed_from_its_rgb_color() {
    let (mut s, id) = sourced();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 40}));
    assert_eq!(doc(&s).node(id).unwrap().appearance.fill_paint().color(), Some(INK_RGB.tinted(0.4)));
    run(&mut s, "paint.setFill", json!({"swatch": "Ink"}));
    assert_eq!(doc(&s).node(id).unwrap().appearance.fill_paint().color(), Some(INK), "the full ink");

    run(&mut s, "paint.editGradient", ink_to_white(50.0));
    assert_eq!(first_stop(&s, id), (INK_RGB.tinted(0.5), 0.5, Some(INK_RGB)));
    run(&mut s, "paint.editGradient", json!({"stop": {"index": 0, "swatch": "Ink", "tint": 100}}));
    assert_eq!(first_stop(&s, id), (INK, 1.0, Some(INK_RGB)));
    let middle = |s: &Session| vectorcraft_doc::inks::shown_gradient(doc(s), &gradient(s, id).gradient).expect("the tints mix").sample(0.5).0;
    let before = middle(&s);
    run(&mut s, "paint.editGradient", json!({"stop": {"index": 0, "opacity": 0.5}}));
    assert_eq!((first_stop(&s, id), middle(&s)), ((INK, 1.0, Some(INK_RGB)), before), "another field of the stop");
    // An edit of all the stops, as dragging one on the ramp makes.
    let params = vectorcraft_tools::params::gradient_params(&gradient(&s, id));
    run(&mut s, "paint.editGradient", json!({"stops": params["stops"].clone()}));
    assert_eq!((first_stop(&s, id), middle(&s)), ((INK, 1.0, Some(INK_RGB)), before), "all the stops");
}

/// Only the document gives a stop the source of its tints: a stop's params can't.
#[test]
fn a_stop_takes_no_tint_source_from_params() {
    let (mut s, id) = setup();
    run(&mut s, "paint.editGradient", ink_to_white(50.0));
    let err = s.execute("paint.editGradient", &json!({"stop": {"index": 0, "swatch": "Ink", "tintSource": INK_RGB}})).unwrap_err();
    assert!(err.to_string().contains("unknown stop field `tintSource`"), "{err}");
    let mut stops = ink_to_white(50.0);
    stops["stops"][0]["tintSource"] = json!(INK_RGB);
    run(&mut s, "paint.editGradient", stops);
    assert_eq!(first_stop(&s, id), (INK.tinted(0.5), 0.5, None));
}

/// The source of an ink's tints stays with its swatch under a new name and in a copy of it, and an edit
/// that changes nothing records no undo step.
#[test]
fn a_renamed_and_a_copied_swatch_keep_the_source_of_their_tints() {
    let (mut s, id) = sourced();
    run(&mut s, "paint.editGradient", ink_to_white(50.0));
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "swatch.edit", json!({"name": "Ink", "color": INK, "spot": true}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "nothing changed");
    assert_eq!(first_stop(&s, id).0, INK_RGB.tinted(0.5));

    run(&mut s, "swatch.edit", json!({"name": "Ink", "newName": "Harbor"}));
    assert_eq!(first_stop(&s, id), (INK_RGB.tinted(0.5), 0.5, Some(INK_RGB)));
    let copy = run(&mut s, "swatch.duplicate", json!({"name": "Harbor"}))["name"].as_str().unwrap().to_string();
    for name in ["Harbor", copy.as_str()] {
        assert_eq!(doc(&s).tint_paint(name, 0.3).unwrap().color(), Some(INK_RGB.tinted(0.3)), "{name}");
    }
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(doc(&s).tint_paint("Ink", 0.3).unwrap().color(), Some(INK_RGB.tinted(0.3)), "undone");
    run(&mut s, "paint.editGradient", ink_to_white(100.0));
    run(&mut s, "swatch.edit", json!({"name": "Ink", "newName": "Harbor"}));
    assert_eq!(first_stop(&s, id), (INK, 1.0, Some(INK_RGB)), "a stop in the full ink");
    // Back before the rename and the full ink.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(first_stop(&s, id), (INK_RGB.tinted(0.5), 0.5, Some(INK_RGB)), "the half tint is back");

    // In another color, the swatch's tints are tints of that color.
    let green = Color::cmyk(0.6, 0.0, 0.9, 0.0);
    run(&mut s, "swatch.edit", json!({"name": "Ink", "color": green}));
    assert_eq!(first_stop(&s, id), (green.tinted(0.5), 0.5, None));
}

/// Stops of a merged swatch take the source of the kept swatch's tints, or lose their own.
#[test]
fn merged_swatches_give_their_stops_the_kept_swatchs_tint_source() {
    for (names, color, source) in [(["Ink", "Other"], INK_RGB.tinted(0.5), Some(INK_RGB)), (["Other", "Ink"], Color::cmyk(0.5, 0.0, 0.0, 0.0), None)]
    {
        let (mut s, id) = sourced();
        run(&mut s, "swatch.new", json!({"name": "Other", "color": {"c": 1, "m": 0, "y": 0, "k": 0}, "spot": true}));
        let mut stops = ink_to_white(50.0);
        stops["stops"][0]["swatch"] = json!(names[1]);
        run(&mut s, "paint.editGradient", stops);
        run(&mut s, "swatch.merge", json!({"names": names}));
        assert_eq!(gradient(&s, id).gradient.stops[0].swatch.as_deref(), Some(names[0]));
        assert_eq!(first_stop(&s, id), (color, 0.5, source), "{names:?}");
    }
}

/// Make Gradient links its stops to the swatches with the source of their tints.
#[test]
fn a_gradient_made_of_swatches_has_the_source_of_their_tints() {
    let (mut s, _) = sourced();
    let name = run(&mut s, "swatch.makeGradient", json!({"names": ["Ink", "White"]}))["name"].as_str().unwrap().to_string();
    let Paint::Gradient(g) = doc(&s).swatch(&name).unwrap().paint.clone() else { panic!("a gradient swatch") };
    let stop = g.gradient.stops.iter().find(|stop| stop.swatch.as_deref() == Some("Ink")).expect("the linked stop");
    assert_eq!((stop.color, stop.tint_source()), (INK, Some(INK_RGB)));
}

/// Art pasted into another CMYK document brings its ink's RGB color for tints chosen there.
#[test]
fn pasted_art_brings_the_source_of_its_inks_tints() {
    let (mut s, _) = sourced();
    run(&mut s, "paint.editGradient", ink_to_white(50.0));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let pasted = NodeId(run(&mut s, "edit.paste", json!({}))["ids"][0].as_u64().unwrap());
    assert_eq!(first_stop(&s, pasted), (INK_RGB.tinted(0.5), 0.5, Some(INK_RGB)));
    assert_eq!(doc(&s).tint_paint("Ink", 0.3).unwrap().color(), Some(INK_RGB.tinted(0.3)));
}

/// An ink of the same name and CMYK color whose tints are mixed otherwise is another ink: pasted art
/// merged with it shows its tints, and pasted art that keeps its own ink brings that as a copy.
#[test]
fn pasted_art_tells_two_inks_apart_by_the_source_of_their_tints() {
    for (conflict, ink, color, source) in [("merge", "Ink", INK.tinted(0.5), None), ("add", "Ink 2", INK_RGB.tinted(0.5), Some(INK_RGB))] {
        let (mut s, _) = sourced();
        run(&mut s, "paint.editGradient", ink_to_white(50.0));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": INK, "spot": true}));
        // A second paste finds the ink that the first one brought.
        for _ in 0..2 {
            let pasted = NodeId(run(&mut s, "edit.paste", json!({"swatchConflict": conflict}))["ids"][0].as_u64().unwrap());
            assert_eq!(gradient(&s, pasted).gradient.stops[0].swatch.as_deref(), Some(ink), "{conflict}");
            assert_eq!(first_stop(&s, pasted), (color, 0.5, source), "{conflict}");
        }
        assert_eq!(doc(&s).tint_paint("Ink", 0.3).unwrap().color(), Some(INK.tinted(0.3)), "{conflict}: the document's own ink");
    }
}

/// A tint raised to the full ink takes its CMYK color and keeps the source for the gradient's mix.
#[test]
fn a_tint_adjusted_to_the_full_ink_keeps_its_source() {
    let (mut s, id) = sourced();
    run(&mut s, "paint.editGradient", ink_to_white(50.0));
    run(&mut s, "edit.colors.adjustBalance", json!({"tint": 60}));
    assert_eq!(first_stop(&s, id), (INK, 1.0, Some(INK_RGB)));
    run(&mut s, "edit.colors.adjustBalance", json!({"tint": -50}));
    assert_eq!(first_stop(&s, id), (INK_RGB.tinted(0.5), 0.5, Some(INK_RGB)));
}

/// A new swatch does not take the source of the tints of a deleted one of its name and color.
#[test]
fn a_deleted_swatch_leaves_no_tint_source() {
    let grouped = [
        ("swatch.newGroup", json!({"name": "Pair", "swatches": ["Ink"], "colors": ["#336699"]})),
        ("swatch.editGroup", json!({"group": "Pair", "colors": [null, "#336699"]})),
    ];
    for steps in [&[("swatch.delete", json!({"name": "Ink"}))][..], &grouped] {
        let (mut s, _) = sourced();
        for (command, params) in steps {
            run(&mut s, command, params.clone());
        }
        assert!(doc(&s).swatch("Ink").is_none(), "{steps:?}");
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": INK, "spot": true}));
        assert_eq!(doc(&s).tint_paint("Ink", 0.5).unwrap().color(), Some(INK.tinted(0.5)), "{steps:?}");
    }
}

#[test]
fn freeform_gradients_without_points_warn_about_spot_stops() {
    let (mut s, id) = setup();
    run(&mut s, "paint.editGradient", with(ink_to_white(100.0), json!({"kind": "freeform"})));
    // A freeform field with no points of its own: the colors come from the stops, the first
    // linked to the spot swatch.
    let mut g = gradient(&s, id);
    g.freeform = Some(vectorcraft_color::Freeform::default());
    g.gradient.stops[0].swatch = Some("Ink".into());
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(g)));
    let (pdf, warnings) = pdf_of(&s);
    assert!(pdf.contains("/Subtype/Image"), "an image");
    assert!(warnings.iter().any(|w| w.contains("spot colors in gradients exported as images")), "{warnings:?}");
}
