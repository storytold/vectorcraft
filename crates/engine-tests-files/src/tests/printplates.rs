//! The plates of PostScript separations: the process inks are composited together on one page, and the
//! plate of each spot ink is flattened by itself, so art in a spot ink stays on that ink's plate as it
//! does in a PDF's separations. The spot inks of a composite page that is flattened first, and of the
//! files whose transparency is flattened, too.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::separated::{InkPlate, Separated};
use vectorcraft_doc::{AppearanceItem, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};
use vectorcraft_flatten::testing::{KEPT_SEEN, regions_made};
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
/// per point, and the answer. `flattener` flattens the plates of "postscript" and the composite page
/// of "flattened pdf"; "pdf" keeps its transparency.
fn plate(s: &mut Session, format: &str, ink: &str, flattener: &str) -> (Rendered, Value) {
    plate_among(s, &INKS, format, ink, flattener)
}

/// [`plate`] of a document with these `inks`.
fn plate_among(s: &mut Session, inks: &[&str], format: &str, ink: &str, flattener: &str) -> (Rendered, Value) {
    let (page, v) = page_among(s, inks, format, ink, flattener);
    let origin = page.artboards[0].rect.origin();
    let drawn = Renderer::new().render_region(&page, Rect::from_origin_size(origin, (200.0, 200.0)), 1.0, true);
    (drawn, v)
}

/// The art that [`plate_among`] draws, as it is read from the file, and the answer.
fn page_among(s: &mut Session, inks: &[&str], format: &str, ink: &str, flattener: &str) -> (Document, Value) {
    let inks: Vec<Value> = inks.iter().map(|name| json!({"name": name, "print": *name == ink})).collect();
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
    (page, v)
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

/// A written black plate shows the backdrop where an inkless overprint knocks out a group member.
#[test]
fn an_inkless_overprint_knocks_out_on_the_written_plates() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Knockout};

    let mut s = session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut rect = |width, color| {
        Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, width, 100.0)),
            Appearance::basic(Paint::solid(color), Paint::None, 0.0),
        )
    };
    let backdrop = rect(200.0, Color::cmyk(0.0, 0.0, 0.0, 0.5));
    let member = rect(120.0, Color::cmyk(0.0, 0.0, 0.0, 0.8));
    let mut overprint = rect(80.0, Color::cmyk(0.0, 0.0, 1.0, 0.0));
    overprint.appearance.fill_mut().unwrap().overprint = true;
    overprint.opacity = 0.3;
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member), Arc::new(overprint)]);
    group.knockout = Knockout::On;
    let layer = doc.default_layer();
    doc.insert(layer, 0, backdrop).unwrap();
    doc.insert(layer, 1, group).unwrap();

    for format in ["postscript", "pdf"] {
        let printed = plate(&mut s, format, "Black", "medium").0;
        for (x, want) in [(40, 50), (100, 80)] {
            let got = ink_at(&printed, (x, 50));
            assert!((got - want).abs() <= 3, "{format} at {x}: got {got}%, expected {want}%");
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

/// A translucent process color lightens the spot ink under it on the plate of that ink.
#[test]
fn process_art_over_spot_art_blends_on_each_plate() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, red_ink());
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    check(&mut s, &[((40, 40), &[("Red Ink", 100)]), ((90, 90), &[("Red Ink", 50), ("Cyan", 50)]), ((140, 140), &[("Cyan", 50)])]);
}

/// The pieces that an effect cuts a gradient mesh into, under translucent art and over it, print the
/// same amounts on a flattened plate as on one with live transparency.
#[test]
fn flattened_pieces_of_a_mesh_keep_the_inks_they_mix() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
    for under in [true, false] {
        let mut s = session();
        square(&mut s, 40.0, 60.0, json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let bounds = craft_geom::shapes::rectangle(Rect::new(20.0, 60.0, 180.0, 120.0));
        let mut mesh = GradientMesh::for_path(&bounds, 1, 1, Color::cmyk(1.0, 0.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        for row in 0..=1 {
            let i = mesh.idx(row, 0);
            mesh.points[i].set_paint(&Paint::Solid { color: Color::cmyk(0.0, 0.9, 0.8, 0.0), swatch: Some("Red Ink".into()), tint: 1.0 });
        }
        let mut node = Node::new(doc.alloc_id(), NodeKind::Mesh(mesh));
        let params = json!({"offset": 1});
        node.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        doc.insert(doc.default_layer(), if under { 0 } else { usize::MAX }, node).unwrap();

        let points = [(50, 80), (90, 80), (120, 110), (165, 110)];
        for ink in INKS {
            let (flat, v) = plate(&mut s, "flattened pdf", ink, "medium");
            let live = plate(&mut s, "pdf", ink, "medium").0;
            let [flat, live] = [flat, live].map(|page| points.map(|at| ink_at(&page, at)));
            assert!(flat.iter().zip(live).all(|(a, b)| (a - b).abs() <= 4), "under {under}, {ink}: {flat:?}, not {live:?}");
            if ink == "Red Ink" {
                let covered = if under { 30..=50 } else { 60..=100 };
                assert!(covered.contains(&flat[0]) && flat[3] < 25, "under {under}: {flat:?}");
            }
            assert!(!v["warnings"].to_string().contains("spot"), "under {under}, {ink}: {}", v["warnings"]);
        }
    }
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

/// An artboard where only Crop Marks around unpainted art draw prints with Skip Blank Artboards:
/// around a path, around a group of one, and around the frame of empty area type. With hidden Crop
/// Marks the artboard is blank. It is also blank where the marks fall outside the artboard, or where
/// an opacity mask or clipping path hides them.
#[test]
fn skip_blank_keeps_an_artboard_with_crop_marks_around_unpainted_art() {
    let (within, beyond) = (Rect::new(350.0, 50.0, 450.0, 150.0), Rect::new(250.0, -50.0, 550.0, 250.0));
    for (holder, area, visible, pages) in [
        ("path", within, true, 2),
        ("group", within, true, 2),
        ("type frame", within, true, 2),
        ("path", within, false, 1),
        ("path", beyond, true, 1),
        ("group", beyond, true, 1),
        ("type frame", beyond, true, 1),
        ("masked path", within, true, 1),
        ("masked group", within, true, 1),
        ("clipped path", within, true, 1),
    ] {
        let mut s = session();
        run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
        square(&mut s, 20.0, 100.0, black());
        s.edit("Add unpainted art", |d, _| {
            let shape = craft_geom::shapes::rectangle(area);
            let marks = vec![vectorcraft_doc::Effect { id: "cropMarks".into(), params: json!({}), visible }];
            let look = vectorcraft_doc::Appearance { items: vec![], effects: marks, ..Default::default() };
            let bare = Node::path(d.alloc_id(), shape.clone(), vectorcraft_doc::Appearance { items: vec![], ..Default::default() });
            // The mask shows the area without the marks around it.
            let shows = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::WHITE), Paint::None, 0.0);
            let mask = Node::path(d.alloc_id(), shape.clone(), shows);
            let mask = holder.starts_with("masked").then(|| Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let n = match holder {
                "path" | "masked path" => Node::path(bare.id, shape, look),
                "clipped path" => {
                    let clip = craft_geom::shapes::rectangle(Rect::new(360.0, 60.0, 440.0, 140.0));
                    let mut clip = Node::path(d.alloc_id(), clip, vectorcraft_doc::Appearance { items: vec![], ..Default::default() });
                    clip.set_clipping_path(true);
                    let marked = Node::path(bare.id, shape, look);
                    let children = vec![std::sync::Arc::new(clip), std::sync::Arc::new(marked)];
                    Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
                }
                "group" | "masked group" => {
                    let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(bare)]);
                    group.appearance = look.into();
                    group
                }
                _ => {
                    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
                    t.kind = vectorcraft_doc::text::TextKind::Area { frame: shape };
                    t.type_path_paint = Some(Box::new(look));
                    Node::new(bare.id, NodeKind::Text(Box::new(t)))
                }
            };
            let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
            layer.children_mut().unwrap().push(std::sync::Arc::new(n.with_mask(mask)));
            Ok(())
        })
        .unwrap();
        let v = run(&mut s, "print.preview", json!({"format": "pdf", "settings": {"skipBlank": true}}));
        assert_eq!(v["pages"].as_u64(), Some(pages), "{holder} at {area:?}, visible: {visible}");
    }
}

/// Crop Marks inside a symbol or repeat, and those on the copies that a Transform effect makes, print
/// with Skip Blank Artboards where their lines are: an artboard with the lines prints, and one between
/// the lines around larger art is blank. The marks around art in a scaled instance keep their size.
#[test]
fn skip_blank_counts_crop_marks_inside_an_object_where_their_lines_are() {
    let (within, beyond) = (Rect::new(350.0, 50.0, 450.0, 150.0), Rect::new(250.0, -50.0, 550.0, 250.0));
    let beside = Rect::new(285.0, 50.0, 297.0, 150.0);
    // The marks end 27 pt from the art, at x = 287. Marks scaled by 3 would end at x = 341.
    let short = Rect::new(200.0, 50.0, 260.0, 150.0);
    for kind in ["symbol", "scaled symbol", "nested symbol", "repeat", "copies", "copies of a group"] {
        for (area, pages) in [(within, 2), (beyond, 1), (beside, 2), (short, 1)] {
            // The second copy of the repeat is on the artboard in these two.
            if kind == "repeat" && (area == beside || area == short) {
                continue;
            }
            let mut s = session();
            if area == beside {
                // The empty artboard is checked before the one the marks reach.
                run(&mut s, "artboard.new", json!({"x": 2000, "y": 0, "width": 200, "height": 200}));
            }
            run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
            square(&mut s, 20.0, 100.0, black());
            let copied = kind.starts_with("copies");
            // Each symbol starts at the size that places it on the area after scaling. The copies
            // start above the artboards, and the second copy is on the area.
            let shape = match kind {
                "scaled symbol" => Rect::new(area.x0 * 2.0, area.y0 * 2.0, area.x1 * 2.0, area.y1 * 2.0),
                "nested symbol" => Rect::new(area.x0 / 3.0, area.y0 / 3.0, area.x1 / 3.0, area.y1 / 3.0),
                _ if copied => Rect::new(area.x0, area.y0 - 1000.0, area.x1, area.y1 - 1000.0),
                _ => area,
            };
            let made = json!({"x": shape.x0, "y": shape.y0, "width": shape.width(), "height": shape.height()});
            let path = run(&mut s, "shape.rectangle", made)["id"].clone();
            let marked = if kind == "copies of a group" { run(&mut s, "object.group", json!({"ids": [path]}))["id"].clone() } else { path.clone() };
            let (path, marked) = (NodeId(path.as_u64().unwrap()), NodeId(marked.as_u64().unwrap()));
            s.edit("Leave only the marks", |d, _| {
                d.node_mut(path).unwrap().appearance.items.clear();
                let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
                let effects = &mut d.node_mut(marked).unwrap().appearance.effects;
                effects.push(effect("cropMarks", json!({})));
                if copied {
                    effects.push(effect("distort.transform", json!({"moveV": 1000, "copies": 1})));
                }
                Ok(())
            })
            .unwrap();
            if kind.ends_with("symbol") {
                let mut instance = run(&mut s, "symbol.new", json!({"name": "Marked", "ids": [marked.0]}))["id"].as_u64().unwrap();
                if kind == "nested symbol" {
                    instance = run(&mut s, "symbol.new", json!({"name": "Nested", "ids": [instance]}))["id"].as_u64().unwrap();
                }
                let scale = match kind {
                    "scaled symbol" => 0.5,
                    "nested symbol" => 3.0,
                    _ => 1.0,
                };
                s.edit("Scale the instance", |d, _| {
                    let NodeKind::SymbolInstance { xf, .. } = &mut d.node_mut(NodeId(instance)).unwrap().kind else {
                        panic!("the instance of the symbol")
                    };
                    *xf = Affine::scale(scale) * *xf;
                    Ok(())
                })
                .unwrap();
            }
            if kind == "repeat" {
                run(&mut s, "object.repeat.grid", json!({"ids": [marked.0], "rows": 1, "cols": 2, "hSpacing": 100}));
            }
            let v = run(&mut s, "print.preview", json!({"format": "pdf", "settings": {"skipBlank": true}}));
            assert_eq!(v["pages"].as_u64(), Some(pages), "{kind} at {area:?}");
        }
    }
}

#[test]
fn skip_blank_keeps_pages_reached_only_by_rotated_symbol_crop_marks() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, black());
    // A 20 pt square rotated 45 degrees about its corner at (345, 100) spans
    // x = 345 ± 20/√2 (about 330.86 to 359.14) and y = 100 to 100 + 40/√2
    // (about 128.28). The marks are upright around that box: the horizontal
    // ones at its bottom edge run 9 to 27 pt out from its sides, x = 303.86
    // to 321.86 and 368.14 to 386.14 at y = 128.28.
    // Both pages meet these lines and lie outside the square's box.
    run(&mut s, "artboard.new", json!({"x": 365, "y": 119, "width": 15, "height": 16}));
    run(&mut s, "artboard.new", json!({"x": 310, "y": 119, "width": 15, "height": 16}));
    s.edit("Place a rotated symbol with Crop Marks", |d, _| {
        let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let marks = vectorcraft_doc::Effect { id: "cropMarks".into(), params: json!({}), visible: true };
        let look = vectorcraft_doc::Appearance { items: vec![], effects: vec![marks], ..Default::default() };
        let art = std::sync::Arc::new(Node::path(d.alloc_id(), shape, look));
        let symbol = String::from("Marked");
        d.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art, dynamic: false });
        let xf = Affine::translate((345.0, 100.0)) * Affine::rotate(std::f64::consts::FRAC_PI_4);
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf });
        let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
        layer.children_mut().unwrap().push(std::sync::Arc::new(instance));
        Ok(())
    })
    .unwrap();
    let v = run(&mut s, "print.preview", json!({"format": "pdf", "settings": {"skipBlank": true}}));
    assert_eq!(v["pages"].as_u64(), Some(3));
}

#[test]
fn skip_blank_counts_a_flood_between_marked_copies() {
    for flood in [false, true] {
        let mut s = session();
        run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
        square(&mut s, 20.0, 100.0, black());
        let path = square(&mut s, 240.0, 20.0, black());
        let group = run(&mut s, "object.group", json!({"ids": [path]}))["id"].as_u64().unwrap();
        s.edit("Set the effects of the group", |d, _| {
            let effects = &mut d.node_mut(NodeId(group)).unwrap().appearance.effects;
            let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
            effects.push(effect("cropMarks", json!({})));
            effects.push(effect("distort.transform", json!({"moveH": 320, "moveV": -200, "copies": 1})));
            if flood {
                let xml = r#"<filter id="f" filterUnits="userSpaceOnUse" x="220" y="20" width="400" height="280">
                    <feFlood x="220" y="20" width="400" height="280"/>
                </filter>"#;
                effects.push(effect("svg.filter", json!({"xml": xml})));
            }
            Ok(())
        })
        .unwrap();
        let v = run(&mut s, "print.preview", json!({"format": "pdf", "settings": {"skipBlank": true}}));
        assert_eq!(v["pages"].as_u64(), Some(if flood { 2 } else { 1 }), "flood: {flood}");
    }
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

/// The process inks and the spot ink are flattened apart from each other, and the job warns of it once.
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

/// The plates hold the same outlines in other colors, so the regions that these cut each other into are made
/// only once: for the page of the process inks and the plate of the spot ink, and also for process plates
/// that are flattened one by one because art overprints.
#[test]
fn the_plates_of_a_job_share_the_regions_of_their_art() {
    // Jobs that print at the same time share the regions that they keep, so the art of each lies in another place.
    let made = |start: f64, overprint: bool, printed: &[&str]| {
        let mut s = session();
        let fill = || json!({"color": {"c": 80, "m": 40, "y": 20, "k": 10}});
        for x in [start, start + 42.25] {
            square(&mut s, x, 57.5, fill());
            run(&mut s, "transparency.set", json!({"opacity": 50}));
        }
        let apart = square(&mut s, 160.0, 20.0, fill());
        run(&mut s, "object.setOverprint", json!({"ids": [apart], "fill": overprint}));
        let inks: Vec<Value> = INKS.iter().map(|name| json!({"name": name, "print": printed.contains(name)})).collect();
        let before = regions_made();
        let v = run(&mut s, "file.print", json!({"format": "postscript", "settings": {"output": {"mode": "separations", "inks": inks}}}));
        (v["pages"].as_u64(), regions_made() - before)
    };
    for (overprint, [one, all], printed) in [(false, [41.375, 37.625], &INKS[..]), (true, [33.875, 45.125], &INKS[..4])] {
        let (pages, times) = made(one, overprint, &["Cyan"]);
        assert_eq!(pages, Some(1));
        assert_ne!(times, 0, "overprint {overprint}: the squares cut each other into regions");
        assert_eq!(made(all, overprint, printed), (Some(printed.len() as u64), times), "overprint {overprint}");
    }
}

/// The process inks of a job are composited together on one page that is flattened once, and print what
/// the plates of a PDF with live transparency do. Art in a spot ink covers the process inks under it. Each
/// process plate is flattened by itself where its overprints depend on its ink, and where the preset keeps
/// alpha.
#[test]
fn the_process_plates_of_a_job_are_flattened_once() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, json!({"color": {"c": 50, "m": 50, "y": 0, "k": 20}}));
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 50, "m": 0, "y": 60, "k": 20}}));
    run(&mut s, "transparency.set", json!({"blend": "multiply"}));
    square(&mut s, 30.0, 20.0, red_ink());
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    square(&mut s, 100.0, 15.0, red_ink());
    // Two opaque squares apart from the other art.
    square(&mut s, 2.0, 10.0, black());
    let apart = square(&mut s, 170.0, 20.0, json!({"color": {"c": 80, "m": 40, "y": 20, "k": 10}}));
    check(
        &mut s,
        &[
            ((7, 7), &[("Black", 100)]),
            ((25, 25), &[("Cyan", 50), ("Magenta", 50), ("Black", 20)]),
            ((40, 40), &[("Cyan", 25), ("Magenta", 25), ("Black", 10), ("Red Ink", 50)]),
            ((90, 90), &[("Cyan", 75), ("Magenta", 50), ("Yellow", 60), ("Black", 36)]),
            ((107, 107), &[("Red Ink", 100)]),
            ((140, 140), &[("Cyan", 50), ("Yellow", 60), ("Black", 20)]),
            ((180, 180), &[("Cyan", 80), ("Magenta", 40), ("Yellow", 20), ("Black", 10)]),
        ],
    );

    // How many objects the flattener looks at for a job that prints the inks `printed`.
    let looked_at = |s: &mut Session, preset: &str, printed: &[&str]| {
        let inks: Vec<Value> = INKS.iter().map(|name| json!({"name": name, "print": printed.contains(name)})).collect();
        let settings = json!({"output": {"mode": "separations", "inks": inks}});
        KEPT_SEEN.with_borrow_mut(Vec::clear);
        let v = run(s, "file.print", json!({"format": "postscript", "flattenerPreset": preset, "settings": settings}));
        assert_eq!(v["pages"].as_u64(), Some(printed.len() as u64), "{preset}: {v}");
        KEPT_SEEN.take().len()
    };
    run(&mut s, "flattener.presets.save", json!({"name": "Knockout", "options": {"preserveOverprints": false}}));
    run(&mut s, "flattener.presets.save", json!({"name": "Alpha", "options": {"preserveAlpha": true}}));
    for (overprint, preset, times) in [(false, "medium", 1), (false, "Alpha", 4), (true, "medium", 4), (true, "Knockout", 1)] {
        run(&mut s, "object.setOverprint", json!({"ids": [apart], "fill": overprint}));
        let one = looked_at(&mut s, preset, &["Cyan"]);
        let all = looked_at(&mut s, preset, &INKS[..4]);
        assert_ne!(one, 0, "{preset}, overprint {overprint}: the opaque squares are looked at");
        assert_eq!(all, times * one, "{preset}, overprint {overprint}");
    }
}

/// Checks the ink of the plates that `format` prints from flattened art, at `points` as [`check`] does.
fn check_flattened(s: &mut Session, format: &str, points: &[((u32, u32), Inks<'_>)]) {
    for ink in INKS {
        let page = plate(s, format, ink, "medium").0;
        for (at, inks) in points {
            let want = inks.iter().find(|(name, _)| *name == ink).map_or(0, |(_, percent)| *percent);
            let got = ink_at(&page, *at);
            assert!((got - want).abs() <= 3, "{format}: {ink} at {at:?}: {got}%, not {want}%");
        }
    }
}

/// Checks the ink of the plates of a PDF job whose composite page is flattened first, at `points`
/// as [`check`] does.
fn check_composite(s: &mut Session, points: &[((u32, u32), Inks<'_>)]) {
    check_flattened(s, "flattened pdf", points);
}

/// `percents` of cyan, magenta, yellow and black.
fn process(percents: [i32; 4]) -> Vec<(&'static str, i32)> {
    INKS.into_iter().zip(percents).collect()
}

/// A selected square over 60..160 pt in dark red, which the mode `blend` mixes with the art below it.
fn blending_square(s: &mut Session, blend: &str) {
    square(s, 60.0, 100.0, json!({"color": {"c": 0, "m": 100, "y": 100, "k": 60}}));
    run(s, "transparency.set", json!({"blend": blend}));
}

/// Hue, Saturation, Color and Luminosity blend cyan, magenta and yellow together, as the red, green and
/// blue that they absorb. Black is that of the art below, and that of the art above with Luminosity. The
/// PostScript plates and those of a flattened composite page agree.
#[test]
fn nonseparable_modes_blend_the_process_inks_together() {
    for (blend, blended) in
        [("hue", [0, 54, 54, 30]), ("saturation", [100, 11, 11, 30]), ("color", [0, 54, 54, 30]), ("luminosity", [100, 57, 57, 60])]
    {
        let mut s = session();
        square(&mut s, 20.0, 100.0, json!({"color": {"c": 80, "m": 20, "y": 20, "k": 30}}));
        blending_square(&mut s, blend);
        let (below, blended) = (process([80, 20, 20, 30]), process(blended));
        for format in ["postscript", "flattened pdf"] {
            check_flattened(&mut s, format, &[((40, 40), below.as_slice()), ((90, 90), blended.as_slice())]);
        }
    }
}

/// A job whose process plates are flattened one by one warns once when art that prints blends with a mode
/// that mixes the inks. A job with one page for these inks does not, nor does one whose modes blend each
/// ink alone anyway, whose art with such a mode is see-through or off the artboard, or whose opacity mask
/// holds the mode.
#[test]
fn process_plates_flattened_one_by_one_warn_of_modes_that_mix_the_inks() {
    for (what, blend, preset, overprint, warned) in [
        ("one page", "color", "medium", false, 0),
        ("an overprint", "color", "medium", true, 1),
        ("a dropped overprint", "color", "Knockout", true, 0),
        ("alpha", "hue", "Alpha", false, 1),
        ("a mode of each ink", "multiply", "medium", true, 0),
        ("see-through", "color", "medium", true, 0),
        ("off the artboard", "color", "medium", true, 0),
        ("an opacity mask", "color", "medium", true, 0),
        ("a symbol", "color", "medium", true, 1),
    ] {
        let mut s = session();
        run(&mut s, "flattener.presets.save", json!({"name": "Knockout", "options": {"preserveOverprints": false}}));
        run(&mut s, "flattener.presets.save", json!({"name": "Alpha", "options": {"preserveAlpha": true}}));
        let below = square(&mut s, 20.0, 100.0, json!({"color": {"c": 80, "m": 20, "y": 20, "k": 30}}));
        run(&mut s, "object.setOverprint", json!({"ids": [below], "fill": overprint}));
        let start = if what == "off the artboard" { 300.0 } else { 60.0 };
        let above = square(&mut s, start, 100.0, json!({"color": {"c": 0, "m": 100, "y": 100, "k": 60}}));
        run(&mut s, "transparency.set", json!({"blend": blend}));
        match what {
            "see-through" => drop(run(&mut s, "transparency.set", json!({"opacity": 0}))),
            "an opacity mask" => {
                let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let node = doc.node_mut(NodeId(above)).unwrap();
                let art = node.clone();
                node.blend = Default::default();
                node.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            }
            "a symbol" => drop(run(&mut s, "symbol.new", json!({"name": "Blended"}))),
            _ => {}
        }
        let v =
            run(&mut s, "file.print", json!({"format": "postscript", "flattenerPreset": preset, "settings": {"output": {"mode": "separations"}}}));
        let warnings = v["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("Luminosity")).count(), warned, "{what}: {v}");
    }
}

/// Art in a spot ink prints none of the process inks, so with Color it leaves the cyan, magenta and yellow
/// below it gray. It covers the art below it on the plate of its ink.
#[test]
fn spot_art_with_a_nonseparable_mode_blends_as_white_with_the_process_inks() {
    let mut s = session();
    square(&mut s, 20.0, 100.0, json!({"color": {"c": 80, "m": 20, "y": 20, "k": 30}}));
    square(&mut s, 60.0, 100.0, red_ink());
    run(&mut s, "transparency.set", json!({"blend": "color"}));
    let mut blended = process([38, 38, 38, 30]);
    blended.push(("Red Ink", 100));
    check_flattened(&mut s, "postscript", &[((40, 40), process([80, 20, 20, 30]).as_slice()), ((90, 90), blended.as_slice())]);
}

/// See-through gradients that are flattened to an image hold the amounts of all process inks, also where art
/// blends with them: the plates are made from that one image.
#[test]
fn art_flattened_to_an_image_keeps_its_process_inks() {
    for (blend, blended) in [("normal", [26, 56, 66, 48]), ("color", [26, 25, 35, 35])] {
        let mut s = session();
        square(&mut s, 20.0, 100.0, json!({"color": {"c": 80, "m": 20, "y": 20, "k": 30}}));
        cross_gradients(&mut s);
        blending_square(&mut s, blend);
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let page = page_among(&mut s, &INKS, "postscript", "Cyan", "medium").0;
        assert!(!page.images.is_empty(), "{blend}: the plate has no image");
        let blended = process(blended);
        for format in ["postscript", "flattened pdf"] {
            check_flattened(&mut s, format, &[((90, 90), blended.as_slice())]);
        }
    }
}

/// Art blends with the process inks that an image prints: the amounts of a CMYK image, and the separated
/// pixels of an RGB image. The part of the image that no art covers prints as it is.
#[test]
fn art_blends_with_the_process_inks_of_an_image() {
    let teal = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![204, 51, 51, 77]).unwrap();
    let mut png = vec![];
    image::RgbImage::from_pixel(1, 1, image::Rgb([40, 160, 170])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    for (kind, blob) in [("CMYK", ImageBlob::cmyk_tiff(&teal).unwrap()), ("RGB", ImageBlob::png(png))] {
        let mut s = session();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.images.insert("teal".into(), blob);
        let xf = Affine::translate((20.0, 20.0)) * Affine::scale(100.0);
        let image = ImageObject { key: "teal".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        let node = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        doc.insert(doc.default_layer(), 0, node).unwrap();
        blending_square(&mut s, "color");
        for ink in INKS {
            let [postscript, pdf] = ["postscript", "flattened pdf"].map(|format| {
                let page = plate(&mut s, format, ink, "medium").0;
                [(40, 40), (90, 90)].map(|at| ink_at(&page, at))
            });
            for (got, want) in postscript.into_iter().zip(pdf) {
                assert!((got - want).abs() <= 3, "{kind}, {ink}: PostScript has {postscript:?}% and the flattened PDF {pdf:?}%");
            }
            if ink == "Cyan" {
                let [image, blended] = postscript;
                assert!(image > 60 && blended < 4, "{kind}: {postscript:?}% cyan");
            }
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

/// Art that overprints keeps the inks below it on a page that is flattened for see-through art
/// elsewhere: a spot ink, cyan, black and a pattern. Art that doesn't overprint knocks out, and so does
/// white with Discard White Overprint.
#[test]
fn a_flattened_page_keeps_the_ink_under_overprinting_art() {
    let cyan = || json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}});
    for overprint in [true, false] {
        let mut s = session();
        let tile = square(&mut s, 0.0, 10.0, red_ink());
        run(&mut s, "object.pattern.make", json!({"name": "Tile", "edit": false}));
        run(&mut s, "select.set", json!({"ids": [tile]}));
        run(&mut s, "edit.clear", json!({}));
        square(&mut s, 0.0, 200.0, json!({"color": {"c": 0, "m": 0, "y": 100, "k": 0}}));
        let white = json!({"color": {"c": 0, "m": 0, "y": 0, "k": 0}});
        let fills = [red_ink(), cyan(), black(), json!({"swatch": "Tile"}), white];
        for (x, fill) in [5.0, 35.0, 65.0, 95.0, 125.0].into_iter().zip(fills) {
            let id = square(&mut s, x, 25.0, fill);
            run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": overprint}));
        }
        // See-through, and apart from the others.
        square(&mut s, 160.0, 30.0, black());
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let below = if overprint { 100 } else { 0 };
        check_composite(
            &mut s,
            &[
                ((17, 17), &[("Red Ink", 100), ("Yellow", below)]),
                ((47, 47), &[("Cyan", 100), ("Yellow", below)]),
                ((77, 77), &[("Black", 100), ("Yellow", below)]),
                ((107, 107), &[("Red Ink", 100), ("Yellow", below)]),
                ((137, 137), &[]),
                ((175, 175), &[("Black", 50), ("Yellow", 50)]),
                ((190, 10), &[("Yellow", 100)]),
            ],
        );
        // The exported files hold the yellow under the cyan square too: yellow takes the blue from it.
        let eps = run(&mut s, "document.exportEps", json!({"level": 3, "previewFormat": "none", "thumbnails": false}));
        let pdf = run(&mut s, "document.exportPdf", json!({"standard": "pdfX1a"}));
        let bytes = |v: &Value| vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        let pages = [("EPS", vectorcraft_eps::import(&bytes(&eps)).unwrap().document), ("PDF/X-1a", vectorcraft_pdf::import(&bytes(&pdf)).unwrap())];
        for (format, page) in pages {
            let origin = page.artboards[0].rect.origin();
            let blue = Renderer::new().render_region(&page, Rect::from_origin_size(origin, (200.0, 200.0)), 1.0, true).pixel(47, 47)[2];
            assert!(if overprint { blue < 130 } else { blue > 200 }, "{format}, overprint {overprint}: {blue} blue");
        }
    }
}

/// Overprinting art over see-through art leaves as much ink as that shows, and see-through art that
/// overprints leaves the ink below it whole.
#[test]
fn overprints_keep_the_ink_below_them_where_the_art_is_see_through() {
    let cyan = || json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}});
    let mut s = session();
    square(&mut s, 20.0, 100.0, cyan());
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let id = square(&mut s, 60.0, 100.0, black());
    run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
    check_composite(&mut s, &[((40, 40), &[("Cyan", 50)]), ((90, 90), &[("Cyan", 50), ("Black", 100)]), ((140, 140), &[("Black", 100)])]);

    for (fill, ink) in [(cyan(), "Cyan"), (red_ink(), "Red Ink")] {
        let mut s = session();
        square(&mut s, 20.0, 100.0, json!({"color": {"c": 0, "m": 0, "y": 100, "k": 0}}));
        let id = square(&mut s, 60.0, 100.0, fill);
        run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
        check_composite(&mut s, &[((40, 40), &[("Yellow", 100)]), ((90, 90), &[("Yellow", 100), (ink, 50)]), ((140, 140), &[(ink, 50)])]);
    }
}

/// PostScript Level 2 can't print two spot inks together in flattened art. An overprinting square on
/// another ink stays in its own ink there only where it is opaque: a see-through one never prints more
/// of its ink than it has. See-through cyan that overprints both inks isn't written solid either.
#[test]
fn a_see_through_overprint_is_no_solid_of_its_ink_in_level_2() {
    for opacity in [100, 50] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "Blue Ink", "color": {"c": 90, "m": 40, "y": 0, "k": 0}, "spot": true}));
        square(&mut s, 20.0, 100.0, red_ink());
        let id = square(&mut s, 60.0, 100.0, json!({"swatch": "Blue Ink"}));
        run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": opacity}));
        // Over both inks, over the upper one alone and over the paper.
        let id = square(&mut s, 90.0, 75.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
        run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
        let v = run(&mut s, "document.exportEps", json!({"level": 2, "previewFormat": "none", "thumbnails": false}));
        let eps = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        let page = vectorcraft_eps::import(&eps).unwrap().document;
        let mut cyan = vec![];
        page.walk(|n| {
            for item in &n.appearance.items {
                if let Paint::Solid { color: Color::Cmyk { c, .. }, swatch: None, .. } = item.paint() {
                    cyan.push((c * 100.0).round() as i32);
                }
            }
        });
        assert!(cyan.contains(&50) && cyan.iter().max().is_some_and(|most| *most < 98), "{opacity}%: {cyan:?}% cyan");
        let tints = tints(&page);
        let blue: Vec<i32> = tints.iter().filter(|(ink, _)| ink.as_deref() == Some("Blue Ink")).map(|(_, tint)| *tint).collect();
        assert!(!blue.is_empty() && blue.iter().all(|tint| *tint == opacity), "{opacity}%: {tints:?}");
    }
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

/// Saves a document of 60 × 60 pt whose art `draw` makes as `file`, places it over 100..160 pt of a new
/// document, and selects the placed document. `own` adds the document's own spot ink Red Ink and a square
/// in it over 20..60 pt.
fn session_with_placed(file: &str, own: bool, draw: impl FnOnce(&mut Session)) -> Session {
    let ink = json!({"name": "Red Ink", "color": {"c": 0, "m": 90, "y": 80, "k": 0}, "spot": true});
    let mut linked = Session::new();
    run(&mut linked, "file.new", json!({"width": 60, "height": 60, "colorMode": "cmyk"}));
    run(&mut linked, "swatch.new", ink.clone());
    draw(&mut linked);
    save(&mut linked, file);
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    if own {
        run(&mut s, "swatch.new", ink);
        square(&mut s, 20.0, 40.0, red_ink());
    }
    run(&mut s, "file.place", json!({"path": file, "at": [130, 130]}));
    s
}

/// Puts two see-through gradients over the page, which are flattened to one image with the art below
/// them. They leave 64% of the ink of that art, and add no cyan and no spot ink.
fn cross_gradients(s: &mut Session) {
    for (x, size) in [(10.0, 180.0), (12.0, 176.0)] {
        let stops = json!([
            {"offset": 0, "color": {"c": 0, "m": 0, "y": 100, "k": 0}},
            {"offset": 1, "color": {"c": 0, "m": 0, "y": 0, "k": 100}},
        ]);
        square(s, x, size, json!({"gradient": {"kind": "linear", "stops": stops}}));
        run(s, "transparency.set", json!({"opacity": 20}));
    }
}

/// Checks the plates of `inks` on a composite page that is flattened to one image, each at (40, 40), over
/// the square of [`session_with_placed`], and at (130, 130), over the placed document. No job warns.
fn check_image_plates(s: &mut Session, what: &str, inks: &[(&str, [i32; 2])]) {
    for (ink, want) in inks {
        let (page, answer) = plate(s, "flattened pdf", ink, "medium");
        for (at, want) in [(40, 40), (130, 130)].into_iter().zip(want) {
            let got = ink_at(&page, at);
            assert!((got - want).abs() <= 3, "{what}: {ink} at {at:?}: {got}%, not {want}%");
        }
        assert!(!answer["warnings"].to_string().contains(SPOTS_IN_PROCESS), "{what}: {}", answer["warnings"]);
    }
    let v = run(s, "document.exportEps", json!({"level": 3, "previewFormat": "none", "thumbnails": false}));
    assert!(!v["warnings"].to_string().contains(SPOTS_IN_PROCESS), "{what}, EPS: {}", v["warnings"]);
}

/// The image of see-through art keeps the spot inks of the art under it when a placed document is there
/// too, in process inks or in a spot ink that the document defines or only the file does.
#[test]
fn an_image_keeps_the_spot_inks_beside_and_in_placed_art() {
    let dir = Folder::new("placed-art-in-an-image");
    let cyan = || json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}});
    for (what, own, fill, spot, process) in [
        ("process art", true, cyan(), [64, 0], [0, 64]),
        ("spot art", true, red_ink(), [64, 64], [0, 0]),
        ("an ink of the file", false, red_ink(), [0, 64], [0, 0]),
    ] {
        let mut s = session_with_placed(&dir.file(&format!("{what}.vectorcraft")), own, |s| {
            square(s, 0.0, 60.0, fill);
        });
        cross_gradients(&mut s);
        check_image_plates(&mut s, what, &[("Red Ink", spot), ("Cyan", process), ("Magenta", [0, 0])]);
    }
}

/// Adds a separated image with one spot plate covering the page.
fn draw_red_ink_image(s: &mut Session) {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let plates = vec![InkPlate { name: "Red Ink".into(), cmyk: [0.0, 0.9, 0.8, 0.0], data: vec![255] }];
    doc.images.insert("dcs".into(), ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap());
    let image =
        ImageObject { key: "dcs".into(), width: 1, height: 1, xf: Affine::scale(60.0), link: None, placement: Default::default(), pixels: None };
    let node = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
    doc.insert(doc.default_layer(), 0, node).unwrap();
}

/// The spot plate of an image in a placed document prints in its ink where the page is flattened to an
/// image, also in an ink that only the file defines, and for two files that define it in the same way.
#[test]
fn an_image_keeps_the_spot_plate_of_an_image_in_a_placed_document() {
    let dir = Folder::new("placed-image-in-an-image");
    for own in [true, false] {
        let mut s = session_with_placed(&dir.file("image.vectorcraft"), own, draw_red_ink_image);
        cross_gradients(&mut s);
        let spot = [if own { 64 } else { 0 }, 64];
        check_image_plates(&mut s, &format!("own ink: {own}"), &[("Red Ink", spot), ("Magenta", [0, 0])]);
    }

    let art = dir.file("art.vectorcraft");
    session_with_placed(&art, false, |s| {
        square(s, 0.0, 60.0, red_ink());
    });
    let mut s = session_with_placed(&dir.file("image.vectorcraft"), false, draw_red_ink_image);
    run(&mut s, "file.place", json!({"path": art, "at": [40, 40]}));
    cross_gradients(&mut s);
    check_image_plates(&mut s, "two files", &[("Red Ink", [64, 64]), ("Magenta", [0, 0])]);
}

/// A placed image's spot plate without a swatch in its file prints in process inks.
#[test]
fn a_placed_image_plate_without_a_swatch_prints_in_process() {
    let dir = Folder::new("placed-image-without-ink-swatch");
    let mut s = session_with_placed(&dir.file("image.vectorcraft"), true, |s| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        assert!(doc.remove_swatch("Red Ink").is_some());
        draw_red_ink_image(s);
    });
    cross_gradients(&mut s);
    // The gradients leave 64% of the image's 90% magenta.
    check_image_plates(&mut s, "a plate without a swatch in its file", &[("Red Ink", [64, 0]), ("Magenta", [0, 58])]);
}

/// Spot art of a placed document that a group, clip group, symbol or repeat shows stays in its ink in the
/// image of see-through art over it.
#[test]
fn an_image_keeps_the_spot_inks_of_placed_art_in_other_objects() {
    let dir = Folder::new("nested-placed-art-in-an-image");
    let file = dir.file("spot.vectorcraft");
    for (command, params) in [
        ("object.group", json!({})),
        ("object.clippingMask.make", json!({})),
        ("symbol.new", json!({"name": "Badge"})),
        ("object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 0})),
    ] {
        let mut s = session_with_placed(&file, false, |s| {
            square(s, 0.0, 60.0, red_ink());
        });
        if command == "object.clippingMask.make" {
            run(&mut s, "shape.rectangle", json!({"x": 110, "y": 110, "width": 40, "height": 40}));
            run(&mut s, "select.all", json!({}));
        }
        run(&mut s, command, params);
        cross_gradients(&mut s);
        check_image_plates(&mut s, command, &[("Red Ink", [0, 64]), ("Magenta", [0, 0])]);
    }
}

/// Spot art of a placed document in a pattern tile stays in its ink in the image of see-through art over a
/// square with that pattern, and over an instance of a symbol with that square.
#[test]
fn an_image_keeps_the_spot_inks_of_placed_art_in_a_pattern() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    let dir = Folder::new("patterned-placed-art-in-an-image");
    let file = dir.file("spot.vectorcraft");
    for in_symbol in [false, true] {
        let mut s = session_with_placed(&file, false, |s| {
            square(s, 0.0, 60.0, red_ink());
        });
        let id = square(&mut s, 100.0, 60.0, black());
        s.edit("Tile", |d, _| {
            let mut placed = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                    placed = Some(n.id);
                }
            });
            let tile = d.remove(placed.unwrap())?;
            d.patterns.push(PatternDef::new("Tile", vec![tile]));
            Ok(())
        })
        .unwrap();
        fill_with(&mut s, id, pattern_paint("Tile"));
        if in_symbol {
            run(&mut s, "symbol.new", json!({"name": "Badge", "ids": [id]}));
        }
        cross_gradients(&mut s);
        check_image_plates(&mut s, &format!("in a symbol: {in_symbol}"), &[("Red Ink", [0, 64]), ("Magenta", [0, 0])]);
    }
}

/// A white placed document in an opacity mask shows spot art in its own ink even when the mask root is hidden.
#[test]
fn an_image_keeps_the_spot_ink_under_a_placed_opacity_mask() {
    check_placed_opacity_mask(false);
}

/// A disabled mask containing a placed document leaves the square's spot plate intact.
#[test]
fn an_image_keeps_the_spot_ink_under_a_disabled_placed_opacity_mask() {
    check_placed_opacity_mask(true);
}

fn check_placed_opacity_mask(disabled: bool) {
    let dir = Folder::new("placed-opacity-mask-in-an-image");
    let file = dir.file("mask.vectorcraft");
    let mut s = session_with_placed(&file, true, |s| {
        let k = if disabled { 100 } else { 0 };
        square(s, 0.0, 60.0, json!({"color": {"c": 0, "m": 0, "y": 0, "k": k}}));
    });
    let id = square(&mut s, 100.0, 60.0, red_ink());
    s.edit("Mask", |d, _| {
        let mut placed = None;
        d.walk(|n| {
            if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                placed = Some(n.id);
            }
        });
        let mut art = std::sync::Arc::unwrap_or_clone(d.remove(placed.unwrap())?);
        art.visible = false;
        let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
        mask.disabled = disabled;
        d.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    cross_gradients(&mut s);
    check_image_plates(&mut s, &format!("placed opacity mask, disabled: {disabled}"), &[("Red Ink", [64, 64]), ("Magenta", [0, 0])]);
}

/// A disabled mask in a placed file changes no plate and gives no warning, also when it shows a symbol with
/// a raster effect and the placed document is scaled.
#[test]
fn a_disabled_mask_in_a_placed_file_prints_as_no_mask_does() {
    let dir = Folder::new("disabled-mask-in-a-placed-file");
    for (what, masked) in [("disabled", true), ("removed", false)] {
        let mut s = session_with_placed(&dir.file(&format!("{what}.vectorcraft")), true, |s| {
            let id = square(s, 0.0, 60.0, red_ink());
            let blurred = square(s, 10.0, 20.0, black());
            run(s, "effect.apply", json!({"effect": "blur.gaussian", "params": {"radius": 4}, "ids": [blurred]}));
            run(s, "symbol.new", json!({"name": "Badge", "ids": [blurred]}));
            s.edit("Mask", |d, _| {
                let mut instance = None;
                d.walk(|n| {
                    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                        instance = Some(n.id);
                    }
                });
                let art = std::sync::Arc::unwrap_or_clone(d.remove(instance.unwrap())?);
                if masked {
                    let mask = vectorcraft_doc::OpacityMask { disabled: true, ..vectorcraft_doc::OpacityMask::new(art, true) };
                    d.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(mask));
                }
                Ok(())
            })
            .unwrap();
        });
        s.edit("Scale", |d, _| {
            let mut placed = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                    placed = Some(n.id);
                }
            });
            let NodeKind::PlacedDocument(p) = &mut d.node_mut(placed.unwrap()).unwrap().kind else { panic!("expected a placed document") };
            (p.width, p.height) = (p.width * 1.5, p.height * 1.5);
            Ok(())
        })
        .unwrap();
        cross_gradients(&mut s);
        check_image_plates(&mut s, &format!("mask {what}"), &[("Red Ink", [64, 64]), ("Magenta", [0, 0])]);
    }
}

/// A placed document whose file is missing from the document draws nothing, and the other art in the image
/// keeps its spot ink.
#[test]
fn an_image_keeps_its_spot_inks_beside_a_placed_document_without_a_file() {
    let dir = Folder::new("missing-placed-art-in-an-image");
    let file = dir.file("spot.vectorcraft");
    let mut s = session_with_placed(&file, true, |s| {
        square(s, 0.0, 60.0, red_ink());
    });
    std::fs::remove_file(&file).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.clear();
    cross_gradients(&mut s);
    check_image_plates(&mut s, "a missing file", &[("Red Ink", [64, 0]), ("Magenta", [0, 0])]);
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

/// Checks that page `page` of the job `pdf`, a plate 200 pt wide and high, prints `want` percent of its
/// ink at `at`.
fn assert_page_ink(pdf: &[u8], page: usize, at: (u32, u32), want: i32) {
    let options = vectorcraft_pdf::ImportOptions { pages: Some(vec![page]), ..Default::default() };
    let plate = vectorcraft_pdf::import_with_report(pdf, &options).unwrap().document;
    let area = Rect::from_origin_size(plate.artboards[0].rect.origin(), (200.0, 200.0));
    let got = ink_at(&Renderer::new().render_region(&plate, area, 1.0, true), at);
    assert!((got - want).abs() <= 3, "plate {page}: {got}%, not {want}%");
}

/// Fills object `id` with `paint`.
fn fill_with(s: &mut Session, id: u64, paint: Paint) {
    s.edit("Fill", |d, _| {
        d.node_mut(NodeId(id)).unwrap().appearance.set_fill(paint);
        Ok(())
    })
    .unwrap();
}

/// A selected square as [`square`] makes it, in Registration.
fn marks(s: &mut Session, x: f64, size: f64) -> u64 {
    let id = square(s, x, size, black());
    fill_with(s, id, Paint::registration());
    id
}

/// Registration in art that is flattened prints its amount on the plate of every ink, also of the
/// spot inks that the art does not have: alone, and under see-through process art.
#[test]
fn a_flattened_page_prints_registration_on_every_plate() {
    for mode in ["cmyk", "rgb"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": mode}));
        run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": {"c": 0, "m": 90, "y": 80, "k": 0}, "spot": true}));
        marks(&mut s, 20.0, 100.0);
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        check_composite(&mut s, &[((70, 70), &INKS.map(|ink| (ink, 50))), ((160, 160), &[])]);
    }

    let mut s = session();
    marks(&mut s, 20.0, 100.0);
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let under = INKS.map(|ink| (ink, if ink == "Cyan" { 100 } else { 50 }));
    check_composite(&mut s, &[((40, 40), &INKS.map(|ink| (ink, 100))), ((90, 90), &under), ((140, 140), &[("Cyan", 50)])]);
}

/// Where every spot ink prints as process, flattened Registration in an RGB document prints its amount
/// on each process plate, and not the inks that its color converts to.
#[test]
fn a_flattened_rgb_page_prints_registration_on_every_process_plate_when_spots_convert() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"}));
    run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": {"c": 0, "m": 90, "y": 80, "k": 0}, "spot": true}));
    marks(&mut s, 20.0, 100.0);
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let settings = json!({
        "media": "custom", "width": 200, "height": 200, "autoRotate": false,
        "output": {"mode": "separations", "spotsToProcess": true}, "advanced": {"flattenerPreset": "medium"},
    });
    let v = run(&mut s, "file.print", json!({"format": "pdf", "settings": settings}));
    assert_eq!(v["pages"], 4);
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    for page in 0..4 {
        assert_page_ink(&bytes, page, (70, 70), 50);
    }
}

/// A spot ink that only a placed file has, and that the job converts to process, gets no Registration
/// of its own: the process plates have the amount of Registration once.
#[test]
fn flattened_registration_prints_once_where_a_placed_ink_converts_to_process() {
    let dir = Folder::new("registration-beside-a-converted-placed-ink");
    let file = dir.file("spot.vectorcraft");
    let mut linked = session();
    square(&mut linked, 160.0, 20.0, red_ink());
    save(&mut linked, &file);
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    run(&mut s, "file.place", json!({"path": file, "at": [100, 100]}));
    marks(&mut s, 20.0, 100.0);
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let settings = json!({
        "media": "custom", "width": 200, "height": 200, "autoRotate": false,
        "output": {"mode": "separations", "inks": [{"name": "Red Ink", "convertToProcess": true}]},
        "advanced": {"flattenerPreset": "medium"},
    });
    let v = run(&mut s, "file.print", json!({"format": "pdf", "settings": settings}));
    assert_eq!(v["pages"], 4, "{v}");
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    for (page, want) in [100, 50, 50, 50].into_iter().enumerate() {
        assert_page_ink(&bytes, page, (90, 90), want);
    }
}

/// Registration mixed with another ink prints on the plate of a spot ink that only placed files have, also
/// where two of them define that ink differently: the job has the plate of one of them, so it does not
/// warn.
#[test]
fn flattened_registration_prints_on_the_spot_ink_that_placed_files_disagree_on() {
    let dir = Folder::new("placed-conflicting-inks");
    let write_placed = |file: &str, magenta| {
        let mut linked = Session::new();
        run(&mut linked, "file.new", json!({"width": 10, "height": 10, "colorMode": "cmyk"}));
        run(&mut linked, "swatch.new", json!({"name": "Red Ink", "color": {"c": 0, "m": magenta, "y": 80, "k": 0}, "spot": true}));
        square(&mut linked, 0.0, 10.0, red_ink());
        save(&mut linked, file);
    };
    let first = dir.file("first.vectorcraft");
    write_placed(&first, 90);
    for (conflict, magenta) in [(false, 90), (true, 60)] {
        let second = dir.file(if conflict { "conflict.vectorcraft" } else { "same.vectorcraft" });
        write_placed(&second, magenta);

        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
        run(&mut s, "file.place", json!({"path": first, "at": [10, 10]}));
        run(&mut s, "file.place", json!({"path": second, "at": [180, 180]}));
        marks(&mut s, 20.0, 100.0);
        square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        run(&mut s, "flattener.presets.save", json!({"name": "Raster", "options": {"balance": 0}}));
        for preset in ["medium", "Raster"] {
            let settings = json!({
                "media": "custom", "width": 200, "height": 200, "autoRotate": false,
                "output": {"mode": "separations"}, "advanced": {"flattenerPreset": preset},
            });
            let v = run(&mut s, "file.print", json!({"format": "pdf", "settings": settings}));
            assert!(!v["warnings"].to_string().contains(SPOTS_IN_PROCESS), "conflict {conflict}, {preset}: {}", v["warnings"]);
            // The plate of the ink that only the placed files have follows the process plates.
            assert_eq!(v["pages"], 5, "conflict {conflict}, {preset}");
            let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
            assert_page_ink(&bytes, 4, (90, 90), 50);
        }
    }
}

/// Where see-through art mixes Registration with another color and the job has two spot plates, both
/// get its amount.
#[test]
fn a_flattened_page_prints_mixed_registration_on_two_spot_plates() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Green Ink", "color": {"c": 80, "m": 0, "y": 90, "k": 0}, "spot": true}));
    marks(&mut s, 20.0, 100.0);
    square(&mut s, 60.0, 100.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let settings = json!({
        "media": "custom", "width": 200, "height": 200, "autoRotate": false,
        "output": {"mode": "separations"}, "advanced": {"flattenerPreset": "medium"},
    });
    let v = run(&mut s, "file.print", json!({"format": "pdf", "settings": settings}));
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    // The process plates come first, cyan the first of them.
    for (page, want) in [100, 50, 50, 50, 50, 50].into_iter().enumerate() {
        assert_page_ink(&bytes, page, (90, 90), want);
    }
}

/// An opaque overprinting spot square over see-through Registration leaves the Registration on every plate.
/// A Level 2 In-RIP page can't print that with a second spot ink in the job, so it has the mix of the inks in
/// process colors there and a warning, and not the spot ink alone.
#[test]
fn an_overprinting_spot_ink_over_registration_keeps_it_on_the_other_plates() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Green Ink", "color": {"c": 80, "m": 0, "y": 90, "k": 0}, "spot": true}));
    square(&mut s, 170.0, 20.0, json!({"swatch": "Green Ink"}));
    marks(&mut s, 20.0, 100.0);
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let red = square(&mut s, 60.0, 100.0, red_ink());
    run(&mut s, "object.setOverprint", json!({"ids": [red], "fill": true}));
    let settings = json!({
        "media": "custom", "width": 200, "height": 200, "autoRotate": false,
        "output": {"mode": "inRipSeparations"}, "graphics": {"postscript": "2"},
    });
    let v = run(&mut s, "file.print", json!({"format": "postscript", "settings": settings}));
    assert!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), "{}", v["warnings"]);
    let page = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let page = vectorcraft_eps::import(&page).unwrap().document;
    // The paint on top where the squares overlap, and where the red one is alone.
    let top = |p: Point| {
        let mut top = None;
        page.walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind
                && craft_geom::Shape::contains(&path.to_bezpath(), p)
                && let Some(fill) = n.appearance.fill()
            {
                top = Some(fill.paint.clone());
            }
        });
        top
    };
    let Some(Paint::Solid { color: Color::Cmyk { c, .. }, swatch: None, .. }) = top(Point::new(90.0, 90.0)) else {
        panic!("process ink over the Registration: {:?}", top(Point::new(90.0, 90.0)))
    };
    assert!((0.45..=0.55).contains(&c), "half of the Registration on the cyan plate: {c}");
    assert!(matches!(top(Point::new(140.0, 140.0)), Some(Paint::Solid { swatch: Some(ink), .. }) if ink == "Red Ink"));
}

/// A fade of Registration to transparent prints on every plate of a flattened page as it does with
/// live transparency.
#[test]
fn a_flattened_page_fades_registration_on_every_plate() {
    let mut s = session();
    let id = square(&mut s, 20.0, 160.0, black());
    let stop =
        |offset, opacity| GradientStop { swatch: Some(REGISTRATION.into()), opacity, ..GradientStop::new(offset, Color::cmyk(1.0, 1.0, 1.0, 1.0)) };
    let fade = Gradient::new(GradientKind::Linear, vec![stop(0.0, 1.0), stop(1.0, 0.0)]);
    fill_with(&mut s, id, Paint::Gradient(Box::new(GradientPaint::new(fade))));
    let live = INKS.map(|ink| (ink, ink_at(&plate(&mut s, "pdf", ink, "").0, (100, 100))));
    for (ink, percent) in live {
        assert!((20..=80).contains(&percent), "{ink}: {percent}% with live transparency");
    }
    check_composite(&mut s, &[((100, 100), &live)]);
}

/// Flatten Transparency makes see-through Registration a tint of it.
#[test]
fn flatten_transparency_keeps_registration_in_its_swatch() {
    let mut s = session();
    let id = marks(&mut s, 20.0, 100.0);
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
    assert_eq!(tints(&s.doc().unwrap().doc), [(Some(REGISTRATION.to_owned()), 50)]);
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

/// A Level 2 file holds no spot ink in an image. The export says so when a spot ink that a process fill
/// overprints is in one, here where two see-through gradients cross. A fill that knocks the ink out leaves
/// none to lose.
#[test]
fn a_level_2_file_warns_of_a_spot_ink_under_an_overprint_in_an_image() {
    for overprint in [true, false] {
        let mut s = session();
        square(&mut s, 70.0, 20.0, red_ink());
        let id = square(&mut s, 60.0, 40.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
        run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": overprint}));
        for (x, size) in [(40.0, 80.0), (50.0, 80.0)] {
            let stops = json!([
                {"offset": 0, "color": {"c": 0, "m": 0, "y": 100, "k": 0}},
                {"offset": 1, "color": {"c": 0, "m": 0, "y": 0, "k": 100}},
            ]);
            square(&mut s, x, size, json!({"gradient": {"kind": "linear", "stops": stops}}));
            run(&mut s, "transparency.set", json!({"opacity": 50}));
        }
        let v = run(&mut s, "document.exportEps", json!({"level": 2, "previewFormat": "none", "thumbnails": false}));
        assert_eq!(v["warnings"].to_string().contains(SPOTS_IN_PROCESS), overprint, "overprint {overprint}: {}", v["warnings"]);
    }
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

/// The inks of [`two_inks`].
const TWO_INKS: [&str; 6] = ["Cyan", "Magenta", "Yellow", "Black", "Red Ink", "Blue Ink"];

/// A 200 × 200 document in `mode` with the spot inks Red Ink and Blue Ink.
fn two_inks(mode: &str) -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": mode}));
    let inks = if mode == "cmyk" {
        [json!({"c": 0, "m": 90, "y": 80, "k": 0}), json!({"c": 90, "m": 60, "y": 0, "k": 20})]
    } else {
        [json!("#d0202a"), json!("#1a2a60")]
    };
    for (name, color) in ["Red Ink", "Blue Ink"].into_iter().zip(inks) {
        run(&mut s, "swatch.new", json!({"name": name, "color": color, "spot": true}));
    }
    s
}

/// The document as the canvas shows it, at one pixel per point.
fn canvas(s: &Session) -> Rendered {
    Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true)
}

/// The two stops of a gradient from Red Ink to `to`.
fn red_to(to: Value) -> Value {
    json!([{"offset": 0, "swatch": "Red Ink"}, to])
}

/// Checks that running `expand` with `p` on the selection leaves the plates and, within `levels`, the
/// colors on the canvas as they are, and gives its answer.
fn check_expanded(s: &mut Session, what: &str, (expand, p): (&str, Value), levels: i32) -> Value {
    const AT: [(u32, u32); 6] = [(30, 100), (60, 95), (99, 60), (110, 130), (140, 105), (170, 90)];
    let look = |s: &mut Session| -> (Vec<[i32; 6]>, Vec<[u8; 4]>) {
        let plates = TWO_INKS.map(|ink| {
            let drawn = plate_among(s, &TWO_INKS, "pdf", ink, "medium").0;
            AT.map(|at| ink_at(&drawn, at))
        });
        let shown = canvas(s);
        (plates.to_vec(), AT.map(|(x, y)| shown.pixel(x, y)).to_vec())
    };
    let (plates, colors) = look(s);
    let reply = run(s, expand, p);
    let (after, shown) = look(s);
    for (ink, (before, after)) in TWO_INKS.iter().zip(plates.iter().zip(&after)) {
        assert!(before.iter().zip(after).all(|(a, b)| (a - b).abs() <= 3), "{what}: the {ink} plate has {after:?}, not {before:?}");
    }
    for (at, (a, b)) in AT.iter().zip(colors.iter().zip(&shown)) {
        assert!(a.iter().zip(b).all(|(a, b)| (i32::from(*a) - i32::from(*b)).abs() <= levels), "{what} at {at:?}: {b:?}, not {a:?}");
    }
    reply
}

/// Expand leaves a gradient's inks on their plates and its colors on the canvas: tints of one ink, two
/// inks over each other, and an ink beside process colors, in shapes and in a mesh.
#[test]
fn an_expanded_gradient_prints_on_its_own_plates() {
    let blue = || json!({"offset": 1, "swatch": "Blue Ink"});
    for mode in ["rgb", "cmyk"] {
        let process = if mode == "cmyk" { json!({"c": 80, "m": 0, "y": 30, "k": 0}) } else { json!("#1090d0") };
        let gradients = [
            ("a tint", json!({"stops": red_to(json!({"offset": 1, "swatch": "Red Ink", "tint": 10}))})),
            ("white, midpoint moved", json!({"stops": [{"offset": 0, "swatch": "Red Ink", "midpoint": 30}, {"offset": 1, "color": {"gray": 0}}]})),
            ("two inks", json!({"stops": red_to(blue())})),
            ("two inks, radial", json!({"kind": "radial", "stops": red_to(blue())})),
            ("two inks, fading", json!({"stops": red_to(json!({"offset": 1, "swatch": "Blue Ink", "opacity": 20}))})),
            (
                "two inks and process",
                json!({"stops": [{"offset": 0, "swatch": "Red Ink"}, {"offset": 0.5, "swatch": "Blue Ink"}, {"offset": 1, "color": process}]}),
            ),
            ("process", json!({"stops": red_to(json!({"offset": 1, "color": process}))})),
            ("process, diamond", json!({"kind": "diamond", "stops": red_to(json!({"offset": 1, "color": process}))})),
            ("two inks, conic", json!({"kind": "conic", "stops": red_to(blue())})),
            ("two inks, diamond", json!({"kind": "diamond", "stops": red_to(blue())})),
            ("two inks, repeated", json!({"stops": red_to(blue()), "spread": "reflect", "repeats": 2})),
            (
                "a hard edge",
                json!({"stops": [{"offset": 0, "swatch": "Red Ink"}, {"offset": 0.55, "swatch": "Red Ink", "tint": 40}, {"offset": 0.55, "swatch": "Blue Ink"}, {"offset": 1, "color": {"gray": 0}}]}),
            ),
            (
                "opaque before the first stop",
                json!({"stops": [{"offset": 0.4, "swatch": "Red Ink"}, {"offset": 0.4, "swatch": "Red Ink", "opacity": 20}, {"offset": 1, "swatch": "Red Ink", "opacity": 20}]}),
            ),
            (
                "opaque past the last stop",
                json!({"stops": [{"offset": 0, "swatch": "Red Ink", "opacity": 20}, {"offset": 0.6, "swatch": "Red Ink", "opacity": 20}, {"offset": 0.6, "swatch": "Red Ink"}]}),
            ),
        ];
        for (name, gradient) in gradients {
            // See-through shapes lie side by side: these are 2 pt wide, so no pixel lies on an edge between two.
            let steps = if name.starts_with("opaque") { 80 } else { 255 };
            for to in ["objects", "mesh"] {
                let mut s = two_inks(mode);
                square(&mut s, 20.0, 160.0, json!({"gradient": gradient}));
                let what = format!("{mode}, {name}, {to}");
                let reply = check_expanded(&mut s, &what, ("object.expand", json!({"gradient": to, "steps": steps})), 4);
                assert!(reply["warning"].is_null(), "{what}: {reply}");
            }
        }
    }
}

/// A selected line with a 120 pt stroke whose gradient of `stops` runs `along` or `across` it.
fn gradient_stroke(s: &mut Session, mode: &str, stops: Value) -> u64 {
    let id = run(s, "path.create", json!({"d": "M20 100H180"}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"none": true}));
    run(s, "paint.setStroke", json!({"gradient": {"kind": "linear", "stops": stops}}));
    run(s, "stroke.set", json!({"weight": 120}));
    run(s, "paint.editGradient", json!({"ids": [id], "stroke": true, "strokeMode": mode}));
    id
}

/// So do the meshes of a gradient that runs along or across a stroke.
#[test]
fn an_outlined_stroke_gradient_prints_on_its_own_plates() {
    for mode in ["along", "across"] {
        let mut s = two_inks("rgb");
        gradient_stroke(&mut s, mode, red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        check_expanded(&mut s, mode, ("object.path.outlineStroke", json!({})), 6);
    }
}

/// One step reports an ink confined to an unsampled interval and keeps an ink in an ordinary ramp.
#[test]
fn a_step_reports_an_unsampled_spot_ink() {
    let white = json!({"offset": 1, "color": "#ffffff"});
    let hard = json!([
        {"offset": 0, "swatch": "Red Ink"}, {"offset": 0.1, "swatch": "Red Ink"},
        {"offset": 0.1, "color": "#ffffff"}, white.clone()
    ]);
    for (stops, lost) in [(hard, true), (red_to(white), false)] {
        let mut s = two_inks("rgb");
        square(&mut s, 20.0, 160.0, json!({"gradient": {"stops": stops}}));
        let reply = run(&mut s, "object.expand", json!({"steps": 1}));
        if lost {
            assert!(reply["warning"].as_str().is_some_and(|w| w.contains("became process colors")), "{reply}");
        } else {
            assert!(reply["warning"].is_null(), "{reply}");
        }
    }
}

/// Expand tells of no ink of a stop outside the object, and of no change in a Perceptual gradient of one color.
#[test]
fn expand_says_nothing_about_inks_that_do_not_change_in_the_object() {
    let hard = json!([
        {"offset": 0, "swatch": "Red Ink"}, {"offset": 0.5, "swatch": "Red Ink"},
        {"offset": 0.5, "swatch": "Blue Ink"}, {"offset": 1, "swatch": "Blue Ink"}
    ]);
    let red = red_to(json!({"offset": 1, "swatch": "Red Ink"}));
    for (what, gradient, start) in [("hard", json!({"stops": hard}), -460.0), ("even", json!({"method": "perceptual", "stops": red}), 20.0)] {
        for to in ["objects", "mesh"] {
            let mut s = two_inks("rgb");
            let id = square(&mut s, 20.0, 160.0, json!({"gradient": gradient}));
            // The gradient runs from `start` to the right side of the square.
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            for item in &mut doc.node_mut(NodeId(id)).unwrap().appearance.items {
                if let AppearanceItem::Fill(fill) = item
                    && let Paint::Gradient(g) = &mut fill.paint
                {
                    let mut geom = g.resolve(Rect::new(20.0, 20.0, 180.0, 180.0));
                    (geom.start, geom.end) = ((start, 100.0).into(), (180.0, 100.0).into());
                    g.geom = Some(geom);
                }
            }
            let reply = run(&mut s, "object.expand", json!({"gradient": to, "steps": 4}));
            assert!(reply["warning"].is_null(), "{what}, {to}: {reply}");
        }
    }
}

/// Expanding a stretched pattern reports the inks lost when its gradient stroke becomes meshes.
#[test]
fn a_stretched_pattern_reports_the_inks_lost_in_its_tile_stroke() {
    for (matrix, lost) in [([1, 0, 0, 1, 0, 0], false), ([2, 0, 0, 1, 0, 0], true)] {
        let mut s = two_inks("rgb");
        let stroke = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        run(&mut s, "object.pattern.make", json!({"ids": [stroke], "name": "Ink Tile", "edit": false}));
        square(&mut s, 20.0, 160.0, json!({"pattern": "Ink Tile", "patternMatrix": matrix}));
        let reply = run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
        assert_eq!(reply["warning"].as_str().is_some_and(|w| w.contains("became process colors")), lost, "{reply}");
    }
}

/// A step that prints an ink and process colors is a fill Expand leaves alone, and an ink that the
/// expanded art can't keep gives a warning.
#[test]
fn expand_says_what_it_does_to_the_inks_of_a_gradient() {
    let process = json!({"offset": 1, "color": "#1090d0"});
    let mut s = two_inks("rgb");
    square(&mut s, 20.0, 160.0, json!({"gradient": {"stops": red_to(process.clone())}}));
    assert!(run(&mut s, "object.expand", json!({"steps": 5}))["warning"].is_null());
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["gradient"], false, "the steps are flat colors");
    for (gradient, to, want) in [
        (json!({"kind": "freeform", "stops": red_to(process.clone())}), "mesh", "became process colors"),
        (json!({"method": "hue-clockwise", "stops": red_to(process.clone())}), "objects", "became process colors"),
        (json!({"stops": [{"offset": 0, "swatch": "[Registration]"}, process.clone()]}), "objects", "became process colors"),
        (json!({"kind": "radial", "stops": red_to(process.clone())}), "mesh", "look a little different"),
        (json!({"stops": red_to(process.clone())}), "along", "look a little different"),
        (json!({"method": "perceptual", "stops": red_to(json!({"offset": 1, "color": "#ffffff"}))}), "objects", "look a little different"),
        // On screen, CMYK tints of an ink with black aren't straight mixes of its color and white.
        (json!({"stops": [{"offset": 0, "swatch": "Dark Ink"}, {"offset": 1, "color": "#ffffff"}]}), "objects", "look a little different"),
        // Two Lab inks mix in Lab on screen, and their parts multiply.
        (json!({"stops": [{"offset": 0, "swatch": "Lab Violet"}, {"offset": 1, "swatch": "Lab Pink"}]}), "objects", "look a little different"),
        (json!({"stops": [{"offset": 0, "swatch": "Lab Violet"}, {"offset": 1, "swatch": "Lab Pink"}]}), "mesh", "look a little different"),
    ] {
        let mut s = two_inks("rgb");
        run(&mut s, "swatch.new", json!({"name": "Lab Violet", "color": {"l": 50, "a": 50, "b": -30}, "spot": true}));
        run(&mut s, "swatch.new", json!({"name": "Lab Pink", "color": {"l": 50, "a": 65, "b": 20}, "spot": true}));
        run(&mut s, "swatch.new", json!({"name": "Dark Ink", "color": {"c": 80, "m": 20, "y": 90, "k": 30}, "spot": true}));
        square(&mut s, 20.0, 160.0, json!({"gradient": gradient}));
        if to == "along" {
            run(&mut s, "paint.setStroke", json!({"gradient": gradient}));
            run(&mut s, "paint.setFill", json!({"none": true}));
            run(&mut s, "paint.editGradient", json!({"stroke": true, "strokeMode": to}));
        }
        let (command, p) = if to == "along" { ("object.path.outlineStroke", json!({})) } else { ("object.expand", json!({"gradient": to})) };
        let reply = run(&mut s, command, p);
        assert!(reply["warning"].as_str().is_some_and(|w| w.contains(want)), "{gradient}: {reply}");
    }
    // Flatten Transparency outlines strokes too, and so does Expand Appearance with a brush that is missing.
    for (command, p, want) in [
        ("object.flattenTransparency", json!({"strokesToOutlines": true}), "became process colors"),
        ("effect.expandAppearance", json!({}), "look a little different"),
    ] {
        let mut s = two_inks("rgb");
        let id = gradient_stroke(&mut s, "along", red_to(process.clone()));
        if command == "effect.expandAppearance" {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            for item in &mut doc.node_mut(NodeId(id)).unwrap().appearance.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.brush = Some("Missing".into());
                }
            }
        }
        let reply = run(&mut s, command, p);
        assert!(reply["warning"].as_str().is_some_and(|w| w.contains(want)), "{command}: {reply}");
    }
    // The strokes of see-through art are outlined to flatten it.
    let mut s = two_inks("rgb");
    let id = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
    run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
    let reply = run(&mut s, "object.flattenTransparency", json!({}));
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("process colors")), "{reply}");
}

/// Places the document of `source`, saved as `path`, linked and centered at (`x`, 100) of `s`, at half its height.
/// The placed document stays selected.
fn place_stretched(s: &mut Session, source: &mut Session, path: &str, x: f64) -> u64 {
    save(source, path);
    let id = run(s, "file.place", json!({"path": path, "at": [x, 100]}))["ids"][0].as_u64().unwrap();
    run(s, "object.scale", json!({"sx": 100, "sy": 50}));
    id
}

/// The strokes of an unevenly scaled placed document are outlined where it becomes objects, and what that does to
/// the inks of a gradient along them gives the warning too.
#[test]
fn a_stretched_placed_document_that_becomes_objects_says_what_happens_to_its_inks() {
    let dir = Folder::new("stretched-gradient-strokes-as-objects");
    for (name, to, warns) in
        [("process", json!({"offset": 1, "color": "#1090d0"}), true), ("inks", json!({"offset": 1, "swatch": "Blue Ink"}), false)]
    {
        let path = dir.file(&format!("{name}.vectorcraft"));
        for command in ["object.expand", "file.place"] {
            let (mut s, mut source) = (two_inks("rgb"), two_inks("rgb"));
            gradient_stroke(&mut source, "along", red_to(to.clone()));
            place_stretched(&mut s, &mut source, &path, 100.0);
            let p =
                if command == "file.place" { json!({"path": path, "link": false, "replace": true}) } else { json!({"fill": false, "stroke": false}) };
            let reply = run(&mut s, command, p);
            let mut placed = 0;
            s.doc().unwrap().doc.walk(|n| placed += usize::from(matches!(n.kind, NodeKind::PlacedDocument(_))));
            assert_eq!(placed, 0, "{command}, {name}: {reply}");
            assert_eq!(reply.to_string().contains("look a little different"), warns, "{command}, {name}: {reply}");
        }
    }
}

/// Flatten Transparency leaves an opaque stroke with two inks along it as it is, and makes one set of meshes in
/// its colors with Convert All Strokes to Outlines, as a PDF file without transparency does. So does the stroke of
/// an unevenly scaled placed document.
#[test]
fn a_flattened_gradient_stroke_becomes_one_set_of_meshes_in_its_colors() {
    let drawn = |doc: &Document| {
        let origin = doc.artboards[0].rect.origin();
        Renderer::new().render_region(doc, Rect::from_origin_size(origin, (200.0, 200.0)), 1.0, true)
    };
    let dir = Folder::new("placed-gradient-stroke");
    for (mode, placed) in [("rgb", false), ("cmyk", false), ("rgb", true), ("cmyk", true)] {
        let mut s = two_inks(mode);
        let mut id = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        if placed {
            // An uneven scale turns the strokes of a placed file into outlines.
            let src = dir.file(&format!("{mode}.vectorcraft"));
            save(&mut s, &src);
            s = two_inks(mode);
            id = run(&mut s, "file.place", json!({"path": src, "at": [100, 100]}))["ids"][0].as_u64().unwrap();
            run(&mut s, "object.scale", json!({"sx": 50, "sy": 100}));
        }
        let mode = if placed { format!("{mode}, placed") } else { mode.to_owned() };
        run(&mut s, "object.flattenTransparency", json!({}));
        let kind = s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind.clone();
        assert!(matches!(kind, NodeKind::Path { .. } | NodeKind::PlacedDocument(_)), "{mode}: the opaque stroke stays");
        let before = drawn(&s.doc().unwrap().doc);
        let settings = json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"strokesToOutlines": true}});
        let file = run(&mut s, "document.exportPdf", settings);
        let warnings = file["warnings"].to_string();
        assert!(warnings.contains("became process colors") && !warnings.contains("transparen"), "{mode}: {warnings}");
        let file = vectorcraft_format::base64_decode(file["dataBase64"].as_str().unwrap()).unwrap();
        let file = crate::cmd::fileio::page_document(&file, 0, &Default::default()).unwrap().0;
        let reply = run(&mut s, "object.flattenTransparency", json!({"ids": [id], "strokesToOutlines": true}));
        assert!(reply["warning"].as_str().is_some_and(|w| w.contains("became process colors")), "{mode}: {reply}");
        let flat = Document::clone(&s.doc().unwrap().doc);
        assert!(!matches!(flat.node(NodeId(id)).map(|n| &n.kind), Some(NodeKind::PlacedDocument(_))), "{mode}: the file stays");
        for (what, doc) in [("the command", flat), ("the file", file)] {
            for layer in &doc.layers {
                layer.walk(&mut |n| {
                    let plain = n.blend == vectorcraft_color::BlendMode::Normal && n.opacity >= 1.0 && n.extras().mask.is_none();
                    assert!(plain && !matches!(n.kind, NodeKind::Image(_)), "{mode}, {what}: {n:?}");
                });
            }
            let after = drawn(&doc);
            for x in [30, 60, 99, 110, 140, 170] {
                let (a, b) = (before.pixel(x, 100), after.pixel(x, 100));
                let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
                assert!(off <= 8, "{mode}, {what} at {x}: {b:?}, not {a:?}");
            }
        }
    }
}

/// An overprinting gradient leaves the ink below it in place when it is expanded too, and past a hard
/// edge none of the ink that ends there is left.
#[test]
fn an_expanded_overprinting_gradient_leaves_the_ink_below_it() {
    let stops = json!([{"offset": 0, "swatch": "Red Ink"}, {"offset": 0.5, "swatch": "Red Ink"}, {"offset": 0.5, "swatch": "Blue Ink"}, {"offset": 1, "swatch": "Blue Ink"}]);
    // Both inks have faded out at the end of the last one.
    let faded = json!([{"offset": 0, "swatch": "Red Ink"}, {"offset": 0.4, "swatch": "Blue Ink"}, {"offset": 0.8, "color": {"gray": 0}}, {"offset": 1, "color": {"gray": 0}}]);
    for stops in [stops, red_to(json!({"offset": 1, "swatch": "Blue Ink"})), faded] {
        let mut s = two_inks("cmyk");
        square(&mut s, 0.0, 200.0, json!({"color": {"c": 0, "m": 0, "y": 60, "k": 0}}));
        let id = square(&mut s, 20.0, 160.0, json!({"gradient": {"stops": stops}}));
        run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
        // The 80 steps are 2 pt wide, so no pixel lies on an edge between two.
        check_expanded(&mut s, &format!("{stops}"), ("object.expand", json!({"steps": 80})), 8);
    }
}

/// The default steps are narrower than a pixel. Those of an overprinting gradient in one ink go on a little under the
/// next ones, so the art below doesn't show through at their edges, and the plates still have the tints.
#[test]
fn the_narrow_steps_of_an_overprinting_gradient_hide_the_art_below_them() {
    let tint = |tint: i32| red_to(json!({"offset": 1, "swatch": "Red Ink", "tint": tint}));
    for (kind, mode) in ["linear", "radial", "diamond", "conic"].into_iter().flat_map(|kind| ["rgb", "cmyk"].map(|mode| (kind, mode))) {
        let mut s = two_inks(mode);
        let below = if mode == "cmyk" { json!({"c": 0, "m": 0, "y": 0, "k": 100}) } else { json!("#000000") };
        square(&mut s, 0.0, 200.0, json!({"color": below}));
        let id = square(&mut s, 20.0, 160.0, json!({"gradient": {"kind": kind, "stops": tint(20)}}));
        run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
        let postscript = |s: &mut Session| {
            let plate = plate_among(s, &TWO_INKS, "postscript", "Red Ink", "medium").0;
            [30, 60, 120, 150, 170].map(|x| ink_at(&plate, (x, 96)))
        };
        let before = postscript(&mut s);
        check_expanded(&mut s, &format!("{mode}, {kind}"), ("object.expand", json!({})), 4);
        let after = postscript(&mut s);
        let off = before.iter().zip(after).map(|(a, b)| (a - b).abs()).max().unwrap();
        assert!(off <= 3, "{mode}, {kind}: {after:?}, not {before:?}");
    }
}

/// An export that outlines a stroke tells when it shows other colors than the canvas, as a Lab ink does that fades.
#[test]
fn an_export_says_when_an_outlined_stroke_looks_different() {
    for (command, more) in [("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})), ("document.exportEps", json!({}))] {
        for (x, opacity, warns) in [(300, 100, false), (0, 100, true), (0, 50, true), (300, 50, false)] {
            let mut s = two_inks("rgb");
            run(&mut s, "swatch.new", json!({"name": "Lab Violet", "color": {"l": 50, "a": 50, "b": -80}, "spot": true}));
            run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
            let id = gradient_stroke(&mut s, "along", json!([{"offset": 0, "swatch": "Lab Violet"}, {"offset": 1, "color": "#ffffff"}]));
            run(&mut s, "object.move", json!({"ids": [id], "dx": x, "dy": 0}));
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": opacity}));
            let mut p = more.clone();
            p["artboard"] = json!(0);
            p["flattener"] = json!({"strokesToOutlines": true});
            let warnings = run(&mut s, command, p)["warnings"].to_string();
            assert_eq!(warnings.contains("look a little different"), warns, "{command}, {x}, {opacity}%: {warnings}");
        }
    }
}

/// A flattened PDF reports the opaque stroke's lost inks separately from any spot loss in transparent art.
#[test]
fn pdf_distinguishes_outlined_stroke_inks_from_transparent_art_inks() {
    for spot in [false, true] {
        let mut s = two_inks("cmyk");
        gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        square(&mut s, 5.0, 25.0, if spot { red_ink() } else { black() });
        let id = square(&mut s, 10.0, 25.0, json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}}));
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
        let settings = json!({
            "compatibility": "1.3", "preserveEditing": false, "flattener": {"strokesToOutlines": true},
            "output": {"conversion": "destination", "destination": vectorcraft_color::cms::SRGB},
        });
        let warnings = run(&mut s, "document.exportPdf", settings)["warnings"].to_string();
        assert!(warnings.contains("transparency is flattened"), "{warnings}");
        assert!(warnings.contains("Spot colors became process colors"), "{warnings}");
        assert_eq!(warnings.contains(SPOTS_IN_PROCESS), spot, "{warnings}");
    }
}

/// An export tells of the spot inks that outlined strokes lose only for strokes on its pages.
#[test]
fn an_export_says_nothing_about_the_inks_of_a_stroke_outside_its_artboard() {
    let dir = Folder::new("gradient-strokes-beside-the-artboard");
    for (command, more) in [("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})), ("document.exportEps", json!({}))] {
        for (x, warns) in [(300, false), (0, true)] {
            let mut s = two_inks("rgb");
            run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
            let id = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
            run(&mut s, "object.move", json!({"ids": [id], "dx": x, "dy": 0}));
            let mut p = more.clone();
            p["artboard"] = json!(0);
            p["flattener"] = json!({"strokesToOutlines": true});
            let warnings = run(&mut s, command, p)["warnings"].to_string();
            // Nothing here is transparent.
            assert_eq!(warnings.contains("Spot colors became process colors"), warns, "{command}, {x}: {warnings}");
            assert!(!warnings.contains("transparent art"), "{command}, {x}: {warnings}");
        }
        // The stroke is in a see-through group with a rectangle on the exported artboard.
        for (x, warns) in [(300, false), (0, true)] {
            let mut s = two_inks("rgb");
            run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
            let plain = square(&mut s, 20.0, 60.0, json!({"color": "#808080"}));
            let id = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
            run(&mut s, "object.move", json!({"ids": [id], "dx": x, "dy": 0}));
            let group = run(&mut s, "object.group", json!({"ids": [plain, id]}))["id"].clone();
            run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 50}));
            let mut p = more.clone();
            p["artboard"] = json!(0);
            let warnings = run(&mut s, command, p)["warnings"].to_string();
            assert_eq!(warnings.contains("process colors"), warns, "{command}, group, {x}: {warnings}");
        }
        // The stroke is in an unevenly scaled placed document that reaches from the artboard to beside it, with a
        // rectangle on the artboard.
        for (dx, warns) in [(50, false), (-50, true)] {
            let (mut s, mut source) = (two_inks("rgb"), two_inks("rgb"));
            square(&mut source, 20.0, 60.0, json!({"color": "#808080"}));
            let id = gradient_stroke(&mut source, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
            run(&mut source, "object.scale", json!({"sx": 40, "sy": 40}));
            run(&mut source, "object.move", json!({"ids": [id], "dx": dx, "dy": 0}));
            place_stretched(&mut s, &mut source, &dir.file(&format!("{dx}.vectorcraft")), 200.0);
            let mut p = more.clone();
            p["artboard"] = json!(0);
            p["flattener"] = json!({"strokesToOutlines": true});
            let warnings = run(&mut s, command, p)["warnings"].to_string();
            assert_eq!(warnings.contains("Spot colors became process colors"), warns, "{command}, placed, {dx}: {warnings}");
        }
    }
}

/// The stroke in an opacity mask of a placed document prints no ink, so an export gives no ink-loss warning for it,
/// whether the mask is on or off and wherever the object with the mask shows. The same stroke beside the object
/// gives the warning on its artboard.
#[test]
fn an_export_says_nothing_about_the_inks_in_an_opacity_mask() {
    let dir = Folder::new("gradient-strokes-in-opacity-masks");
    for (at, disabled, dx, warns) in [
        ("mask", false, 50.0, false),
        ("mask", false, -50.0, false),
        ("mask", true, -50.0, false),
        ("art", false, 50.0, false),
        ("art", false, -50.0, true),
    ] {
        let what = format!("{at}, disabled: {disabled}, {dx}");
        let (mut s, mut source) = (two_inks("rgb"), two_inks("rgb"));
        // Its stroke becomes an outline in every export.
        let plain = square(&mut source, 20.0, 60.0, json!({"color": "#808080"}));
        run(&mut source, "paint.setStroke", json!({"ids": [plain], "color": "#000000"}));
        let green = square(&mut source, 70.0, 60.0, json!({"color": "#00ff00"}));
        run(&mut source, "object.move", json!({"ids": [green], "dx": dx, "dy": 0}));
        let id = gradient_stroke(&mut source, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        run(&mut source, "object.scale", json!({"sx": 40, "sy": 40}));
        run(&mut source, "object.move", json!({"ids": [id], "dx": dx, "dy": 0}));
        if at == "mask" {
            let d = std::sync::Arc::make_mut(&mut source.doc_mut().unwrap().doc);
            let art = d.remove(NodeId(id)).unwrap();
            let mut mask = vectorcraft_doc::OpacityMask::new((*art).clone(), true);
            mask.disabled = disabled;
            d.node_mut(NodeId(green)).unwrap().extras_mut().mask = Some(Box::new(mask));
        }
        place_stretched(&mut s, &mut source, &dir.file(&format!("{at}-{disabled}-{dx}.vectorcraft")), 200.0);
        if at == "mask" {
            let shows = canvas(&s).pixels.as_chunks::<4>().0.iter().any(|p| p[1] > p[0].saturating_add(8));
            assert_eq!(shows, dx < 0.0, "{what}: the masked square is on the artboard");
        }
        let p = json!({"artboard": 0, "compatibility": "1.3", "preserveEditing": false, "flattener": {"strokesToOutlines": true}});
        let warnings = run(&mut s, "document.exportPdf", p)["warnings"].to_string();
        assert_eq!(warnings.contains("Spot colors became process colors"), warns, "{what}: {warnings}");
    }
}

/// A print job tells of the spot inks that an outlined stroke loses only when the stroke is on a printed artboard.
#[test]
fn a_print_job_says_nothing_about_the_inks_of_a_stroke_on_another_artboard() {
    for (range, warns) in [("1", false), ("2", true)] {
        let mut s = two_inks("rgb");
        run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
        square(&mut s, 20.0, 60.0, json!({"color": "#808080"}));
        let id = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        run(&mut s, "object.move", json!({"ids": [id], "dx": 300, "dy": 0}));
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
        let v = run(&mut s, "file.print", json!({"format": "postscript", "settings": {"artboards": "range", "range": range}}));
        let warnings = v["warnings"].to_string();
        assert_eq!(warnings.contains("Spot colors became process colors"), warns, "{range}: {warnings}");
    }
}

/// A clipping opacity mask keeps ink-loss warnings off the pages where it hides the stroke.
#[test]
fn an_export_says_nothing_about_the_inks_of_a_masked_stroke() {
    for (x, warns) in [(300.0, false), (175.0, true)] {
        let mut s = two_inks("rgb");
        run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200}));
        let mask = square(&mut s, 40.0, 100.0, json!({"color": "#ffffff"}));
        run(&mut s, "object.move", json!({"ids": [mask], "dx": x - 40.0, "dy": 0}));
        let id = gradient_stroke(&mut s, "along", red_to(json!({"offset": 1, "swatch": "Blue Ink"})));
        run(&mut s, "object.move", json!({"ids": [id], "dx": 150, "dy": 0}));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = d.remove(NodeId(mask)).unwrap();
        d.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
        let p = json!({"artboard": 0, "compatibility": "1.3", "preserveEditing": false, "flattener": {"strokesToOutlines": true}});
        let warnings = run(&mut s, "document.exportPdf", p)["warnings"].to_string();
        assert_eq!(warnings.contains("Spot colors became process colors"), warns, "{x}: {warnings}");
    }
}

/// Expand keeps the colors of a gradient of a global process swatch where they aren't tints of it, as in
/// a Perceptual gradient and for a Lab color that fades on screen.
#[test]
fn an_expanded_gradient_of_a_process_swatch_keeps_its_colors() {
    let stops = |swatch: &str| json!([{"offset": 0, "swatch": swatch}, {"offset": 1, "color": "#ffffff"}]);
    let moved = json!([{"offset": 0, "swatch": "Lab Leaf", "midpoint": 30}, {"offset": 1, "color": "#ffffff"}]);
    let tinted = json!([{"offset": 0, "swatch": "Lab Leaf"}, {"offset": 0.5, "swatch": "Lab Leaf", "tint": 50}, {"offset": 1, "color": "#ffffff"}]);
    let gradients = [
        json!({"stops": stops("Leaf"), "method": "perceptual"}),
        json!({"stops": stops("Lab Leaf"), "method": "perceptual"}),
        json!({"stops": stops("Leaf")}),
        json!({"stops": stops("Lab Leaf")}),
        json!({"stops": moved}),
        json!({"stops": tinted}),
        json!({"stops": [{"offset": 0, "swatch": "Lab Leaf"}, {"offset": 1, "color": "#1090d0"}]}),
    ];
    for (mode, gradient) in ["rgb", "cmyk"].into_iter().flat_map(|mode| gradients.iter().map(move |g| (mode, g))) {
        for to in ["objects", "mesh"] {
            // The steps between two Lab colors are mixed in Lab, in a gradient without swatches too.
            if to == "objects" && mode == "rgb" && gradient["stops"][1]["tint"] == 50 {
                continue;
            }
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": mode}));
            run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#1a6030", "global": true}));
            run(&mut s, "swatch.new", json!({"name": "Lab Leaf", "color": {"l": 35, "a": -45, "b": 30}, "global": true}));
            square(&mut s, 20.0, 160.0, json!({"gradient": gradient}));
            let before = canvas(&s);
            let reply = run(&mut s, "object.expand", json!({"gradient": to}));
            let (after, what) = (canvas(&s), format!("{mode}, {gradient}, {to}"));
            assert!(reply["warning"].is_null(), "{what}: {reply}");
            for x in [30, 60, 99, 110, 140, 170] {
                let (a, b) = (before.pixel(x, 100), after.pixel(x, 100));
                let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
                assert!(off <= 8, "{what} at {x}: {b:?}, not {a:?}");
            }
        }
    }
}

/// Where an overprinting gradient has no ink, a PostScript plate keeps what is below, the same ink
/// included, also after Expand.
#[test]
fn an_expanded_gradient_without_ink_leaves_the_same_ink_below_it_in_postscript() {
    let mut s = two_inks("cmyk");
    square(&mut s, 0.0, 200.0, red_ink());
    let white = |offset: f32| json!({"offset": offset, "color": {"c": 0, "m": 0, "y": 0, "k": 0}});
    let id = square(&mut s, 20.0, 160.0, json!({"gradient": {"stops": [{"offset": 0, "swatch": "Red Ink", "tint": 50}, white(0.5), white(1.0)]}}));
    run(&mut s, "object.setOverprint", json!({"ids": [id], "fill": true}));
    let ink = |s: &mut Session| {
        let plate = plate_among(s, &TWO_INKS, "postscript", "Red Ink", "medium").0;
        [30, 60, 120, 150, 170].map(|x| ink_at(&plate, (x, 100)))
    };
    let before = ink(&mut s);
    assert!(before[0] < 60 && before[2..].iter().all(|v| *v >= 98), "{before:?}");
    run(&mut s, "object.expand", json!({"steps": 80}));
    let after = ink(&mut s);
    assert!(before.iter().zip(after).all(|(a, b)| (a - b).abs() <= 3), "{after:?}, not {before:?}");
    // The steps without ink are flat colors too.
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["gradient"], false);
}
