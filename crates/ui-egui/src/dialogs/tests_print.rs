//! File → Print: the Print dialog hosted on the window (Print and Done, the preview's drag), the
//! print service it prints through (a mock here) and the PDF it saves without one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use craft::print::ui::Printer;
use egui::accesskit::Role;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::print::{PrintJob, PrintService};
use crate::{Services, VectorcraftApp};

include!("../tests/support/dialogs/tests_print.rs");

#[test]
fn paper_shows_and_takes_millimeters_or_inches_in_a_document_in_points_or_pixels() {
    use craft::i18n::{Measurement, Region};
    use vectorcraft_doc::Unit;

    use super::print::paper_unit_of;

    for general in [Unit::Points, Unit::Pixels] {
        assert_eq!(paper_unit_of(general, Measurement::Metric), Unit::Millimeters);
        assert_eq!(paper_unit_of(general, Measurement::Us), Unit::Inches);
        // The dialog shows the unit of the system these tests run on.
        let paper = paper_unit_of(general, Region::system().measurement);
        let (mut app, _) = app();
        app.run("document.setUnits", json!({"units": general.label()})).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "media", json!("custom"));
        set(&mut app, "width", json!(10.0 * paper.points()));
        let texts = window_texts(&mut app);
        let shown = format!("10 {}", paper.suffix());
        assert!(texts.iter().any(|(t, _)| *t == shown), "Width shows {shown} in a document in {}: {texts:?}", general.label());
        // A number typed into Width is read in that unit too.
        press_control(&mut app, json!({"name": "Width", "index": 0}));
        call(&mut app, "ui.text", json!({"text": "20"}));
        call(&mut app, "ui.key", json!({"key": "Tab"}));
        let width = fields(&app)["width"].as_f64().unwrap();
        assert!((width - 20.0 * paper.points()).abs() < 1e-6, "20 {} is stored as {width} pt", paper.suffix());
    }
}

/// One arrow press in a length adds one step of the unit it shows: a millimeter where it shows millimeters and a
/// sixteenth of an inch where it shows inches, not a whole inch.
#[test]
fn an_arrow_press_steps_a_length_by_a_millimeter_or_a_sixteenth_of_an_inch() {
    use vectorcraft_doc::Unit;

    use super::print::length_step;

    for (unit, step) in [(Unit::Millimeters, 1.0), (Unit::Centimeters, 0.1), (Unit::Inches, 0.0625), (Unit::Points, 1.0)] {
        assert!((length_step(unit) - step).abs() < 1e-9, "{}: {}", unit.label(), length_step(unit));
    }
    // The document's unit picks the dialog's.
    for (units, points) in [("mm", 72.0 / 25.4), ("inches", 72.0 / 16.0)] {
        let (mut app, _) = app();
        app.run("document.setUnits", json!({ "units": units })).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "media", json!("custom"));
        set(&mut app, "width", json!(360.0));
        press_control(&mut app, json!({"name": "Width", "index": 0}));
        call(&mut app, "ui.key", json!({"key": "ArrowUp"}));
        let added = fields(&app)["width"].as_f64().unwrap() - 360.0;
        assert!((added - points).abs() < 1e-3, "one press in {units} adds {points} pt, not {added} pt");
    }
}

/// The Summary shows a changed length in the unit of the fields, not in bare points.
#[test]
fn the_summary_shows_lengths_in_the_unit_of_the_fields() {
    use vectorcraft_doc::Unit;

    let changed = [json!({"option": "bleed.top", "value": 9.0}), json!({"option": "copies", "value": 2})];
    let lines = super::print::changed_lines(&changed, Unit::Inches);
    assert!(lines[0].ends_with(" 0.125 in"), "{lines:?}");
    assert!(lines[1].ends_with(" 2"), "a count is no length: {lines:?}");
    assert!(super::print::changed_lines(&changed, Unit::Millimeters)[0].ends_with(" 3.175 mm"));

    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "margin", json!(9.0));
    set(&mut app, "section", json!("Summary"));
    for (unit, shown) in [("Inches", "0.125 in"), ("Points", "9 pt")] {
        set(&mut app, "__units", json!(unit));
        pump(&mut app);
        let options = options_summary(&mut app);
        assert!(options.lines().any(|l| l.ends_with(&format!(" {shown}"))), "the margin shows as {shown} in {unit}: {options}");
    }
}

#[test]
fn a_sent_print_shows_a_warning_when_linked_art_uses_its_preview() {
    for shared in [false, true] {
        let sent = Copies::default();
        let mut services = Services { print: Some(Box::new(CopyQueue { sent: sent.clone(), shared })), ..Default::default() };
        if shared {
            services.write_shared = Some(std::sync::Arc::new(|_: &str, _: &[u8]| Ok(())));
        }
        let mut app = VectorcraftApp::new(Session::new(), services);
        let dir = vectorcraft_testkit::TempDir::new("print-queue-missing-link");
        let (source, saved) = linked_print_document(&mut app, &dir);
        app.run("file.print", json!({"printer": "Office"})).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(app.ui.status, "Sent");

        std::fs::remove_file(&source).unwrap();
        app.session.execute("document.open", &json!({"path": saved})).unwrap();
        let reply = app.run("file.print", json!({"printer": "Office", "settings": {"graphics": {"fonts": "none"}}})).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(sent.lock().unwrap().len(), 2);
        let warning = "linked image output as its preview";
        assert!(app.ui.status.contains(warning), "shared: {shared}, status: {:?}", app.ui.status);
        let (status, notes) = app.ui.status_notes.as_ref().unwrap();
        assert_eq!(&app.ui.status, status);
        assert!(notes.len() > 1 && notes[0].contains(warning), "{notes:?}");
        if shared {
            assert!(reply.get("warnings").is_none(), "the worker composes the job after the reply: {reply}");
        } else {
            assert_eq!(notes, &crate::io::notes_of(&reply));
        }

        let refused = app.run("file.print", json!({"printer": "Offline"}));
        if shared {
            assert_eq!(refused.unwrap()["printed"], false);
            crate::background::wait_all(&mut app);
            assert!(app.ui.status.contains("Printer offline"), "{}", app.ui.status);
        } else {
            assert_eq!(refused.unwrap_err(), "Printer offline");
        }
        assert_eq!(sent.lock().unwrap().len(), 2);
    }
}

#[test]
fn a_scripts_job_reaches_a_queue_that_makes_the_copies_with_their_number() {
    let sent = Copies::default();
    let services = Services { print: Some(Box::new(CopyQueue { sent: sent.clone(), shared: false })), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    assert!(crate::print::script_printers(&mut app).unwrap().spooler_copies);
    let one = app.session.execute("file.print", &json!({"spoolerCopies": true})).unwrap();
    let pdf = vectorcraft_format::base64_decode(one["dataBase64"].as_str().unwrap()).unwrap();
    let job = vectorcraft_engine::script::printing::PreparedPrint {
        printer: "Office".into(),
        title: "Job".into(),
        pdf,
        copies: 7,
        collate: false,
        sheets: 7,
    };
    crate::print::send_script_prints(&mut app, vec![job]).unwrap();
    assert_eq!(*sent.lock().unwrap(), [(7, false, 1)]);
}

#[test]
fn dragging_the_preview_moves_the_placement_on_the_paper() {
    let (mut app, _) = app();
    // The page as the preview shows it, for each way the paper can be turned, and the Print Tiling tool's pages.
    for (settings, (dx, dy), tolerance) in [
        (json!({}), (10.0, 5.0), 0.02),
        (json!({"autoRotate": false, "orientation": "portraitFlipped"}), (10.0, 5.0), 0.02),
        (json!({"output": {"emulsion": "down"}, "transverse": true}), (-4.0, 7.0), 0.02),
        (json!({"scaling": "custom", "scale": {"width": 50, "height": 200}}), (6.0, -8.0), 0.02),
        // Copies per sheet: the drag moves the whole grid.
        (json!({"copiesPerSheet": true, "gutter": 9}), (10.0, 5.0), 0.02),
        (json!({"tileOrigin": {"placed": true, "x": -20, "y": -10}}), (10.0, 5.0), 0.05),
        (
            json!({"transverse": true, "scaling": "custom", "scale": {"width": 50, "height": 200}, "tileOrigin": {"placed": true, "x": -20, "y": -10}}),
            (10.0, 5.0),
            0.05,
        ),
    ] {
        let before = app.session.execute("print.preview", &json!({ "settings": settings })).unwrap();
        let (dx, dy) = (dx, dy);
        let mut dialog_fields = super::print::fields_of(&serde_json::from_value(settings.clone()).unwrap()).unwrap();
        let placement = super::print::settings(&dialog_fields)["placement"].clone();
        super::print::move_placement(&mut dialog_fields, &before["sheets"][0], (dx, dy));
        let moved = super::print::settings(&dialog_fields);
        if settings.get("tileOrigin").is_some() {
            assert_eq!(moved["placement"], placement, "the placement stays");
        }
        let after = app.session.execute("print.preview", &json!({ "settings": moved })).unwrap();
        let (t0, t1) = (&before["sheets"][0]["trim"], &after["sheets"][0]["trim"]);
        let delta = (t1[0].as_f64().unwrap() - t0[0].as_f64().unwrap(), t1[1].as_f64().unwrap() - t0[1].as_f64().unwrap());
        assert!((delta.0 - dx).abs() < tolerance && (delta.1 - dy).abs() < tolerance, "{settings}: moved {delta:?}, dragged {:?}", (dx, dy));
    }
}

#[test]
fn print_preset_changes_survive_a_paused_preview() {
    let (mut app, jobs) = app();
    app.run("print.presets.save", json!({"name": "Apart", "settings": {"scaling": "custom", "scale": {"width": 30, "height": 90}}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    app.run("file.new", json!({"width": 90, "height": 90})).unwrap();
    set(&mut app, "preset", json!("Apart"));
    let ctx = ctx(&app);
    super::print::pump(&mut app, &ctx);
    assert_eq!(scale(&app), (30.0, 90.0, false));
    assert!(jobs.borrow().is_empty());
    app.run("document.activate", json!({"index": 0})).unwrap();
    super::print::pump(&mut app, &ctx);
    assert_eq!(scale(&app), (30.0, 90.0, false));
}

/// Mode › In-RIP Separations lists the document's inks as Separations does, prints one page a sheet and dims Print as
/// Bitmap.
#[test]
fn in_rip_separations_list_the_inks_and_print_one_page_a_sheet() {
    let (mut app, jobs) = app();
    app.run("swatch.new", json!({"name": "Gold", "color": {"model": "cmyk", "c": 0, "m": 0.2, "y": 0.8, "k": 0.1}, "spot": true})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    // Print as Bitmap takes input in composite output only.
    set(&mut app, "advanced.printAsBitmap", json!(true));
    set(&mut app, "section", json!("Output"));
    set(&mut app, "output.mode", json!("inRipSeparations"));
    pump(&mut app);
    press(&mut app, "Convert Gold to process");
    assert_eq!(fields(&app)["output"]["inks"], json!([{"name": "Gold", "print": true, "convertToProcess": true}]));
    set(&mut app, "output.overprintBlack", json!(true));
    assert_eq!(fields(&app)["output"]["overprintBlack"], true);
    assert_eq!(super::print::shown_plate(&app), None, "the preview shows the composite page");
    press(&mut app, "Advanced");
    assert!(try_set(&mut app, "advanced.printAsBitmap", json!(false)).is_err(), "Print as Bitmap is for composite output");
    assert_eq!(bitmap_rows(&mut app).0, Some(false), "its resolution too");
    confirm(&mut app);
    assert!(!is_open(&app), "Print closes the dialog");
    let back = vectorcraft_pdf::import(&jobs.borrow()[0].2).unwrap();
    assert_eq!(back.artboards.len(), 3, "a page for each artboard");
    let mut images = 0;
    back.walk(|n| images += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))));
    assert_eq!(images, 0, "the art prints as it is");
}

#[test]
fn a_separations_preview_shows_each_inks_plate() {
    let services = Services { print: Some(Box::new(MockPrint(Jobs::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    // A 100% cyan square on the left and a 100% magenta one on the right.
    for (x, color) in [(10, json!({"c": 100, "m": 0, "y": 0, "k": 0})), (110, json!({"c": 0, "m": 100, "y": 0, "k": 0}))] {
        let id = app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 80, "height": 80})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": color, "ids": [id]})).unwrap();
        app.run("paint.setStroke", json!({"none": true, "ids": [id]})).unwrap();
    }
    let pv = app.session.execute("print.preview", &json!({"settings": {"output": {"mode": "separations"}}})).unwrap();
    let job: vectorcraft_pdf::PrintSettings = serde_json::from_value(pv["settings"].clone()).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    // The gray of each square's middle on sheet `index`'s picture, 0 black to 255 white.
    let grays = |index: usize| {
        let sheet = &pv["sheets"][index];
        let a: Vec<f64> = sheet["area"].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
        let area = craft_geom::Rect::new(a[0], a[1], a[2], a[3]);
        let image = super::print::art_image(&doc, job.print_layers, area, Some((&job, sheet["ink"].as_str().unwrap())), false);
        let scale = image.size[0] as f64 / area.width();
        [50.0, 150.0].map(|x| {
            let (px, py) = (((x - area.x0) * scale) as usize, ((50.0 - area.y0) * scale) as usize);
            let p = image.pixels[py * image.size[0] + px];
            assert!(p.r() == p.g() && p.g() == p.b(), "sheet {index}: a plate is gray, got {p:?}");
            p.r()
        })
    };
    assert_eq!((pv["sheets"][0]["ink"].clone(), pv["sheets"][1]["ink"].clone()), (json!("Cyan"), json!("Magenta")));
    let ([cyan_on_cyan, magenta_on_cyan], [cyan_on_magenta, magenta_on_magenta]) = (grays(0), grays(1));
    assert!(cyan_on_cyan < 20 && magenta_on_cyan > 235, "Cyan plate: {cyan_on_cyan} under the cyan square, {magenta_on_cyan} under the magenta");
    assert!(
        cyan_on_magenta > 235 && magenta_on_magenta < 20,
        "Magenta plate: {cyan_on_magenta} under the cyan square, {magenta_on_magenta} under the magenta"
    );
    // The dialog's preview pictures the first sheet's plate.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "section", json!("Output"));
    set(&mut app, "output.mode", json!("separations"));
    pump(&mut app);
    assert_eq!(super::print::shown_plate(&app).as_deref(), Some("Cyan"));
}

/// A colored shadow is separated as rendered pixels, while composite thumbnails keep its color.
#[test]
fn a_separations_preview_separates_raster_effects() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [id], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    s.execute(
        "effect.apply",
        &json!({"ids": [id], "effect": "stylize.dropShadow", "params": {
            "x": 40, "y": 40, "blur": 0, "opacity": 100, "mode": "normal", "color": "#ff00ff"
        }}),
    )
    .unwrap();
    let doc = &s.active().unwrap().doc;
    let area = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    let render = |ink: Option<&str>| super::print::art_image(doc, set.print_layers, area, ink.map(|ink| (&set, ink)), false);
    let shadow = |image: &egui::ColorImage| image.pixels[(image.size[1] * 60 / 100) * image.size[0] + image.size[0] * 60 / 100];
    let composite = render(None);
    let p = shadow(&composite);
    assert!(i16::from(p.r()) > i16::from(p.g()) + 50 && i16::from(p.b()) > i16::from(p.g()) + 50, "composite shadow stays colored: {p:?}");
    let cyan = render(Some("Cyan"));
    let magenta = render(Some("Magenta"));
    for image in [&cyan, &magenta] {
        assert!(!image.pixels.is_empty(), "the plate draws pixels");
        assert!(image.pixels.iter().all(|p| p.r() == p.g() && p.g() == p.b()), "every plate pixel is gray");
    }
    assert!(i16::from(shadow(&cyan).r()) > i16::from(shadow(&magenta).r()) + 50, "magenta shadow belongs on the Magenta plate");
    assert_eq!(render(None).pixels, composite.pixels, "plate rendering does not change composite state");
}

/// The picture of a spot ink's plate shows the ink of an object whose Inner Glow in Difference makes
/// it an image, unless the ink prints as process.
#[test]
fn a_separations_preview_keeps_the_spot_ink_under_a_glow_in_difference() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [id], "swatch": "Ink"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    let glow = json!({"mode": "difference", "color": "#ffffff", "blur": 5});
    s.execute("effect.apply", &json!({"ids": [id], "effect": "stylize.innerGlow", "params": glow})).unwrap();
    let area = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
    for (to_process, inked) in [(false, true), (true, false)] {
        let output = json!({"output": {"mode": "separations", "spotsToProcess": to_process}});
        let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(output).unwrap();
        let image = super::print::art_image(&s.active().unwrap().doc, set.print_layers, area, Some((&set, "Ink")), false);
        let center = image.pixels[image.size[1] / 2 * image.size[0] + image.size[0] / 2];
        assert_eq!(center.r() < 20, inked, "Convert All Spot Colors to Process {to_process}: {center:?}");
    }
}

#[test]
fn a_separations_preview_preserves_character_overprints() {
    for stroke in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"ids": [rect], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [rect], "none": true})).unwrap();
        let text = s.execute("text.create", &json!({"x": 10, "y": 85, "text": "H", "size": 80})).unwrap()["id"].clone();
        let paint = if stroke { "paint.setStroke" } else { "paint.setFill" };
        s.execute(paint, &json!({"ids": [text], "color": {"c": 50, "m": 0, "y": 0, "k": 0}})).unwrap();
        if stroke {
            s.execute("paint.setFill", &json!({"ids": [text], "none": true})).unwrap();
        }
        let area = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
        let render = |s: &Session, plate: bool| {
            super::print::art_image(&s.active().unwrap().doc, set.print_layers, area, plate.then_some((&set, "Cyan")), false)
        };
        let knockout = render(&s, true);
        let composite = render(&s, false);
        let glyph = knockout.pixels.iter().position(|p| p.r() > 100 && p.r() < 200).expect("the lighter glyph draws over cyan");
        s.execute("object.setOverprint", &json!({"ids": [text], "fill": !stroke, "stroke": stroke})).unwrap();
        let overprint = render(&s, true);
        assert!(overprint.pixels[glyph].r() < 20, "overprinting characters keep solid cyan underneath");
        assert_eq!(render(&s, false).pixels, composite.pixels, "composite rendering keeps its overprint behavior");
        s.execute("object.setOverprint", &json!({"ids": [text], "fill": false, "stroke": false})).unwrap();
        assert_eq!(render(&s, true).pixels, knockout.pixels, "a later knockout does not inherit cached overprint options");
    }
}

#[test]
fn a_simulated_composite_preview_darkens_character_overprints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [rect], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [rect], "none": true})).unwrap();
    let text = s.execute("text.create", &json!({"x": 10, "y": 85, "text": "H", "size": 80})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [text], "color": {"c": 0, "m": 0, "y": 100, "k": 0}})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [text], "fill": true, "stroke": false})).unwrap();
    let area = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
    let layers = vectorcraft_pdf::PrintSettings::default().print_layers;
    let doc = &s.active().unwrap().doc;
    let knockout = super::print::art_image(doc, layers, area, None, false);
    let glyph = knockout.pixels.iter().position(|p| p.r() > 200 && p.g() > 200 && p.b() < 100).expect("the yellow glyph knocks out cyan");
    let simulated = super::print::art_image(doc, layers, area, None, true);
    let p = simulated.pixels[glyph];
    assert!(p.r() < 100 && p.g() > p.b() + 40, "yellow overprinting cyan previews as green, as it prints: {p:?}");
}

/// The preview pictures a layer's own fill without the shapes of its template sublayers, which
/// never print: as composite art, with simulated overprints and as an ink's plate, including symbol instances.
#[test]
fn the_preview_leaves_template_sublayers_out_of_a_layers_fill() {
    use vectorcraft_doc::{Node, NodeKind, Symbol};

    let area = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    for symbol in [false, true] {
        for (plate, simulate) in [(false, false), (false, true), (true, false)] {
            let picture = |template| {
                let mut doc = crate::testing::filled_layer_with_sublayer(template);
                if symbol {
                    let art = doc.layers.pop().unwrap();
                    doc.symbols.push(Symbol { name: "Art".into(), art, dynamic: false });
                    let layer = doc.add_layer(None);
                    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY });
                    doc.insert(Some(layer), 0, instance).unwrap();
                }
                super::print::art_image(&doc, set.print_layers, area, plate.then_some((&set, "Magenta")), simulate)
            };
            let template = picture(true);
            assert!(!template.pixels.is_empty(), "the preview has pixels");
            assert!(
                template.pixels.iter().all(|p| *p == egui::Color32::WHITE),
                "symbol {symbol}, plate {plate}, simulated {simulate}: the template prints nothing"
            );
            assert!(
                picture(false).pixels.iter().any(|p| *p != egui::Color32::WHITE),
                "symbol {symbol}, plate {plate}, simulated {simulate}: an ordinary sublayer prints"
            );
        }
    }
}

/// While the printer discovery runs, Done keeps the settings and PDF File saves, and a held Print to a printer waits.
#[test]
fn done_and_pdf_file_work_while_printers_are_found() {
    let (mut app, listed_here, printed, jobs) = discovery_app(MockPrint(Jobs::default()).printers());
    let controls = discovery_controls;
    let ctx = ctx(&app);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(jobs.waiting(), 1);
    let (id, _) = top(&app).unwrap();
    let _ = app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    set(&mut app, "printer", json!("PDF File"));
    super::print::pump(&mut app, &ctx);
    pump(&mut app);
    controls(&mut app, true, true);
    assert_eq!(printed.borrow().len(), 0, "the held physical destination is checked even after selecting PDF File");
    set(&mut app, "printer", json!(""));
    set(&mut app, "copies", json!(2));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app), "Done can save settings while discovery is pending");
    assert_eq!(app.session.active().unwrap().doc.print_setup.as_ref().unwrap()["copies"], 2);
    assert_eq!(printed.borrow().len(), 0, "Done does not submit a print job");
    assert_eq!(jobs.waiting(), 1, "Done did not wait for discovery");
    assert_eq!(jobs.run_all(), 1);

    let picker = crate::tests_picks::scripted(&mut app);
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |path: &str, bytes: &[u8]| {
        w.borrow_mut().push((path.to_string(), bytes.to_vec()));
        Ok(())
    }));
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("PDF File"));
    pump(&mut app);
    controls(&mut app, true, true);
    confirm(&mut app);
    picker.answer_saved("/tmp/discovery.pdf", None);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(written.borrow().len(), 1, "PDF File saves while discovery is pending");
    assert_eq!(pages(&written.borrow()[0].1), 2, "PDF File keeps the copies saved by Done");
    assert_eq!(printed.borrow().len(), 0);
    assert_eq!(jobs.waiting(), 1, "PDF File does not wait for discovery");
    assert_eq!(jobs.run_all(), 1);
    assert_eq!(listed_here.get(), 0);
}

/// A service whose printer reports `verdict`, for the Send as PostScript row.
struct Verdict(Rc<Cell<Option<Option<bool>>>>);

impl PrintService for Verdict {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Cutter").is_default(true), Printer::new("Office")]
    }
    fn print(&mut self, _: &PrintJob) -> Result<String, String> {
        Ok("Sent".into())
    }
    fn cached_postscript(&mut self, _: Option<&str>) -> Option<Option<bool>> {
        self.0.get()
    }
}

fn verdict_app(verdict: Rc<Cell<Option<Option<bool>>>>) -> VectorcraftApp {
    let services = Services { print: Some(Box::new(Verdict(verdict))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({ "width": 120, "height": 90 })).unwrap();
    app
}

/// Send as PostScript is offered for a printer whose driver reads PostScript, hidden for another
/// while it is off, and stays visible while it is on so an unreadable driver can be turned off.
#[test]
fn send_as_postscript_is_offered_for_a_postscript_driver_and_stays_visible_while_on() {
    let verdict = Rc::new(Cell::new(Some(Some(true))));
    let mut app = verdict_app(verdict.clone());
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["__driver.postscript"], json!(true), "a PostScript driver offers the row");
    set(&mut app, "sendAsPostscript", json!(true));
    pump(&mut app);
    verdict.set(None);
    pump(&mut app);
    assert_eq!(fields(&app)["__driver.postscript"], json!(true), "a kept setting keeps the row while the driver is unreadable");

    let mut app = verdict_app(Rc::new(Cell::new(Some(Some(false)))));
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["__driver.postscript"], json!(false), "another driver, with the setting off, hides the row");
}
