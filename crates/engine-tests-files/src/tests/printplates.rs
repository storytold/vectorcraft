//! The plates of PostScript separations: transparency is flattened on each plate by itself, so art
//! in a spot ink stays on that ink's plate as it does in a PDF's separations. The spot inks of a
//! composite page that is flattened first, and of the files whose transparency is flattened, too.

use craft_geom::{Affine, Rect};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::separated::{InkPlate, Separated};
use vectorcraft_doc::{AppearanceItem, Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_render::{Rendered, Renderer};

use crate::tests_links::{Folder, save};
use crate::*;

const INKS: [&str; 5] = ["Cyan", "Magenta", "Yellow", "Black", "Red Ink"];

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A 200 × 200 CMYK document with the spot ink Red Ink.
fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": {"c": 0, "m": 90, "y": 80, "k": 0}, "spot": true}));
    s
}

/// A selected square of `size` pt at (`x`, `x`) with the paint `fill` and no stroke.
fn square(s: &mut Session, x: f64, size: f64, mut fill: Value) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": x, "width": size, "height": size}))["id"].as_u64().unwrap();
    run(s, "paint.setStroke", json!({"ids": [id], "none": true}));
    fill["ids"] = json!([id]);
    run(s, "paint.setFill", fill);
    run(s, "select.set", json!({"ids": [id]}));
    id
}

fn red_ink() -> Value {
    json!({"swatch": "Red Ink"})
}

fn black() -> Value {
    json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}})
}

/// The plate of `ink` that `format` prints, on paper the size of the artboard, drawn at one pixel
/// per point, and the answer. `flattener` flattens each plate of "postscript" and the composite page
/// of "flattened pdf"; "pdf" keeps its transparency.
fn plate(s: &mut Session, format: &str, ink: &str, flattener: &str) -> (Rendered, Value) {
    let inks = INKS.map(|name| json!({"name": name, "print": name == ink}));
    let settings = json!({"media": "custom", "width": 200, "height": 200, "autoRotate": false, "output": {"mode": "separations", "inks": inks}});
    let mut p = json!({"format": if format == "postscript" { "postscript" } else { "pdf" }, "settings": settings});
    match format {
        "postscript" => p["flattenerPreset"] = json!(flattener),
        "flattened pdf" => p["settings"]["advanced"] = json!({"flattenerPreset": flattener}),
        _ => {}
    }
    let v = run(s, "file.print", p);
    assert_eq!(v["pages"], 1, "{format} {ink}: {v}");
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let page = if format == "postscript" { vectorcraft_eps::import(&bytes).unwrap().document } else { vectorcraft_pdf::import(&bytes).unwrap() };
    let origin = page.artboards[0].rect.origin();
    let drawn = Renderer::new().render_region(&page, Rect::from_origin_size(origin, (200.0, 200.0)), 1.0, true);
    (drawn, v)
}

/// The percentage of ink at (`x`, `y`) of a drawn plate.
fn ink_at(plate: &Rendered, (x, y): (u32, u32)) -> i32 {
    let gray = i32::from(plate.pixel(x, y)[0]);
    ((255 - gray) * 100 + 127) / 255
}

/// Inks and their percentages.
type Inks<'a> = &'a [(&'a str, i32)];

/// Checks the ink of the PostScript plates at `points`, each given with the inks that print there
/// and their percentages (every other ink has none), and against the plates of a PDF.
fn check(s: &mut Session, points: &[((u32, u32), Inks<'_>)]) {
    for ink in INKS {
        let [ps, pdf] = ["postscript", "pdf"].map(|format| plate(s, format, ink, "medium").0);
        for (at, inks) in points {
            let want = inks.iter().find(|(name, _)| *name == ink).map_or(0, |(_, percent)| *percent);
            let (ps, pdf) = (ink_at(&ps, *at), ink_at(&pdf, *at));
            assert!((ps - want).abs() <= 3, "{ink} at {at:?}: PostScript has {ps}%, not {want}%");
            assert!((ps - pdf).abs() <= 3, "{ink} at {at:?}: PostScript has {ps}% and PDF {pdf}%");
        }
    }
}

#[test]
fn translucent_spot_art_stays_on_its_plate() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check(&mut s, &[((70, 70), &[("Red Ink", 50)]), ((160, 160), &[])]);
}

/// Each ink is composited by itself: a translucent process color lightens the spot ink under it.
#[test]
fn process_art_over_spot_art_blends_on_each_plate() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check(&mut s, &[((40, 40), &[("Red Ink", 100)]), ((90, 90), &[("Red Ink", 50), ("Cyan", 50)]), ((140, 140), &[("Cyan", 50)])]);
}

#[test]
fn a_shadow_leaves_the_object_over_it_in_its_ink() {
    for (fill, ink) in [(red_ink(), "Red Ink"), (black(), "Black")] {
        let mut s = session();
        let id = square(&mut s, 20.0, 100.0, fill);
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 20, "y": 20, "blur": 0}, "ids": [id]}));
        check(&mut s, &[((70, 70), &[(ink, 100)]), ((180, 20), &[])]);
        // The shadow itself prints beside the object.
        let shadow = ink_at(&plate(&mut s, "postscript", "Black", "medium").0, (130, 130));
        assert!(shadow > 20, "{ink}: the shadow has {shadow}% black");
    }
}

#[test]
fn spot_art_that_fades_or_is_masked_stays_on_its_plate() {
    let fade = |s: &mut Session| {
        let stops = json!([{"offset": 0, "swatch": "Red Ink", "opacity": 100}, {"offset": 1, "swatch": "Red Ink", "opacity": 0}]);
        square(s, 20.0, 160.0, json!({"gradient": {"kind": "linear", "stops": stops}}));
    };
    let mask = |s: &mut Session| {
        let art = square(s, 20.0, 160.0, red_ink());
        let mask = square(s, 20.0, 160.0, json!({"color": {"gray": 50}}));
        run(s, "transparency.makeOpacityMask", json!({"ids": [art, mask]}));
    };
    for name in ["fade", "mask"] {
        let mut s = session();
        if name == "fade" {
            fade(&mut s);
        } else {
            mask(&mut s);
        }
        for ink in INKS {
            let [ps, pdf] = ["postscript", "pdf"].map(|format| ink_at(&plate(&mut s, format, ink, "medium").0, (100, 100)));
            if ink == "Red Ink" {
                assert!((20..=80).contains(&ps), "{name}: {ps}% Red Ink");
                assert!((ps - pdf).abs() <= 3, "{name}: PostScript has {ps}% Red Ink and PDF {pdf}%");
            } else {
                assert_eq!(ps, 0, "{name}: {ink}");
            }
        }
    }
}

/// A gray image colored in a spot ink keeps to its plate when see-through art elsewhere on the
/// page is flattened.
#[test]
fn a_colorized_image_keeps_its_ink_beside_transparency() {
    let mut s = session();
    let mut png = vec![];
    image::GrayImage::from_pixel(40, 40, image::Luma([0])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let image = s
        .edit("Place", |d, sel| {
            d.images.insert("gray".into(), ImageBlob::png(png));
            let id = d.alloc_id();
            let xf = craft_geom::Affine::translate((10.0, 10.0));
            let im = vectorcraft_doc::ImageObject {
                key: "gray".into(),
                width: 40,
                height: 40,
                xf,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [image.0], "swatch": "Red Ink"}));
    square(&mut s, 120.0, 60.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check(&mut s, &[((30, 30), &[("Red Ink", 100)]), ((150, 150), &[("Cyan", 50)])]);
}

/// Overprinting black over a spot ink leaves that ink's plate as it is, and an overprinting tint of
/// the ink replaces it, also where see-through art over them is flattened.
#[test]
fn overprints_are_kept_where_a_plate_is_flattened() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 40.0, 100.0, black());
    run(&mut s, "object.setOverprint", json!({"fill": true}));
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check(&mut s, &[((50, 50), &[("Red Ink", 100), ("Black", 100)]), ((90, 90), &[("Red Ink", 50), ("Black", 50), ("Cyan", 50)])]);

    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 40.0, 100.0, json!({"swatch": "Red Ink", "tint": 40}));
    run(&mut s, "object.setOverprint", json!({"fill": true}));
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let red = plate(&mut s, "postscript", "Red Ink", "medium").0;
    for (at, want) in [((30, 30), 100), ((50, 50), 40), ((90, 90), 20), ((130, 130), 20)] {
        let ink = ink_at(&red, at);
        assert!((ink - want).abs() <= 3, "at {at:?}: {ink}% Red Ink, not {want}%");
    }
}

/// An overprinting gradient that fades to paper shows the art under it, also the art that only the
/// gradient connects to the see-through art that is flattened.
#[test]
fn art_under_an_overprinting_gradient_stays_where_the_gradient_is_flattened() {
    let mut s = session();
    square(&mut s, 60.0, 40.0, red_ink());
    let stops = json!([{"offset": 0, "color": {"c": 0, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "swatch": "Red Ink"}]);
    square(&mut s, 50.0, 130.0, json!({"gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "object.setOverprint", json!({"fill": true}));
    square(&mut s, 140.0, 50.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let red = plate(&mut s, "postscript", "Red Ink", "medium").0;
    let (over, beside) = (ink_at(&red, (70, 70)), ink_at(&red, (70, 120)));
    assert!(over >= 95, "{over}% Red Ink where the gradient is over the square");
    assert!(beside < 40, "{beside}% Red Ink beside the square");
}

/// The art of a placed document takes each plate's ink where it is flattened, and loses its
/// overprints with a preset that doesn't preserve them.
#[test]
fn placed_art_stays_on_its_plates() {
    let dir = Folder::new("placed-art-on-plates");
    let file = dir.file("spot.vectorcraft");
    let mut linked = session();
    square(&mut linked, 20.0, 100.0, red_ink());
    square(&mut linked, 40.0, 20.0, black());
    run(&mut linked, "object.setOverprint", json!({"fill": true}));
    square(&mut linked, 80.0, 100.0, red_ink());
    run(&mut linked, "transparency.set", json!({"opacity": 50}));
    save(&mut linked, &file);

    let mut s = session();
    run(&mut s, "file.place", json!({"path": file, "at": [100, 100]}));
    run(&mut s, "flattener.presets.save", json!({"name": "Knockout", "options": {"preserveOverprints": false}}));
    for ink in INKS {
        let page = plate(&mut s, "postscript", ink, "medium").0;
        let found = [(50, 50), (150, 150)].map(|at| ink_at(&page, at));
        let want = match ink {
            "Red Ink" => [100, 50],
            "Black" => [100, 0],
            _ => [0, 0],
        };
        for (found, want) in found.into_iter().zip(want) {
            assert!((found - want).abs() <= 3, "{ink}: {found}%, not {want}%");
        }
    }
    assert_eq!(ink_at(&plate(&mut s, "postscript", "Red Ink", "Knockout").0, (50, 50)), 0, "the black knocks out");
}

/// A flattener preset without Preserve Overprints knocks out the art under overprinting art on
/// every plate.
#[test]
fn a_preset_that_drops_overprints_knocks_out_on_the_plates() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 40.0, 100.0, black());
    run(&mut s, "object.setOverprint", json!({"fill": true}));
    run(&mut s, "flattener.presets.save", json!({"name": "Knockout", "options": {"preserveOverprints": false}}));
    let mut red = |preset: &str| ink_at(&plate(&mut s, "postscript", "Red Ink", preset).0, (80, 80));
    assert_eq!((red("medium"), red("Knockout")), (100, 0));
}

/// Output › Overprint Black applies to the job, also with a preset that drops the art's own
/// overprints: solid and see-through black leave the ink under them as it is.
#[test]
fn overprint_black_applies_with_a_preset_that_drops_overprints() {
    for opacity in [100, 50] {
        for overprints in [false, true] {
            let mut s = session();
            square(&mut s, 20.0, 100.0, red_ink());
            square(&mut s, 40.0, 100.0, black());
            run(&mut s, "object.setOverprint", json!({"fill": overprints}));
            run(&mut s, "transparency.set", json!({"opacity": opacity}));
            run(&mut s, "flattener.presets.save", json!({"name": "Knockout", "options": {"preserveOverprints": false}}));
            for (overprint_black, want) in [(false, 100 - opacity), (true, 100)] {
                run(&mut s, "print.setup", json!({"settings": {"output": {"overprintBlack": overprint_black}}}));
                let red = ink_at(&plate(&mut s, "postscript", "Red Ink", "Knockout").0, (80, 80));
                let case = format!("{opacity}% black, overprinting: {overprints}, Overprint Black: {overprint_black}");
                assert!((red - want).abs() <= 3, "{case}: {red}% Red Ink, not {want}%");
            }
        }
    }
}

/// The art of a brush takes each plate's ink where the stroke is see-through.
#[test]
fn a_translucent_brushed_stroke_stays_in_the_ink_of_its_brush() {
    let mut s = session();
    let art = square(&mut s, 0.0, 40.0, red_ink());
    run(&mut s, "brush.new", json!({"type": "art", "name": "Bar", "ids": [art]}));
    let line = run(&mut s, "shape.line", json!({"x1": 20, "y1": 100, "x2": 180, "y2": 100}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setStroke", json!({"ids": [line], "color": {"c": 0, "m": 0, "y": 0, "k": 100}}));
    run(&mut s, "brush.apply", json!({"name": "Bar", "ids": [line]}));
    run(&mut s, "transparency.set", json!({"ids": [line], "opacity": 50}));
    check(&mut s, &[((100, 100), &[("Red Ink", 50)])]);
}

/// The tint of an overprinting brush replaces the ink below it where the stroke is flattened, as it
/// does where the stroke stays live.
#[test]
fn an_overprinting_brush_tint_replaces_the_ink_below_it_where_it_is_flattened() {
    let mut s = session();
    let art = square(&mut s, 0.0, 40.0, json!({"swatch": "Red Ink", "tint": 40}));
    run(&mut s, "brush.new", json!({"type": "art", "name": "Bar", "ids": [art]}));
    square(&mut s, 50.0, 100.0, red_ink());
    let line = run(&mut s, "shape.line", json!({"x1": 20, "y1": 100, "x2": 180, "y2": 100}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [line], "none": true}));
    run(&mut s, "paint.setStroke", json!({"ids": [line], "color": {"c": 0, "m": 0, "y": 0, "k": 100}}));
    run(&mut s, "brush.apply", json!({"name": "Bar", "ids": [line]}));
    run(&mut s, "object.setOverprint", json!({"ids": [line], "stroke": true}));
    let red = |s: &mut Session| ink_at(&plate(s, "postscript", "Red Ink", "medium").0, (100, 100));
    let live = red(&mut s);
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let flattened = red(&mut s);
    assert!((live - 40).abs() <= 3 && (flattened - 20).abs() <= 3, "{live}% Red Ink live and {flattened}% flattened");
}

/// The plates are flattened one by one, and the job warns of it once.
#[test]
fn the_plates_of_a_job_share_one_transparency_warning() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let v = run(&mut s, "file.print", json!({"format": "postscript", "settings": {"output": {"mode": "separations"}}}));
    assert_eq!(v["pages"], 5);
    let flattened = v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("flattened into opaque art")).count();
    assert_eq!(flattened, 1, "{v}");
}

/// Checks the ink of the plates of a PDF job whose composite page is flattened first, at `points`
/// as [`check`] does.
fn check_composite(s: &mut Session, points: &[((u32, u32), Inks<'_>)]) {
    for ink in INKS {
        let page = plate(s, "flattened pdf", ink, "medium").0;
        for (at, inks) in points {
            let want = inks.iter().find(|(name, _)| *name == ink).map_or(0, |(_, percent)| *percent);
            let got = ink_at(&page, *at);
            assert!((got - want).abs() <= 3, "{ink} at {at:?}: {got}%, not {want}%");
        }
    }
}

/// Flattening the composite page keeps a spot ink: alone, under see-through process art, and beside
/// the shadow of its object.
#[test]
fn a_flattened_page_keeps_spot_art_in_its_ink() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check_composite(&mut s, &[((70, 70), &[("Red Ink", 50)]), ((160, 160), &[])]);

    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check_composite(&mut s, &[((40, 40), &[("Red Ink", 100)]), ((90, 90), &[("Red Ink", 50), ("Cyan", 50)]), ((140, 140), &[("Cyan", 50)])]);

    let mut s = session();
    let id = square(&mut s, 20.0, 100.0, red_ink());
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 20, "y": 20, "blur": 0}, "ids": [id]}));
    check_composite(&mut s, &[((70, 70), &[("Red Ink", 100)]), ((180, 20), &[])]);
}

/// A fade to transparent and an opacity mask keep a flattened page's spot art on the plate it has
/// with live transparency.
#[test]
fn a_flattened_page_keeps_fading_and_masked_spot_art_in_its_ink() {
    for masked in [false, true] {
        let mut s = session();
        if masked {
            let art = square(&mut s, 20.0, 160.0, red_ink());
            let mask = square(&mut s, 20.0, 160.0, json!({"color": {"gray": 50}}));
            run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art, mask]}));
        } else {
            let stops = json!([{"offset": 0, "swatch": "Red Ink", "opacity": 100}, {"offset": 1, "swatch": "Red Ink", "opacity": 0}]);
            square(&mut s, 20.0, 160.0, json!({"gradient": {"kind": "linear", "stops": stops}}));
        }
        let live = ink_at(&plate(&mut s, "pdf", "Red Ink", "").0, (100, 100));
        assert!((20..=80).contains(&live), "masked: {masked}: {live}% Red Ink");
        check_composite(&mut s, &[((100, 100), &[("Red Ink", live)])]);
    }
}

/// The spot art of a placed document stays in its ink where the composite page is flattened.
#[test]
fn a_flattened_page_keeps_placed_spot_art_in_its_ink() {
    let dir = Folder::new("placed-art-on-a-flattened-page");
    let file = dir.file("spot.vectorcraft");
    let mut linked = session();
    square(&mut linked, 20.0, 100.0, red_ink());
    square(&mut linked, 80.0, 100.0, red_ink());
    run(&mut linked, "transparency.set", json!({"opacity": 50}));
    save(&mut linked, &file);
    let mut s = session();
    run(&mut s, "file.place", json!({"path": file, "at": [100, 100]}));
    check_composite(&mut s, &[((50, 50), &[("Red Ink", 100)]), ((150, 150), &[("Red Ink", 50)])]);
}

/// The solid fills of `d`: the swatch and tint percentage of each.
fn tints(d: &Document) -> Vec<(Option<String>, i32)> {
    let mut found = vec![];
    d.walk(|n| {
        for item in &n.appearance.items {
            if let AppearanceItem::Fill(f) = item
                && let Paint::Solid { swatch, tint, .. } = &f.paint
            {
                found.push((swatch.clone(), (tint * 100.0).round() as i32));
            }
        }
    });
    found
}

/// A 50% square in a spot ink is a 50% tint of that ink in the files whose transparency is
/// flattened, and after Flatten Transparency.
#[test]
fn a_translucent_spot_square_is_a_tint_of_its_ink_in_flattened_files() {
    let mut s = session();
    let id = square(&mut s, 20.0, 100.0, red_ink());
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let want = [(Some("Red Ink".to_owned()), 50)];
    let file = |v: Value| vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    // Overprints that are discarded don't take the art out of its ink.
    for overprints in ["preserve", "discard"] {
        let eps = file(run(&mut s, "document.exportEps", json!({"overprints": overprints, "previewFormat": "none", "thumbnails": false})));
        assert_eq!(tints(&vectorcraft_eps::import(&eps).unwrap().document), want, "EPS, {overprints}");
    }
    let in_rip = json!({"format": "postscript", "settings": {"output": {"mode": "inRipSeparations"}}});
    let page = file(run(&mut s, "file.print", in_rip));
    assert_eq!(tints(&vectorcraft_eps::import(&page).unwrap().document), want, "In-RIP Separations");
    let old = |overprint: &str| json!({"compatibility": "1.3", "preserveEditing": false, "advanced": {"overprint": overprint}});
    for settings in [json!({"standard": "pdfX1a"}), old("preserve"), old("discard")] {
        let pdf = file(run(&mut s, "document.exportPdf", settings.clone()));
        assert_eq!(tints(&vectorcraft_pdf::import(&pdf).unwrap()), want, "{settings}");
    }
    let v = run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
    assert_eq!(tints(&s.doc().unwrap().doc), want, "{v}");
    assert!(!v["warning"].to_string().contains("spot colors"), "{v}");
}

/// Flattening warns of spot art that goes into process inks: where a blend mode mixes the inks. A
/// mode that works on each ink by itself keeps them apart.
#[test]
fn flattening_warns_of_spot_art_in_process_inks() {
    for (blend, warns) in [("Screen", true), ("Multiply", false)] {
        let mut s = session();
        square(&mut s, 20.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
        square(&mut s, 60.0, 100.0, red_ink());
        run(&mut s, "transparency.set", json!({"blend": blend}));
        let v = run(&mut s, "document.exportEps", json!({"previewFormat": "none", "thumbnails": false}));
        assert_eq!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), warns, "{blend}: {}", v["warnings"]);
    }
}

/// A see-through image placed from a DCS file keeps its spot plate where its page is flattened: its
/// process plates hold none of the spot ink.
#[test]
fn a_flattened_page_keeps_the_spot_plate_of_a_translucent_image() {
    let mut s = session();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let plate = |name: &str, cmyk: [f32; 4]| InkPlate { name: name.into(), cmyk, data: vec![255] };
    let plates = vec![plate("Cyan", [0.0; 4]), plate("Red Ink", [0.0, 0.9, 0.8, 0.0])];
    doc.images.insert("dcs".into(), ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap());
    let image = ImageObject {
        key: "dcs".into(),
        width: 1,
        height: 1,
        xf: Affine::translate((20.0, 20.0)) * Affine::scale(100.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut node = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
    node.opacity = 0.5;
    doc.insert(doc.default_layer(), 0, node).unwrap();
    check_composite(&mut s, &[((70, 70), &[("Cyan", 50), ("Red Ink", 50)]), ((160, 160), &[])]);
}

/// A gradient from one spot ink to another of the same color changes on the plates though it looks
/// like one color: it doesn't flatten to a tint of the first ink.
#[test]
fn a_gradient_between_two_inks_of_one_color_is_no_tint_of_the_first() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Other Red", "color": {"c": 0, "m": 90, "y": 80, "k": 0}, "spot": true}));
    let stops = json!([{"offset": 0, "swatch": "Red Ink"}, {"offset": 1, "swatch": "Other Red"}]);
    let id = square(&mut s, 20.0, 100.0, json!({"gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let v = run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
    let in_spots: Vec<String> = tints(&s.doc().unwrap().doc).into_iter().filter_map(|(swatch, _)| swatch).collect();
    assert_eq!(in_spots, Vec::<String>::new(), "{v}");
    assert!(v["warning"].to_string().contains(SPOTS_IN_PROCESS), "{v}");
}

const SPOTS_IN_PROCESS: &str = "some transparent art in spot colors is written in process colors";

/// The image of a soft shadow holds the spot ink of its object only in files that have spot plates
/// in images, and with Preserve Spot Colors on for raster effects. The other files get a warning.
#[test]
fn files_without_spot_plates_in_images_warn_of_spot_art_in_them() {
    let mut s = session();
    let id = square(&mut s, 60.0, 80.0, red_ink());
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 10, "y": 10, "blur": 8}, "ids": [id]}));
    let eps = |level: u32| ("document.exportEps", json!({"level": level, "previewFormat": "none", "thumbnails": false}));
    let pdf = |output: Value| ("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false, "output": output}));
    let rgb = json!({"conversion": "destination", "destination": vectorcraft_color::cms::SRGB});
    let mut check = |(cmd, p): (&str, Value), warns: bool| {
        let v = run(&mut s, cmd, p.clone());
        assert_eq!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), warns, "{cmd} {p}: {}", v["warnings"]);
    };
    check(eps(3), false);
    check(eps(2), true);
    check(pdf(json!({})), false);
    check(pdf(rgb), true);
    run(&mut s, "document.rasterEffectsSettings", json!({"preserveSpotColors": false}));
    let v = run(&mut s, eps(3).0, eps(3).1);
    assert!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), "{v}");
}

/// An area that mixes a spot ink with process inks goes into process inks, with a warning, in a PDF
/// whose colors are RGB.
#[test]
fn an_rgb_pdf_warns_of_a_flat_mix_of_a_spot_ink_and_process_inks() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let rgb = json!({"conversion": "destination", "destination": vectorcraft_color::cms::SRGB});
    for (output, warns) in [(json!({}), false), (rgb, true)] {
        let v = run(&mut s, "document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false, "output": output}));
        assert_eq!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), warns, "{output}: {}", v["warnings"]);
    }
}

/// The job converts a spot ink to process also in a placed file whose swatch of that name has
/// another color, so flattening has nothing to warn of.
#[test]
fn converting_an_ink_converts_it_in_placed_files() {
    let dir = Folder::new("placed-converted-ink");
    let file = dir.file("spot.vectorcraft");
    let mut linked = Session::new();
    run(&mut linked, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    run(&mut linked, "swatch.new", json!({"name": "Red Ink", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "spot": true}));
    square(&mut linked, 20.0, 100.0, red_ink());
    run(&mut linked, "transparency.set", json!({"opacity": 50}));
    save(&mut linked, &file);
    let mut s = session();
    run(&mut s, "file.place", json!({"path": file, "at": [100, 100]}));
    for converts in [false, true] {
        let output = json!({"mode": "separations", "inks": [{"name": "Red Ink", "convertToProcess": converts}]});
        let settings = json!({"output": output, "advanced": {"flattenerPreset": "medium"}});
        let v = run(&mut s, "file.print", json!({"format": "pdf", "settings": settings}));
        assert_eq!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), !converts, "converts {converts}: {}", v["warnings"]);
    }
}

/// Spot art that multiplies over process art its own color hides on screen still leaves the
/// process ink on its plate.
#[test]
fn spot_art_multiplied_over_an_ink_of_its_own_color_keeps_that_ink() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": {"c": 0, "m": 100, "y": 100, "k": 0}, "spot": true}));
    square(&mut s, 20.0, 100.0, json!({"color": {"c": 0, "m": 0, "y": 100, "k": 0}}));
    square(&mut s, 60.0, 100.0, red_ink());
    run(&mut s, "transparency.set", json!({"blend": "Multiply"}));
    check_composite(&mut s, &[((40, 40), &[("Yellow", 100)]), ((90, 90), &[("Yellow", 100), ("Red Ink", 100)]), ((140, 140), &[("Red Ink", 100)])]);
}
