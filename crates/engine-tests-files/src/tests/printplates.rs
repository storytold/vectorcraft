//! The plates of PostScript separations: transparency is flattened on each plate by itself, so art
//! in a spot ink stays on that ink's plate as it does in a PDF's separations.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{ImageBlob, Node, NodeKind};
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
/// per point, and the answer.
fn plate(s: &mut Session, format: &str, ink: &str, flattener: &str) -> (Rendered, Value) {
    let inks = INKS.map(|name| json!({"name": name, "print": name == ink}));
    let settings = json!({"media": "custom", "width": 200, "height": 200, "autoRotate": false, "output": {"mode": "separations", "inks": inks}});
    let mut p = json!({"format": format, "settings": settings});
    if format == "postscript" {
        p["flattenerPreset"] = json!(flattener);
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
    let paper = json!({"c": 0, "m": 0, "y": 0, "k": 0});
    let stops = json!([{"offset": 0, "color": paper}, {"offset": 0.5, "color": paper}, {"offset": 1, "swatch": "Red Ink"}]);
    square(&mut s, 50.0, 130.0, json!({"gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "object.setOverprint", json!({"fill": true}));
    square(&mut s, 140.0, 50.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let red = plate(&mut s, "postscript", "Red Ink", "medium").0;
    let (over, beside) = (ink_at(&red, (70, 70)), ink_at(&red, (70, 120)));
    assert!(over >= 95, "{over}% Red Ink where the gradient is over the square");
    assert!(beside <= 3, "{beside}% Red Ink beside the square");
}

/// An overprinting gradient leaves the ink under its paper white parts and replaces it where it
/// prints, the same where it is flattened as where it stays live.
#[test]
fn an_overprinting_gradient_replaces_the_ink_under_it_only_where_it_prints() {
    let paper = json!({"c": 0, "m": 0, "y": 0, "k": 0});
    let ends_white = json!([{"offset": 0, "swatch": "Red Ink"}, {"offset": 1, "color": paper}]);
    let starts_white = json!([{"offset": 0, "color": paper}, {"offset": 1, "swatch": "Red Ink"}]);
    let holds_white = json!([{"offset": 0, "color": paper}, {"offset": 0.5, "color": paper}, {"offset": 1, "swatch": "Red Ink"}]);
    // The stops, where the gradient runs from and to across the page, and the places the paper
    // white and the ink of the gradient cover the solid ink.
    for (stops, (from, to), white, inked) in
        [(starts_white, (100.0, 160.0), 80, 130), (ends_white, (70.0, 130.0), 150, 100), (holds_white, (50.0, 170.0), 90, 140)]
    {
        let mut s = session();
        square(&mut s, 50.0, 120.0, red_ink());
        let id = square(&mut s, 50.0, 130.0, json!({"gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "object.setOverprint", json!({"fill": true}));
        s.edit("Place Gradient", |d, _| {
            let fill = d.node_mut(vectorcraft_doc::NodeId(id)).and_then(|n| n.appearance.fill_mut());
            let Some(vectorcraft_color::Paint::Gradient(g)) = fill.map(|f| &mut f.paint) else { panic!("a gradient fill") };
            g.geom = Some(vectorcraft_color::GradientGeom::fit(vectorcraft_color::GradientKind::Linear, Rect::new(from, 50.0, to, 180.0), 0.0));
            Ok(())
        })
        .unwrap();
        let at = |s: &mut Session| {
            let red = plate(s, "postscript", "Red Ink", "medium").0;
            [white, inked].map(|x| ink_at(&red, (x, 100)))
        };
        let live = at(&mut s);
        // See-through art on another ink, over a corner of the gradient, flattens both.
        square(&mut s, 160.0, 30.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let flattened = at(&mut s);
        assert!(live[0] >= 97 && (30..=70).contains(&live[1]), "{stops}: {live:?}% Red Ink live");
        for (live, flattened) in live.into_iter().zip(flattened) {
            assert!((live - flattened).abs() <= 3, "{stops}: {live}% Red Ink live and {flattened}% flattened");
        }
    }
}

/// An artboard that holds only fully transparent art adds no sheet for any ink with Skip Blank
/// Artboards, in the job, its preview and its page limit.
#[test]
fn skip_blank_leaves_out_an_artboard_of_fully_transparent_art() {
    let mut s = session();
    run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
    square(&mut s, 20.0, 100.0, red_ink());
    let clear = square(&mut s, 50.0, 100.0, black());
    run(&mut s, "transparency.set", json!({"opacity": 0}));
    run(&mut s, "object.move", json!({"ids": [clear], "dx": 300, "dy": 0}));
    let settings = json!({"skipBlank": true, "output": {"mode": "separations"}});
    let sheets = |settings: &Value| json!({"format": "postscript", "settings": settings});
    let shown = run(&mut s, "print.preview", sheets(&settings));
    let v = run(&mut s, "file.print", sheets(&settings));
    // Red Ink prints on the first artboard alone, with a sheet for every ink of the job.
    let all = run(&mut s, "file.print", sheets(&json!({"output": {"mode": "separations"}})));
    let pages = v["pages"].as_u64().unwrap();
    assert!(pages > 0);
    assert_eq!(all["pages"].as_u64(), Some(2 * pages));
    assert_eq!(shown["pages"], v["pages"]);
    let mut limited = sheets(&settings);
    limited["maxPages"] = json!(pages);
    let limited = run(&mut s, "file.print", limited);
    assert!(limited["dataBase64"].is_string(), "{limited}");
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

/// Makes the art brush Bar of `art` that keeps the art's own colors. The default colorization of an
/// art brush, Tints, paints its solid colors as tints of the stroke color.
fn own_colors_brush(s: &mut Session, art: u64) {
    let params = json!({"colorization": {"method": "none"}});
    run(s, "brush.new", json!({"type": "art", "name": "Bar", "ids": [art], "params": params}));
}

/// The art of a brush takes each plate's ink where the stroke is see-through.
#[test]
fn a_translucent_brushed_stroke_stays_in_the_ink_of_its_brush() {
    let mut s = session();
    let art = square(&mut s, 0.0, 40.0, red_ink());
    own_colors_brush(&mut s, art);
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
    own_colors_brush(&mut s, art);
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

/// A horizontal line of 160 pt over a Red Ink square, stroked with an art brush made of a square of
/// 40 pt with the overprinting fill `fill`. The stroke itself doesn't overprint. → the line.
fn line_with_overprinting_art(s: &mut Session, fill: Value) -> u64 {
    let art = square(s, 0.0, 40.0, fill);
    run(s, "object.setOverprint", json!({"ids": [art], "fill": true}));
    run(s, "brush.new", json!({"type": "art", "name": "Bar", "ids": [art]}));
    run(s, "edit.clear", json!({}));
    square(s, 20.0, 100.0, red_ink());
    let line = run(s, "shape.line", json!({"x1": 20, "y1": 100, "x2": 180, "y2": 100}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"ids": [line], "none": true}));
    run(s, "paint.setStroke", json!({"ids": [line], "color": {"c": 0, "m": 0, "y": 0, "k": 100}}));
    run(s, "brush.apply", json!({"name": "Bar", "ids": [line]}));
    line
}

/// Brush art that overprints by itself, in a stroke that doesn't, leaves the ink under the paper
/// white part of its gradient as it is, where the stroke is flattened as where it stays live, also
/// when the stroke is see-through.
#[test]
fn overprinting_brush_art_keeps_the_ink_below_it_where_its_stroke_is_flattened() {
    let mut s = session();
    // The first 40% of the line, 20 to 84 pt, is paper white.
    let paper = |offset: f64| json!({"offset": offset, "color": {"c": 0, "m": 0, "y": 0, "k": 0}});
    let stops = json!([paper(0.0), paper(0.4), {"offset": 1, "swatch": "Red Ink"}]);
    let line = line_with_overprinting_art(&mut s, json!({"gradient": {"kind": "linear", "stops": stops}}));
    let red = |s: &mut Session| ink_at(&plate(s, "postscript", "Red Ink", "medium").0, (40, 100));
    let live = red(&mut s);
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let flattened = red(&mut s);
    assert!(live >= 95 && flattened >= 95, "{live}% Red Ink live and {flattened}% flattened");
    let items = &s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(line)).unwrap().appearance.items;
    let stroke = items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))).unwrap();
    run(&mut s, "transparency.set", json!({"ids": [line], "item": stroke, "opacity": 50}));
    let see_through = red(&mut s);
    assert!(see_through >= 95, "{see_through}% Red Ink under a see-through stroke");
}

/// A flattener preset without Preserve Overprints drops the overprints of brush art too, also in a
/// placed document.
#[test]
fn a_preset_that_drops_overprints_drops_those_of_brush_art() {
    let dir = Folder::new("brush-art-on-plates");
    let file = dir.file("brush.vectorcraft");
    let mut own = session();
    line_with_overprinting_art(&mut own, black());
    save(&mut own, &file);
    let mut placed = session();
    run(&mut placed, "file.place", json!({"path": file, "at": [100, 100]}));
    for (mut s, case) in [(own, "own art"), (placed, "placed art")] {
        run(&mut s, "flattener.presets.save", json!({"name": "Knockout", "options": {"preserveOverprints": false}}));
        let mut red = |preset: &str| ink_at(&plate(&mut s, "postscript", "Red Ink", preset).0, (80, 115));
        assert_eq!((red("medium"), red("Knockout")), (100, 0), "{case}");
    }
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
