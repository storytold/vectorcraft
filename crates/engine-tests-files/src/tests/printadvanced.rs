//! File → Print › Advanced: simulated overprints print what Overprint Preview shows, Print as
//! Bitmap prints images of the art, and a flattener preset flattens transparency first.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, InlineArt, Node, NodeKind, TextObject, TextRun};
use vectorcraft_pdf::PrintSettings;
use vectorcraft_render::{RenderOptions, Renderer};

use crate::*;

include!("../../../engine/src/tests/support/printadvanced.rs");

/// The pixel of the page `pdf` prints at document point `(x, y)` of the first sheet.
fn printed_pixel(s: &mut Session, settings: Value, (x, y): (f64, f64)) -> [u8; 4] {
    let v = s.execute("file.print", &json!({ "settings": settings })).unwrap();
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let pv = s.execute("print.preview", &json!({ "settings": settings })).unwrap();
    let t: Vec<f64> = pv["sheets"][0]["transform"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let back = vectorcraft_pdf::import(&bytes).unwrap();
    let page = back.artboards[0].rect;
    let (px, py) = (page.x0 + t[0] * x + t[2] * y + t[4], page.y0 + t[1] * x + t[3] * y + t[5]);
    let img = Renderer::new().render_region(&back, Rect::new(px - 0.5, py - 0.5, px + 0.5, py + 0.5), 1.0, true);
    img.pixels[..4].try_into().unwrap()
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
}

#[test]
fn simulated_overprints_print_what_overprint_preview_shows() {
    let (mut s, _) = session();
    let preview = pixels(doc(&s), RenderOptions { overprint_preview: true, ..Default::default() });
    let simulated = vectorcraft_pdf::printed_document(doc(&s), &settings(json!({"advanced": {"overprints": "simulate"}})));
    assert_eq!(pixels(&simulated, RenderOptions::default()), preview, "the same pixels as Overprint Preview");
    assert_ne!(pixels(doc(&s), RenderOptions::default()), preview, "overprinting shows");
    // On the printed page too: where yellow overprints cyan it prints green; discarded, yellow.
    let at = (55.0, 30.0);
    let i = ((30.0 * 2.0) as usize * 400 + (55.0 * 2.0) as usize) * 4;
    let shown: [u8; 4] = preview[i..i + 4].try_into().unwrap();
    let sim = printed_pixel(&mut s, json!({"advanced": {"overprints": "simulate"}}), at);
    assert!(near(sim, shown), "{sim:?} vs {shown:?}");
    let discarded = printed_pixel(&mut s, json!({"advanced": {"overprints": "discard"}}), at);
    assert!(!near(discarded, shown) && discarded[2] < 64 && discarded[0] > 192, "yellow knocks out: {discarded:?}");
}

fn prints_simulated_character_inks(format: &str, options: Value) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, Node, TextObject};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ffff"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 220, "y": 20, "width": 12, "height": 12})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff00ff"})).unwrap();
    s.execute("symbol.new", &json!({"name": "Dot"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut fill_id = None;
    for (x, fills, strokes) in [(20.0, true, false), (110.0, false, true)] {
        let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let style = CharStyle {
            size: 48.0,
            fill: if fills { yellow.clone() } else { Paint::None },
            stroke: if strokes { yellow } else { Paint::None },
            stroke_width: 5.0,
            overprint_fill: fills,
            overprint_stroke: strokes,
            ..Default::default()
        };
        let text = TextObject::point(craft_geom::Point::new(x, 65.0), "H", style);
        let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        if fills {
            fill_id = Some(node.id.0);
        }
        d.insert(d.default_layer(), usize::MAX, node).unwrap();
    }
    s.execute("text.insertInline", &json!({"id": fill_id.unwrap(), "at": 1, "symbol": "Dot"})).unwrap();

    let settings = json!({"autoRotate": false, "advanced": options});
    let result = s.execute("file.print", &json!({"format": format, "settings": settings})).unwrap();
    let bytes = vectorcraft_format::base64_decode(result["dataBase64"].as_str().unwrap()).unwrap();
    let printed = if format == "postscript" { vectorcraft_eps::import(&bytes).unwrap().document } else { vectorcraft_pdf::import(&bytes).unwrap() };
    let page = printed.artboards[0].rect;
    let preview = s.execute("print.preview", &json!({"settings": settings})).unwrap();
    let transform: Vec<_> = preview["sheets"][0]["transform"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let at = craft_geom::Affine::new(transform.try_into().unwrap());
    let mut renderer = Renderer::new();
    for (label, source) in [("fill", Rect::new(0.0, 0.0, 100.0, 100.0)), ("stroke", Rect::new(100.0, 0.0, 200.0, 100.0))] {
        let region = at.transform_rect_bbox(source) + page.origin().to_vec2();
        let image = renderer.render_region(&printed, region, 1.0, true);
        let (pixels, _) = image.pixels.as_chunks::<4>();
        let green = pixels.iter().filter(|p| p[1] > 128 && p[1].saturating_sub(p[0].max(p[2])) >= 64).count();
        assert!(green > 20, "{format} should print green where the overprinting character {label} overlaps cyan, got {green} green pixels");
        if label == "fill" {
            let magenta = pixels.iter().filter(|p| p[0].min(p[2]).saturating_sub(p[1]) >= 64).count();
            assert!(magenta > 20, "{format} should still show the inline magenta dot, got {magenta} magenta pixels");
        }
    }
}

#[test]
fn bitmap_print_simulates_character_overprints() {
    prints_simulated_character_inks("pdf", json!({"overprints": "simulate", "printAsBitmap": true}));
}

#[test]
fn flattened_postscript_simulates_character_overprints() {
    prints_simulated_character_inks("postscript", json!({"overprints": "simulate"}));
}

/// An Inner Glow in Difference turns its object into images before the plates are made. The spot
/// ink of the object still prints on its plate.
#[test]
fn a_spot_ink_under_an_inner_glow_in_difference_prints_on_its_plate() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 10, "width": 80, "height": 80})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"swatch": "Ink", "ids": [id]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [id]})).unwrap();
    let glow = json!({"mode": "difference", "color": "#ffffff", "blur": 5});
    s.execute("effect.apply", &json!({"effect": "stylize.innerGlow", "params": glow, "ids": [id]})).unwrap();
    // The plate of Ink is the only sheet.
    let inks = ["Cyan", "Magenta", "Yellow", "Black"].map(|name| json!({"name": name, "print": false}));
    let gray = printed_pixel(&mut s, json!({"output": {"mode": "separations", "inks": inks}}), (60.0, 50.0));
    assert!(near(gray, [0, 0, 0, 255]), "solid ink: {gray:?}");
}

/// Separations expand a Repeater with sampled colors before the flattener preset flattens the art,
/// so the copy that prints no longer shows that the Repeater lost its distortion.
#[test]
fn flattened_separations_warn_of_a_distorted_repeater_that_stays_live() {
    use vectorcraft_render::effects::{REPEATER_UNDISTORTED, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let [boundary, art] =
        [50, 10].map(|side| s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
    let repeater = json!({"ids": [boundary, art], "boundary": boundary, "distorted": true, "colorizer": "backdropContent"});
    s.execute("object.repeater.make", &repeater).unwrap();
    let set = json!({"output": {"mode": "separations"}, "advanced": {"flattenerPreset": "low"}});
    for format in ["pdf", "postscript"] {
        let mut warned = || {
            let out = s.execute("file.print", &json!({"format": format, "settings": set})).unwrap();
            out["warnings"].as_array().unwrap().iter().filter(|w| *w == REPEATER_UNDISTORTED).count()
        };
        assert_eq!(warned(), 0, "{format}: the Repeater fits in the allowance");
        assert_eq!(with_repeater_allowance(0, warned), 1, "{format}: the Repeater prints undistorted");
    }
}

/// The middle step of a blend from one spot color to another prints on the first one's plate when a
/// key has a geometry effect, also with a raster effect elsewhere on the page, which is rendered first.
#[test]
fn separations_blend_spot_colors_with_effects_beside_a_raster_effect() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let mut rect = |x: i32, y: i32, side: i32| {
        s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap()
    };
    let (keys, beside) = ([rect(10, 10, 40), rect(130, 10, 40)], rect(150, 70, 20));
    for (id, name) in keys.into_iter().zip(["Ink A", "Ink B"]) {
        s.execute("swatch.new", &json!({"name": name, "color": "#c08040", "spot": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "swatch": name})).unwrap();
    }
    s.execute("effect.apply", &json!({"ids": [keys[0]], "effect": "distort.transform", "params": {"moveH": 2}})).unwrap();
    s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap();
    let inks: Vec<Value> = ["Cyan", "Magenta", "Yellow", "Black", "Ink B"].map(|name| json!({"name": name, "print": false})).into();
    let set = json!({"output": {"mode": "separations", "inks": inks}});
    for shadow in [false, true] {
        if shadow {
            s.execute("effect.apply", &json!({"ids": [beside], "effect": "stylize.dropShadow"})).unwrap();
        }
        let step = printed_pixel(&mut s, set.clone(), (90.0, 30.0));
        assert!((40..=215).contains(&step[0]), "a raster effect beside it: {shadow}, {step:?}");
    }
}

/// An envelope and a blend whose contents have copying effects are written with one warning each when
/// their baked art does not fit in the allowance, and without one when it does.
#[test]
fn an_export_warns_once_of_live_objects_whose_effects_do_not_fit() {
    use vectorcraft_render::effects::{ART_LEFT_OUT, BLEND_STEPS_LEFT_OUT, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let [bent, first, last] =
        [10, 60, 150].map(|x| s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone());
    let copies = json!({"ids": [bent, first, last], "effect": "distort.transform", "params": {"moveV": 5, "copies": 3}});
    s.execute("effect.apply", &copies).unwrap();
    s.execute("select.set", &json!({"ids": [first, last]})).unwrap();
    s.execute("object.blend.make", &json!({"steps": 2})).unwrap();
    s.execute("select.set", &json!({"ids": [bent]})).unwrap();
    s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap();
    for (what, command, params) in [
        ("SVG", "document.export", json!({"format": "svg"})),
        ("PDF", "document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
    ] {
        let mut warned = || {
            let out = s.execute(command, &params).unwrap();
            let warnings: Vec<_> = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten().collect();
            [ART_LEFT_OUT, BLEND_STEPS_LEFT_OUT].map(|text| warnings.iter().filter(|w| **w == text).count())
        };
        assert_eq!((warned(), with_repeater_allowance(0, warned)), ([0, 0], [1, 1]), "{what}");
    }
}

/// An effect whose plug-in is missing gives one warning in each file and print job that holds its art,
/// also beside a raster effect, for which the document is baked before the writer gets it. A hidden
/// object, one off the artboard and an effect that is applied in full give none.
#[test]
fn an_export_warns_once_of_an_effect_left_incomplete_in_the_art_it_holds() {
    use vectorcraft_doc::Effect;
    use vectorcraft_engine::cmd::rasterfx::with_png_export_warnings;
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let [on_page, beside, off_page] = [10, 100, 400].map(|x| {
        let made = s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 20, "height": 20})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    });
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let absent = || effect("plugin.test.engine.exportabsent", json!({}));
    let mut wrong = vec![];
    for (state, incomplete, visible, shadow, want) in [
        ("whole", None, true, false, 0),
        ("incomplete", Some(on_page), true, false, 1),
        ("beside a shadow", Some(on_page), true, true, 1),
        ("hidden", Some(on_page), false, true, 0),
        ("off the artboard", Some(off_page), true, true, 0),
    ] {
        s.edit("Set Up", |d, _| {
            for id in [on_page, beside, off_page] {
                let n = d.node_mut(id).unwrap();
                n.visible = visible || id != on_page;
                n.appearance.effects = if incomplete == Some(id) { vec![absent()] } else { vec![] };
                n.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
                if shadow && id == beside {
                    n.appearance.effects.push(effect("stylize.dropShadow", json!({})));
                }
            }
            Ok(())
        })
        .unwrap();
        for (command, params) in [
            ("document.export", json!({"format": "svg", "artboard": 0})),
            ("document.export", json!({"format": "eps", "useArtboards": true})),
            ("document.export", json!({"format": "dxf", "useArtboards": true})),
            ("document.export", json!({"format": "emf"})),
            ("document.export", json!({"format": "wmf"})),
            ("document.export", json!({"format": "hpgl"})),
            ("document.export", json!({"format": "cmx"})),
            ("document.export", json!({"format": "ai", "editingData": false})),
            ("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
            ("file.print", json!({"format": "pdf"})),
            ("file.print", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}})),
            ("file.print", json!({"format": "postscript"})),
            ("document.export", json!({"format": "png", "artboard": 0})),
            ("document.export", json!({"format": "png8", "artboard": 0})),
            ("document.export", json!({"format": "jpg", "artboard": 0})),
            ("document.export", json!({"format": "tiff", "artboard": 0})),
            ("document.export", json!({"format": "psd", "artboard": 0})),
            ("document.export", json!({"format": "gif", "artboard": 0})),
            ("document.export", json!({"format": "webp", "artboard": 0})),
            ("document.export", json!({"format": "jxl", "artboard": 0})),
            ("document.export", json!({"format": "bmp", "artboard": 0})),
            ("document.export", json!({"format": "tga", "artboard": 0})),
            ("document.exportForWeb", json!({"format": "png24"})),
            ("document.exportForWeb.preview", json!({"format": "png24"})),
            ("document.exportForWeb.saveColorTable", json!({"format": "png8"})),
            ("webExport.optimizeToFileSize", json!({"format": "png24", "desiredK": 100})),
        ] {
            let out = s.execute(command, &params).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            let got = warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count();
            if got != want {
                wrong.push(format!("{state}, {command} {params}: {got}"));
            }
        }
        // `ui.render`, `screenshot` and `render_preview` draw the artboard this way.
        let doc = &s.doc().unwrap().doc;
        let (_, warnings) = with_png_export_warnings(doc, Default::default(), 0, doc.artboards[0].rect, None, |_| ());
        let got = warnings.iter().filter(|w| *w == INCOMPLETE_EFFECTS).count();
        if got != want {
            wrong.push(format!("{state}, a PNG of the artboard: {got}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An incomplete effect of an object off the artboard gives no warning in an image of the artboard when the object is in a
/// group or a layer with an object on the artboard. An effect of the group that is turned off, and a fill without a
/// paint, change nothing. The same effect on the object on the artboard gives the warning.
#[test]
fn an_image_does_not_warn_of_an_incomplete_effect_off_the_artboard_in_a_group() {
    use vectorcraft_doc::{Effect, LayerColor};
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    let absent = |visible| Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible };
    for around in ["a group", "a layer"] {
        for look in ["no look", "an effect that is turned off", "a fill without a paint"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            let squares = [10.0, 400.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
            s.edit("Set Up", |d, _| {
                let members = squares.iter().map(|id| d.remove(*id).unwrap()).collect();
                let id = d.alloc_id();
                let mut group = if around == "a layer" { Node::layer(id, "Squares", LayerColor::Preset(1)) } else { Node::group(id, vec![]) };
                *group.children_mut().unwrap() = members;
                match look {
                    "an effect that is turned off" => group.appearance.effects = vec![absent(false)],
                    "a fill without a paint" => group.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into(),
                    _ => {}
                }
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
                Ok(())
            })
            .unwrap();
            for (place, want) in [(1, 0), (0, 1)] {
                s.edit("Set Up", |d, _| {
                    for (i, id) in squares.iter().enumerate() {
                        d.node_mut(*id).unwrap().appearance.effects = if i == place { vec![absent(true)] } else { vec![] };
                    }
                    Ok(())
                })
                .unwrap();
                for (command, params) in [
                    ("document.export", json!({"format": "png", "artboard": 0})),
                    ("document.export", json!({"format": "jpg", "artboard": 0})),
                    ("document.exportForWeb", json!({"format": "png24"})),
                ] {
                    let out = s.execute(command, &params).unwrap();
                    let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
                    let got = warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count();
                    assert_eq!(got, want, "{around}, {look}, square {place}, {command} {params}");
                }
            }
        }
    }
}

/// An image tells of an incomplete effect in the symbol, pattern tile, opacity mask or brush that its art draws
/// with, and not when the object that uses it is off the artboard.
#[test]
fn an_image_warns_of_an_effect_left_incomplete_in_the_art_an_object_draws_with() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{Effect, OpacityMask, Symbol};
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    let square = |x: f64| {
        let path = shapes::rectangle(Rect::new(x, 20.0, x + 20.0, 40.0));
        Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let mut wrong = vec![];
    for resource in ["symbol", "pattern", "mask", "brush"] {
        for (x, incomplete, want) in [(40.0, true, 1), (400.0, true, 0), (40.0, false, 0)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            s.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 20, "height": 20})).unwrap();
            s.edit("Set Up", |d, _| {
                let mut art = square(if resource == "mask" { x } else { 0.0 });
                let id = if incomplete { "plugin.test.engine.exportabsent" } else { "path.offsetPath" };
                art.appearance.effects = vec![Effect { id: id.into(), params: json!({}), visible: true }];
                let mut user = square(x);
                match resource {
                    "symbol" => {
                        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: false });
                        user = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((x, 0.0)) });
                    }
                    "pattern" => {
                        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
                        user.appearance = Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0).into();
                    }
                    "mask" => user.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true))),
                    _ => {
                        let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
                        vectorcraft_brush::store(d, &[Brush { name: "Mark".into(), kind }]);
                        user.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
                        user.appearance.stroke_mut().unwrap().brush = Some("Mark".into());
                    }
                }
                user.id = d.alloc_id();
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, user)?;
                Ok(())
            })
            .unwrap();
            for (command, params) in [
                ("document.export", json!({"format": "png", "artboard": 0})),
                ("document.export", json!({"format": "psd", "artboard": 0})),
                ("document.exportForWeb", json!({"format": "png24"})),
            ] {
                let out = s.execute(command, &params).unwrap();
                let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
                let got = warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count();
                if got != want {
                    wrong.push(format!("{resource} at {x}, incomplete: {incomplete}, {command} {params}: {got}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An image shows the members of a clip group only inside its clipping path, so an incomplete effect of a member
/// outside the path gives no warning.
#[test]
fn an_image_warns_of_an_incomplete_effect_in_a_clip_group_only_inside_its_clipping_path() {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    for (x, want) in [(20.0, 1), (100.0, 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let [clip, member, whole] = [10.0, x, 15.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        s.edit("Set Up", |d, _| {
            d.node_mut(clip).unwrap().set_clipping_path(true);
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            d.node_mut(member).unwrap().appearance.effects = vec![absent];
            let group = d.alloc_id();
            d.wrap(&[clip, member, whole], |children| Node::new(group, NodeKind::Group { children, clip: true })).unwrap();
            Ok(())
        })
        .unwrap();
        for (command, params) in [
            ("document.export", json!({"format": "png", "artboard": 0})),
            ("document.export", json!({"format": "psd", "artboard": 0})),
            ("document.exportForWeb", json!({"format": "png24"})),
        ] {
            let out = s.execute(command, &params).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            assert_eq!(warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count(), want, "a member at {x}, {command} {params}");
        }
    }
}

/// Save for Web tells of an incomplete effect in the slices that it writes, and a PSD of one on a hidden layer that it
/// keeps.
#[test]
fn an_image_warns_of_incomplete_effects_only_in_the_slices_and_layers_it_holds() {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let object = super::rect(&mut s, 20.0, 20.0, 20.0, 20.0);
    s.edit("Set Up", |d, _| {
        let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
        d.node_mut(object).unwrap().appearance.effects = vec![absent];
        Ok(())
    })
    .unwrap();
    let warned = |s: &mut Session, command: &str, params: &Value| {
        let out = s.execute(command, params).unwrap();
        let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
        warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count()
    };
    // The slices are the two halves of the artboard, and the object is in the first.
    let slices = [0, 100].map(|x| {
        let made = s.execute("object.slice.create", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
        made["id"].clone()
    });
    for (id, want) in slices.into_iter().zip([1, 0]) {
        s.execute("object.slice.select", &json!({"slices": [id]})).unwrap();
        assert_eq!(warned(&mut s, "document.exportForWeb", &json!({"format": "png24", "slices": "selected"})), want, "slice {id}");
    }
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    for (params, want) in [
        (json!({"format": "psd", "hiddenLayers": true}), 1),
        (json!({"format": "psd", "hiddenLayers": true, "layers": false}), 0),
        (json!({"format": "psd"}), 0),
    ] {
        assert_eq!(warned(&mut s, "document.export", &params), want, "{params}");
    }
}

/// A document of 200 by 100 pt with a distorted Repeater at each of `places` across.
fn distorted_repeaters(places: &[i32]) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    for x in places {
        let [boundary, art] = [50, 10].map(|side| {
            let made = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": side, "height": side})).unwrap();
            made["id"].as_u64().unwrap()
        });
        s.execute("effect.apply", &json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
        s.execute("object.repeater.make", &json!({"ids": [boundary, art], "boundary": boundary, "distorted": true})).unwrap();
    }
    s
}

/// How many warnings of an incomplete effect an export gives when it may distort `limit` objects. The limit is the whole
/// process's, so a test that uses it runs in a process of its own ([`crate::tests::in_own_process`]).
fn incomplete_warnings(s: &mut Session, (command, params): (&str, &Value), limit: usize) -> usize {
    let out = vectorcraft_doc::live::with_max_generated(limit, || s.execute(command, params).unwrap());
    let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
    warnings.filter(|w| **w == vectorcraft_render::effects::INCOMPLETE_EFFECTS).count()
}

/// The least limit at which the export of `alone`, which has one distorted Repeater, gives no warning.
fn limit_of_one_repeater(alone: &mut Session, export: (&str, &Value)) -> usize {
    assert_eq!(incomplete_warnings(alone, export, 0), 1, "a Repeater past the limit is incomplete");
    (1..1000).find(|limit| incomplete_warnings(alone, export, *limit) == 0).expect("a limit that one Repeater fits in")
}

/// Two Repeaters share the limit of the distorted copies of one export. The one on the artboard is
/// incomplete only when the other is distorted before it.
#[test]
fn an_export_warns_of_a_shared_effect_limit_only_when_other_art_takes_it_first() {
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_of_a_shared_effect_limit_only_when_other_art_takes_it_first") {
        return;
    }
    let document = distorted_repeaters;
    let cmx = json!({"format": "cmx", "useArtboards": true});
    let warned = |s: &mut Session, limit: usize| incomplete_warnings(s, ("document.export", &cmx), limit);
    let mut alone = document(&[10]);
    let limit = limit_of_one_repeater(&mut alone, ("document.export", &cmx));
    assert_eq!(warned(&mut document(&[10, 400]), limit), 0, "the Repeater on the artboard is distorted first");
    assert_eq!(warned(&mut document(&[400, 10]), limit), 1, "the other one takes the limit");
    // The file leaves hidden art out, so a hidden Repeater takes nothing. The last one is incomplete beside the artboard.
    let mut hidden = document(&[400, 10, 700]);
    hidden
        .edit("Hide", |d, _| {
            let first = d.layers[0].children().unwrap()[0].id;
            d.node_mut(first).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
    assert_eq!(warned(&mut hidden, limit), 0, "a hidden Repeater before the one on the artboard");
    // The art of a placed file is distorted before the layers, so a file above the Repeater takes the limit too.
    let dir = crate::tests_links::Folder::new("placed-effect-limit");
    let src = dir.file("repeater.vectorcraft");
    alone.execute("file.saveCopy", &json!({"path": src})).unwrap();
    for clipped in [false, true] {
        let mut below = document(&[10]);
        let file = below.execute("file.place", &json!({"path": src, "at": [400, 10]})).unwrap()["ids"][0].clone();
        if clipped {
            let clip = below.execute("shape.rectangle", &json!({"x": 390, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
            below.execute("object.clippingMask.make", &json!({"ids": [file, clip]})).unwrap();
        }
        // At `limit` the art of the file is as large as the limit, so the export leaves it out and it takes nothing.
        assert_eq!(warned(&mut below, limit), 0, "the file is left out, clipped: {clipped}");
        assert_eq!(warned(&mut below, 2 * limit - 1), 1, "a placed file beside the artboard takes the limit, clipped: {clipped}");
        assert_eq!(warned(&mut below, 2 * limit), 0, "room for both, clipped: {clipped}");
    }
    // Of a group above the Repeater only its files are distorted first. This file has nothing to distort.
    let plain = dir.file("plain.vectorcraft");
    let mut source = document(&[]);
    source.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    source.execute("file.saveCopy", &json!({"path": plain})).unwrap();
    let mut grouped = document(&[10, 700]);
    let beside = grouped.doc().unwrap().doc.layers[0].children().unwrap()[1].id.0;
    let file = grouped.execute("file.place", &json!({"path": plain, "at": [400, 10]})).unwrap()["ids"][0].clone();
    let group = grouped.execute("object.group", &json!({"ids": [beside, file]})).unwrap()["id"].clone();
    grouped.execute("effect.apply", &json!({"ids": [group], "effect": "distort.transform", "params": {"moveH": 5}})).unwrap();
    assert_eq!(warned(&mut grouped, limit), 0, "the Repeater in a group with an effect is distorted last");
}

/// Each artboard of an image export and each slice of Save for Web is a picture of its own. Each Repeater in it has a
/// limit of its own, and the whole check of the picture has twice that limit. A Repeater in one picture takes nothing
/// from the limit of another.
#[test]
fn an_image_warns_of_an_effect_limit_only_when_one_picture_passes_it() {
    if !crate::tests::in_own_process("tests::printadvanced::an_image_warns_of_an_effect_limit_only_when_one_picture_passes_it") {
        return;
    }
    // The pictures are two artboards, or two slices that are the halves of one artboard.
    let document = |places: &[i32], sliced: bool| {
        let mut s = distorted_repeaters(places);
        if sliced {
            for x in [0, 100] {
                s.execute("object.slice.create", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
            }
        } else {
            s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 200, "height": 100})).unwrap();
        }
        s
    };
    for (command, params, sliced) in [
        ("document.export", json!({"format": "png", "useArtboards": true}), false),
        ("document.export", json!({"format": "psd", "useArtboards": true}), false),
        ("document.export", json!({"format": "psd", "useArtboards": true, "layers": false}), false),
        ("document.exportForWeb", json!({"format": "png24", "slices": "all"}), true),
    ] {
        let export = (command, &params);
        let other = if sliced { 110 } else { 310 };
        let limit = limit_of_one_repeater(&mut document(&[10], sliced), export);
        let mut apart = document(&[10, other], sliced);
        assert_eq!(incomplete_warnings(&mut apart, export, limit), 0, "one Repeater in each picture, {command} {params}");
        assert_eq!(incomplete_warnings(&mut apart, export, limit - 1), 1, "a Repeater past the limit, {command} {params}");
        let mut together = document(&[10, 10], sliced);
        assert_eq!(incomplete_warnings(&mut together, export, limit), 0, "two Repeaters in one picture, {command} {params}");
        let mut many = document(&[10, 10, 10], sliced);
        assert_eq!(incomplete_warnings(&mut many, export, limit), 1, "more than one check may make, {command} {params}");
    }
}

/// A picture shows each of two Repeaters that do not fit in the limit of a vector file together, and only the file tells
/// of an incomplete effect. In a group whose effect draws both, the picture has one limit for the two as well, and it
/// tells of the effect whenever it is not drawn in full.
#[test]
fn a_picture_does_not_tell_of_a_limit_that_only_a_vector_file_has() {
    if !crate::tests::in_own_process("tests::printadvanced::a_picture_does_not_tell_of_a_limit_that_only_a_vector_file_has") {
        return;
    }
    let document = |places: &[i32], grouped: bool| {
        let mut s = distorted_repeaters(places);
        if grouped {
            let ids: Vec<u64> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
            let group = s.execute("object.group", &json!({"ids": ids})).unwrap()["id"].clone();
            s.execute("effect.apply", &json!({"ids": [group], "effect": "distort.transform", "params": {"moveH": 5}})).unwrap();
        }
        s
    };
    let svg = json!({"format": "svg", "useArtboards": true});
    let png = json!({"format": "png", "useArtboards": true});
    let web = json!({"format": "png24"});
    for grouped in [false, true] {
        let limit = limit_of_one_repeater(&mut document(&[10], grouped), ("document.export", &svg));
        let mut two = document(&[10, 60], grouped);
        assert_eq!(incomplete_warnings(&mut two, ("document.export", &svg), limit), 1, "a vector file, grouped: {grouped}");
        let doc = two.doc().unwrap().doc.clone();
        let picture = |most| {
            let draw = || Renderer::for_pictures().render_region_with(&doc, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0, &Default::default());
            vectorcraft_doc::live::with_max_generated(most, draw).pixels
        };
        let whole = picture(vectorcraft_doc::live::MAX_GENERATED);
        // The effect of a group draws both Repeaters in one evaluation.
        for (most, complete) in [(limit, !grouped), (2 * limit - 1, !grouped), (2 * limit, true)] {
            assert_eq!(picture(most) == whole, complete, "the picture with room for {most} objects, grouped: {grouped}");
            for (command, params) in [("document.export", &png), ("document.exportForWeb", &web)] {
                let warnings = incomplete_warnings(&mut two, (command, params), most);
                assert_eq!(warnings, usize::from(!complete), "{command} with room for {most} objects, grouped: {grouped}");
            }
        }
        for (command, params) in [("document.export", &png), ("document.exportForWeb", &web)] {
            assert_eq!(incomplete_warnings(&mut two, (command, params), 0), 1, "a Repeater past its own limit, {command}, grouped: {grouped}");
        }
    }
}

/// An incomplete effect of an object at 0% opacity gives a picture no warning, whether the object, its group or its layer
/// has that opacity. In a knockout group or page the object still hides what is behind it, so it counts.
#[test]
fn a_picture_does_not_tell_of_an_incomplete_effect_at_0_opacity() {
    use vectorcraft_doc::Knockout;
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    for (clear, knockout, want) in [
        ("nothing", "nothing", 1),
        ("the object", "nothing", 0),
        ("the group", "nothing", 0),
        ("the layer", "nothing", 0),
        ("the object", "the page", 1),
        ("the object", "the group", 1),
        ("the object", "another group", 0),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let [object, other] = [20.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        let group = s.execute("object.group", &json!({"ids": [object.0, other.0]})).unwrap()["id"].as_u64().unwrap();
        s.edit("Set Up", |d, _| {
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            d.node_mut(object).unwrap().appearance.effects = vec![absent];
            let id = match clear {
                "the object" => object,
                "the group" => NodeId(group),
                _ => d.layers[0].id,
            };
            d.node_mut(id).unwrap().opacity = if clear == "nothing" { 1.0 } else { 0.0 };
            d.page_knockout = knockout == "the page";
            if knockout == "the group" {
                d.node_mut(NodeId(group)).unwrap().knockout = Knockout::On;
            }
            if knockout == "another group" {
                let mut beside = Node::group(d.alloc_id(), vec![]);
                beside.knockout = Knockout::On;
                let mut member = d.node(other).unwrap().clone();
                member.id = d.alloc_id();
                beside.children_mut().unwrap().push(Arc::new(member));
                d.insert(Some(d.layers[0].id), 0, beside).unwrap();
            }
            Ok(())
        })
        .unwrap();
        for (command, params) in [("document.export", json!({"format": "png", "artboard": 0})), ("document.exportForWeb", json!({"format": "png24"}))]
        {
            let out = s.execute(command, &params).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            let got = warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count();
            assert_eq!(got, want, "0% opacity: {clear}, knockout: {knockout}, {command}");
        }
    }
}

/// An incomplete effect of a member at 0% opacity gives a picture no warning in a group whose effect draws each member
/// as it would without the others. With a Warp, a fill of the group or a knockout group, the member still counts.
#[test]
fn a_picture_does_not_tell_of_an_incomplete_effect_at_0_opacity_in_a_group_with_an_effect() {
    use vectorcraft_doc::Knockout;
    use vectorcraft_render::effects::new_effect;

    let transform = || Some(new_effect("distort.transform", &json!({"moveH": 5})).unwrap());
    let copy = || Some(new_effect("distort.transform", &json!({"moveH": 5, "copies": 1})).unwrap());
    let shadow = || Some(new_effect("stylize.dropShadow", &json!({"x": 5, "y": 5, "blur": 2})).unwrap());
    let warp = || Some(new_effect("warp.arc", &json!({"bend": 10})).unwrap());
    for (case, opacity, effect, want) in [
        ("a group with a Transform", 1.0, transform(), 1),
        ("a group with a Transform", 0.0, transform(), 0),
        ("a group in a group with a Transform", 1.0, transform(), 1),
        ("a group in a group with a Transform", 0.0, transform(), 0),
        ("a knockout group with a Transform", 0.0, transform(), 1),
        ("a group with a Transform that makes a copy", 0.0, copy(), 1),
        ("a group with a shadow", 0.0, shadow(), 0),
        ("a group with a Warp", 0.0, warp(), 1),
        ("a group with a fill", 0.0, None, 1),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let [object, other] = [20.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        let mut group = s.execute("object.group", &json!({"ids": [object.0, other.0]})).unwrap()["id"].as_u64().unwrap();
        if case == "a group in a group with a Transform" {
            let beside = super::rect(&mut s, 60.0, 20.0, 20.0, 20.0);
            group = s.execute("object.group", &json!({"ids": [group, beside.0]})).unwrap()["id"].as_u64().unwrap();
        }
        s.edit("Set Up", |d, _| {
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            let member = d.node_mut(object).unwrap();
            member.appearance.effects = vec![absent];
            member.opacity = opacity;
            let around = d.node_mut(NodeId(group)).unwrap();
            if case == "a group with a fill" {
                around.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            }
            if case == "a knockout group with a Transform" {
                around.knockout = Knockout::On;
            }
            around.appearance.effects.extend(effect);
            Ok(())
        })
        .unwrap();
        assert_eq!(picture_incomplete_warnings(&mut s), want, "{case}, a member at opacity {opacity}");
    }
}

/// An incomplete effect of a member of a clip group counts in a picture where the clipping path shows the stroke of the
/// member. A Transform effect that scales the two and not the stroke moves the stroke into the clipping path.
#[test]
fn a_picture_tells_of_an_incomplete_effect_when_a_scale_moves_the_stroke_into_the_clipping_path() {
    use vectorcraft_render::effects::new_effect;

    for (params, want) in [(json!({"moveH": 5}), 0), (json!({"scaleH": 50, "scaleV": 50}), 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let [outline, shown] = [(0.0, 40.0), (10.0, 20.0)].map(|(x, width)| super::rect(&mut s, x, 20.0, width, 20.0));
        // The stroke begins 10 pt beside the clipping path, and 5 pt inside it at half the size.
        let object = super::rect(&mut s, 70.0, 20.0, 20.0, 20.0);
        s.edit("Set Up", |d, _| {
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0);
            // The box that the export measures has room for the longest miter of a stroke with miter joins.
            look.stroke_mut().unwrap().join = vectorcraft_doc::LineJoin::Round;
            let member = d.node_mut(object).unwrap();
            member.appearance = look.into();
            member.appearance.effects = vec![absent];
            let mut members: Vec<Arc<Node>> = [outline, shown, object].iter().map(|id| d.remove(*id).unwrap()).collect();
            let path = Arc::make_mut(&mut members[0]);
            path.appearance = Appearance::default().into();
            path.set_clipping_path(true);
            let mut group = Node::group(d.alloc_id(), members);
            group.set_clips(true);
            group.appearance.effects = vec![new_effect("distort.transform", &params).unwrap()];
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(picture_incomplete_warnings(&mut s), want, "{params}");
    }
}

/// An incomplete effect of a member of a group that clips counts in a picture at 0% opacity too, because the clipping
/// region has the shape of the member.
#[test]
fn a_picture_tells_of_an_incomplete_effect_at_0_opacity_in_a_clipping_path() {
    use vectorcraft_render::effects::new_effect;

    for effect in [None, Some(new_effect("distort.transform", &json!({"moveH": 5})).unwrap())] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let ids = [20.0, 60.0, 20.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        let moves = effect.is_some();
        s.edit("Set Up", |d, _| {
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            let member = d.node_mut(ids[0]).unwrap();
            member.appearance.effects = vec![absent];
            member.opacity = 0.0;
            let [first, second, shown] = ids.map(|id| d.remove(id).unwrap());
            let mut outline = Node::group(d.alloc_id(), vec![first, second]);
            outline.set_clipping_path(true);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(outline), shown]);
            group.set_clips(true);
            group.appearance.effects.extend(effect);
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(picture_incomplete_warnings(&mut s), 1, "with a Transform effect: {moves}");
    }
}

/// An incomplete effect of a member of a group with a Transform effect counts in a picture where the group draws the
/// member. With a Warp, which bends the members together, it counts wherever the member is.
#[test]
fn a_picture_tells_of_an_incomplete_effect_in_a_group_where_its_effect_draws_it() {
    use vectorcraft_render::effects::{INCOMPLETE_EFFECTS, new_effect};

    for (x, effect, params, want) in [
        (400.0, "distort.transform", json!({"moveH": 5}), 0),
        (400.0, "distort.transform", json!({"moveH": -350}), 1),
        (20.0, "distort.transform", json!({"moveH": 5}), 1),
        (400.0, "warp.arc", json!({"bend": 10}), 1),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        // The long object shows on the artboard wherever the effect moves it.
        let long = super::rect(&mut s, 10.0, 60.0, 560.0, 20.0);
        let object = super::rect(&mut s, x, 20.0, 20.0, 20.0);
        let group = s.execute("object.group", &json!({"ids": [long.0, object.0]})).unwrap()["id"].as_u64().unwrap();
        s.edit("Set Up", |d, _| {
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            d.node_mut(object).unwrap().appearance.effects = vec![absent];
            d.node_mut(NodeId(group)).unwrap().appearance.effects = vec![new_effect(effect, &params).unwrap()];
            Ok(())
        })
        .unwrap();
        for (command, export) in [("document.export", json!({"format": "png", "artboard": 0})), ("document.exportForWeb", json!({"format": "png24"}))]
        {
            let out = s.execute(command, &export).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            let got = warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count();
            assert_eq!(got, want, "a member at {x}, {effect} {params}, {command}");
        }
    }
}

/// An incomplete effect of the boundary that distorts a Repeater counts in a picture where the group around the Repeater
/// draws it. It does not count for a Repeater at 0% opacity or off the artboard.
#[test]
fn a_picture_tells_of_the_incomplete_distortion_of_a_repeater_where_its_group_draws_it() {
    use vectorcraft_render::effects::new_effect;

    for (x, opacity, move_h, want) in [(400.0, 1.0, 5, 0), (400.0, 1.0, -350, 1), (20.0, 1.0, 5, 1), (20.0, 0.0, 5, 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        // The long object shows on the artboard wherever the effect moves it.
        let long = super::rect(&mut s, 10.0, 60.0, 560.0, 20.0);
        let [boundary, art] = [50.0, 10.0].map(|side| super::rect(&mut s, x, 10.0, side, side));
        s.edit("Set Up", |d, _| {
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            d.node_mut(boundary).unwrap().appearance.effects = vec![new_effect("distort.transform", &json!({"moveH": 20})).unwrap(), absent];
            Ok(())
        })
        .unwrap();
        let params = json!({"ids": [boundary.0, art.0], "boundary": boundary.0, "distorted": true});
        let repeater = s.execute("object.repeater.make", &params).unwrap()["id"].as_u64().unwrap();
        let group = s.execute("object.group", &json!({"ids": [long.0, repeater]})).unwrap()["id"].as_u64().unwrap();
        s.edit("Set Up", |d, _| {
            d.node_mut(NodeId(repeater)).unwrap().opacity = opacity;
            d.node_mut(NodeId(group)).unwrap().appearance.effects = vec![new_effect("distort.transform", &json!({"moveH": move_h})).unwrap()];
            Ok(())
        })
        .unwrap();
        assert_eq!(picture_incomplete_warnings(&mut s), want, "a Repeater at {x} with the opacity {opacity}, moved by {move_h}");
    }
}

/// How often a PNG picture of the artboard tells of incomplete effects.
fn picture_incomplete_warnings(s: &mut Session) -> usize {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    let out = s.execute("document.exportForWeb", &json!({"format": "png24"})).unwrap();
    let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
    warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count()
}

/// A small square with the look `fill`, for the art of a brush or a pattern.
fn square_art(fill: Paint) -> Node {
    Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(fill, Paint::None, 0.0))
}

/// [`square_art`] in black with an effect that is not installed.
fn incomplete_art() -> Node {
    let mut art = square_art(Paint::solid(Color::BLACK));
    let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
    art.appearance.effects.push(absent);
    art
}

fn scatter_brush(name: &str, art: Node) -> vectorcraft_brush::Brush {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Scatter::default() }) }
}

/// An incomplete effect in the pattern or brush of a group's member counts in a picture where the group draws the member.
#[test]
fn a_picture_tells_of_an_incomplete_pattern_or_brush_in_a_group_where_its_effect_draws_it() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_render::effects::new_effect;

    for resource in ["fill", "stroke", "brush"] {
        for (move_h, want) in [(5, 0), (-650, 1)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            // The long object shows on the artboard wherever the effect moves it. The other one starts 500 pt beside the
            // artboard, past the 275 pt that a check leaves for brush art at corners an effect can sharpen.
            let long = super::rect(&mut s, 10.0, 60.0, 860.0, 20.0);
            let object = super::rect(&mut s, 700.0, 20.0, 20.0, 20.0);
            let group = s.execute("object.group", &json!({"ids": [long.0, object.0]})).unwrap()["id"].as_u64().unwrap();
            s.edit("Set Up", |d, _| {
                let black = Paint::solid(Color::BLACK);
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(incomplete_art())]));
                let mut look = match resource {
                    "fill" => Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0),
                    "stroke" => Appearance::basic(black, pattern_paint("Tile"), 1.0),
                    _ => Appearance::basic(black.clone(), black, 1.0),
                };
                if resource == "brush" {
                    vectorcraft_brush::store(d, &[scatter_brush("Mark", incomplete_art())]);
                    look.stroke_mut().unwrap().brush = Some("Mark".into());
                }
                d.node_mut(object).unwrap().appearance = look.into();
                d.node_mut(NodeId(group)).unwrap().appearance.effects = vec![new_effect("distort.transform", &json!({"moveH": move_h})).unwrap()];
                Ok(())
            })
            .unwrap();
            assert_eq!(picture_incomplete_warnings(&mut s), want, "{resource}, moved by {move_h}");
        }
    }
}

/// An incomplete effect in the symbol of a group's member counts in a picture where the group draws the member, also when
/// the symbol shows it through another one. It does not count for a member at 0% opacity.
#[test]
fn a_picture_tells_of_an_incomplete_symbol_in_a_group_where_its_effect_draws_it() {
    use vectorcraft_doc::Symbol;
    use vectorcraft_render::effects::new_effect;

    for symbol in ["Mark", "Outer"] {
        for (move_h, opacity, want) in [(5, 1.0, 0), (-350, 1.0, 1), (-350, 0.0, 0)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            // The long object shows on the artboard wherever the effect moves it.
            let long = super::rect(&mut s, 10.0, 60.0, 560.0, 20.0);
            let object = super::rect(&mut s, 400.0, 20.0, 20.0, 20.0);
            let group = s.execute("object.group", &json!({"ids": [long.0, object.0]})).unwrap()["id"].as_u64().unwrap();
            s.edit("Set Up", |d, _| {
                let place = |symbol: &str, xf| NodeKind::SymbolInstance { symbol: symbol.into(), xf };
                let inner = Node::new(NodeId(0), place("Mark", Affine::IDENTITY));
                let outer = Node::group(NodeId(0), vec![Arc::new(inner)]);
                for (name, art) in [("Mark", incomplete_art()), ("Outer", outer)] {
                    d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
                }
                let member = d.node_mut(object).unwrap();
                *member = Node::new(object, place(symbol, Affine::translate((400.0, 20.0))));
                member.opacity = opacity;
                d.node_mut(NodeId(group)).unwrap().appearance.effects = vec![new_effect("distort.transform", &json!({"moveH": move_h})).unwrap()];
                Ok(())
            })
            .unwrap();
            assert_eq!(picture_incomplete_warnings(&mut s), want, "{symbol}, moved by {move_h}, at opacity {opacity}");
        }
    }
}

/// A pattern with an incomplete effect that a brush of the document uses counts when a stroke draws with that brush.
#[test]
fn a_picture_tells_of_an_incomplete_pattern_only_when_the_brush_that_uses_it_draws() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    for (brush, painted, want) in [(None, true, 0), (Some("Plain"), true, 0), (Some("Patterned"), false, 0), (Some("Patterned"), true, 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let object = super::rect(&mut s, 40.0, 20.0, 60.0, 20.0);
        s.edit("Set Up", |d, _| {
            let black = Paint::solid(Color::BLACK);
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(incomplete_art())]));
            let brushes = [scatter_brush("Plain", square_art(black.clone())), scatter_brush("Patterned", square_art(pattern_paint("Tile")))];
            vectorcraft_brush::store(d, &brushes);
            let mut look = Appearance::basic(black.clone(), if painted { black } else { Paint::None }, 1.0);
            look.stroke_mut().unwrap().brush = brush.map(str::to_owned);
            d.node_mut(object).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
        assert_eq!(picture_incomplete_warnings(&mut s), want, "brush: {brush:?}, a stroke with paint: {painted}");
    }
}

/// The art of a brush with an incomplete effect counts when the stroke that uses the brush has paint.
#[test]
fn a_picture_tells_of_an_incomplete_brush_only_when_its_stroke_has_paint() {
    for (painted, want) in [(false, 0), (true, 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let object = super::rect(&mut s, 40.0, 20.0, 60.0, 20.0);
        s.edit("Set Up", |d, _| {
            let black = Paint::solid(Color::BLACK);
            vectorcraft_brush::store(d, &[scatter_brush("Mark", incomplete_art())]);
            let mut look = Appearance::basic(black.clone(), if painted { black } else { Paint::None }, 1.0);
            look.stroke_mut().unwrap().brush = Some("Mark".into());
            d.node_mut(object).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
        assert_eq!(picture_incomplete_warnings(&mut s), want, "a stroke with paint: {painted}");
    }
}

/// The art of a placed file is distorted before the layers also when a symbol shows it beside the artboard. The
/// Repeater that the symbol has besides is distorted after the one on the artboard, so it takes nothing from it.
#[test]
fn an_export_warns_of_the_limit_that_a_file_in_a_later_symbol_takes() {
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_of_the_limit_that_a_file_in_a_later_symbol_takes") {
        return;
    }
    let cmx = json!({"format": "cmx", "useArtboards": true});
    let export = ("document.export", &cmx);
    let mut alone = distorted_repeaters(&[10]);
    let limit = limit_of_one_repeater(&mut alone, export);
    let dir = crate::tests_links::Folder::new("symbol-effect-limit");
    let src = dir.file("repeater.vectorcraft");
    alone.execute("file.saveCopy", &json!({"path": src})).unwrap();

    let mut s = distorted_repeaters(&[10, 700]);
    let beside = s.doc().unwrap().doc.layers[0].children().unwrap()[1].id.0;
    let file = s.execute("file.place", &json!({"path": src, "at": [400, 10]})).unwrap()["ids"][0].clone();
    s.execute("symbol.new", &json!({"ids": [beside, file], "name": "Both"})).unwrap();
    // One Repeater has room beside the file's, and with one object less it does not.
    assert_eq!(incomplete_warnings(&mut s, export, 2 * limit - 1), 1, "the file takes the limit");
    assert_eq!(incomplete_warnings(&mut s, export, 2 * limit), 0, "only the Repeater of the symbol is incomplete");
}

/// Two placed files share the limit in the order of the layers. The one on the artboard is incomplete only when
/// the other comes first, also where the one on the artboard is placed again beside it.
#[test]
fn an_export_warns_of_the_limit_that_one_placed_file_takes_from_another() {
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_of_the_limit_that_one_placed_file_takes_from_another") {
        return;
    }
    let cmx = json!({"format": "cmx", "useArtboards": true});
    let export = ("document.export", &cmx);
    let dir = crate::tests_links::Folder::new("two-files-effect-limit");
    let [shown, other] = [("shown.vectorcraft", 10), ("other.vectorcraft", 30)].map(|(name, x)| {
        let src = dir.file(name);
        distorted_repeaters(&[x]).execute("file.saveCopy", &json!({"path": src})).unwrap();
        src
    });
    let limit = limit_of_one_repeater(&mut distorted_repeaters(&[10]), export);
    // Each with where its center lies across.
    let (on_page, beside, again) = ((&shown, 100), (&other, 400), (&shown, 700));
    for (files, want) in
        [(vec![on_page, beside], 0), (vec![on_page, beside, again], 0), (vec![beside, on_page], 1), (vec![beside, on_page, again], 1)]
    {
        let mut s = distorted_repeaters(&[]);
        for (src, x) in &files {
            s.execute("file.place", &json!({"path": src, "at": [x, 50]})).unwrap();
        }
        assert_eq!(incomplete_warnings(&mut s, export, 2 * limit - 1), want, "{files:?}");
        assert_eq!(incomplete_warnings(&mut s, export, 2 * limit), 0, "room for both, {files:?}");
    }

    let mut s = distorted_repeaters(&[10]);
    for (src, x) in [(&shown, 400), (&other, 700)] {
        s.execute("file.place", &json!({"path": src, "at": [x, 50]})).unwrap();
    }
    assert_eq!(incomplete_warnings(&mut s, export, 2 * limit - 1), 1, "the Repeater on the artboard is incomplete");
    assert_eq!(incomplete_warnings(&mut s, export, 3 * limit), 0, "room for all three");
}

#[test]
fn an_export_warns_when_an_earlier_file_leaves_a_nested_repeater_incomplete() {
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_when_an_earlier_file_leaves_a_nested_repeater_incomplete") {
        return;
    }
    let cmx = json!({"format": "cmx", "useArtboards": true});
    let export = ("document.export", &cmx);
    let dir = crate::tests_links::Folder::new("nested-file-effect-limit");
    let [inner, beside, outer] = ["inner.vectorcraft", "beside.vectorcraft", "outer.vectorcraft"].map(|name| dir.file(name));
    let mut alone = distorted_repeaters(&[10]);
    let limit = limit_of_one_repeater(&mut alone, export);
    alone.execute("file.saveCopy", &json!({"path": inner})).unwrap();
    distorted_repeaters(&[30]).execute("file.saveCopy", &json!({"path": beside})).unwrap();

    let mut wrapper = distorted_repeaters(&[]);
    wrapper.execute("file.place", &json!({"path": inner, "at": [100, 50]})).unwrap();
    wrapper.execute("file.saveCopy", &json!({"path": outer})).unwrap();

    let mut shown = distorted_repeaters(&[]);
    shown.execute("file.place", &json!({"path": outer, "at": [100, 50]})).unwrap();
    assert_eq!(incomplete_warnings(&mut shown, export, 0), 1, "the nested Repeater draws on the artboard");
    assert_eq!(incomplete_warnings(&mut shown, export, 2 * limit - 1), 0, "room for the nested Repeater alone");

    let mut both = distorted_repeaters(&[]);
    both.execute("file.place", &json!({"path": beside, "at": [400, 50]})).unwrap();
    both.execute("file.place", &json!({"path": outer, "at": [100, 50]})).unwrap();
    assert_eq!(incomplete_warnings(&mut both, export, 2 * limit - 1), 1, "the earlier file takes the limit");
    assert_eq!(incomplete_warnings(&mut both, export, 2 * limit), 0, "room for both Repeaters");
}

#[test]
fn a_blank_artboard_omits_the_warning_for_a_repeater_beside_it() {
    if !crate::tests::in_own_process("tests::printadvanced::a_blank_artboard_omits_the_warning_for_a_repeater_beside_it") {
        return;
    }
    let cmx = json!({"format": "cmx", "useArtboards": true});
    let export = ("document.export", &cmx);
    assert_eq!(incomplete_warnings(&mut distorted_repeaters(&[10]), export, 0), 1);
    assert_eq!(incomplete_warnings(&mut distorted_repeaters(&[400]), export, 0), 0);
}

#[test]
fn an_export_warns_when_clipping_repeats_exceed_the_limit_and_reach_the_artboard() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_when_clipping_repeats_exceed_the_limit_and_reach_the_artboard") {
        return;
    }

    let cmx = json!({"format": "cmx", "useArtboards": true});
    let export = ("document.export", &cmx);
    for (places, warnings) in [([10.0, 400.0], 1), ([300.0, 400.0], 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.edit("Add Clip Groups", |d, _| {
            let layer = d.layers[0].id;
            for x in places {
                let path = |id, width| Node::path(id, shapes::rectangle(Rect::new(x, 20.0, x + width, 30.0)), Appearance::default_art());
                let mut repeat = RepeatSpec::grid(vec![Arc::new(path(d.alloc_id(), 10.0))], 0.0, 0.0);
                let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a grid") };
                (*rows, *cols) = (1, 4);
                let clip = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(repeat)));
                let art = Arc::new(path(d.alloc_id(), 40.0));
                let mut group = Node::group(d.alloc_id(), vec![clip, art]);
                group.set_clips(true);
                d.insert(Some(layer), usize::MAX, group).unwrap();
            }
            Ok(())
        })
        .unwrap();
        // Each instance counts the Repeat and its source shape.
        assert_eq!(incomplete_warnings(&mut s, export, 15), warnings, "{places:?}");
        assert_eq!(incomplete_warnings(&mut s, export, 16), 0, "room for both, {places:?}");
    }
}

#[test]
fn an_export_warns_when_placements_together_exceed_the_clip_copy_limit() {
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_when_placements_together_exceed_the_clip_copy_limit") {
        return;
    }
    let cmx = json!({"format": "cmx", "useArtboards": true});
    let export = ("document.export", &cmx);
    let dir = crate::tests_links::Folder::new("placed-clip-copy-limit");
    let path = dir.file("clipped.vectorcraft");
    let mut source = distorted_repeaters(&[]);
    let [art, clip] =
        [40, 10].map(|side| source.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": side, "height": side})).unwrap()["id"].clone());
    source.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap();
    source
        .execute("effect.apply", &json!({"ids": [clip], "item": null, "effect": "distort.transform", "params": {"moveH": 1, "copies": 15}}))
        .unwrap();
    source.execute("file.saveCopy", &json!({"path": path})).unwrap();

    let mut s = distorted_repeaters(&[]);
    s.execute("file.place", &json!({"path": path, "at": [100, 50]})).unwrap();
    assert_eq!(incomplete_warnings(&mut s, export, 31), 0, "one placement fits");
    s.execute("file.place", &json!({"path": path, "at": [400, 50]})).unwrap();
    assert_eq!(incomplete_warnings(&mut s, export, 31), 1, "the later placement takes the total past the limit");
    assert_eq!(incomplete_warnings(&mut s, export, 32), 0, "both placements fit");
}

/// The art of a placed file is distorted before the layers also in the opacity mask of a painted clipping path
/// beside the artboard, where the file has opacity masks. A clipping path without paint shows no mask.
#[test]
fn an_export_warns_of_the_limit_that_a_file_in_the_mask_of_a_later_clipping_path_takes() {
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_of_the_limit_that_a_file_in_the_mask_of_a_later_clipping_path_takes") {
        return;
    }
    let pdf = json!({"compatibility": "1.7", "preserveEditing": false, "thumbnails": false});
    let export = ("document.exportPdf", &pdf);
    let mut alone = distorted_repeaters(&[10]);
    let limit = limit_of_one_repeater(&mut alone, export);
    let dir = crate::tests_links::Folder::new("clip-mask-effect-limit");
    let src = dir.file("repeater.vectorcraft");
    alone.execute("file.saveCopy", &json!({"path": src})).unwrap();

    for (painted, want) in [(true, 1), (false, 0)] {
        let mut s = distorted_repeaters(&[10]);
        let file = s.execute("file.place", &json!({"path": src, "at": [400, 10]})).unwrap()["ids"][0].as_u64().unwrap();
        let [art, clip] = [20, 100].map(|side| {
            let made = s.execute("shape.rectangle", &json!({"x": 400, "y": 0, "width": side, "height": side})).unwrap();
            made["id"].as_u64().unwrap()
        });
        s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap();
        s.edit("Set Up", |d, _| {
            let file = d.remove(NodeId(file))?;
            let clip = d.node_mut(NodeId(clip)).unwrap();
            assert!(clip.is_clipping_path());
            clip.appearance = if painted { Appearance::default_art() } else { Appearance::default() }.into();
            clip.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(&file), true)));
            Ok(())
        })
        .unwrap();
        assert_eq!(incomplete_warnings(&mut s, export, 2 * limit - 1), want, "painted: {painted}");
        assert_eq!(incomplete_warnings(&mut s, export, 2 * limit), 0, "room for both, painted: {painted}");
    }
}

/// Pattern tiles are distorted after all the layers. A Repeater beside the artboard, above the art that paints with
/// the pattern, takes the limit from the one in the tile, so the file holds an incomplete tile and says so.
#[test]
fn an_export_warns_of_a_pattern_tile_that_art_beside_the_artboard_leaves_incomplete() {
    use vectorcraft_doc::live::with_max_generated;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    // The limit is the whole process's.
    if !crate::tests::in_own_process("tests::printadvanced::an_export_warns_of_a_pattern_tile_that_art_beside_the_artboard_leaves_incomplete") {
        return;
    }
    // A square on the artboard, painted with the pattern or not, under a Repeater beside the artboard or none.
    let document = |tiled: bool, beside: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let made = s.execute("shape.rectangle", &json!({"x": 60, "y": 10, "width": 80, "height": 80})).unwrap();
        let square = NodeId(made["id"].as_u64().unwrap());
        let [in_tile, off_page] = [10, 400].map(|x| {
            let [boundary, art] = [50, 10].map(|side| {
                let made = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": side, "height": side})).unwrap();
                made["id"].as_u64().unwrap()
            });
            s.execute("effect.apply", &json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
            let made = s.execute("object.repeater.make", &json!({"ids": [boundary, art], "boundary": boundary, "distorted": true})).unwrap();
            NodeId(made["id"].as_u64().unwrap())
        });
        s.edit("Set Up", |d, _| {
            let tile = d.remove(in_tile)?;
            d.patterns.push(PatternDef::new("Tile", vec![tile]));
            if !beside {
                d.remove(off_page)?;
            }
            let paint = if tiled { pattern_paint("Tile") } else { Paint::solid(Color::BLACK) };
            d.node_mut(square).unwrap().appearance = Appearance::basic(paint, Paint::None, 0.0).into();
            Ok(())
        })
        .unwrap();
        s
    };
    let warned = |s: &mut Session, (command, params): (&str, &Value), limit: usize| {
        let out = with_max_generated(limit, || s.execute(command, params).unwrap());
        let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
        warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count()
    };
    let (mut alone, mut both, mut plain) = (document(true, false), document(true, true), document(false, true));
    let emf = json!({"format": "emf"});
    let limit = (1..1000).find(|limit| warned(&mut alone, ("document.export", &emf), *limit) == 0).expect("a limit that one Repeater fits in");
    let mut got = vec![];
    // An SVG of a chosen artboard is made from the art over it alone, so nothing takes the limit from its tile.
    for (command, params, taken) in [
        ("document.export", emf, 1),
        ("document.export", json!({"format": "eps", "useArtboards": true}), 1),
        ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false, "thumbnails": false}), 1),
        ("file.print", json!({"format": "pdf"}), 1),
        ("document.export", json!({"format": "svg", "artboard": 0}), 0),
    ] {
        let export = (command, &params);
        let counts = [
            warned(&mut alone, export, 0),
            warned(&mut alone, export, limit),
            warned(&mut both, export, limit),
            warned(&mut both, export, 2 * limit),
            warned(&mut plain, export, 0),
        ];
        // The tile past the limit, the tile alone, after the Repeater, with room for both, and no tile in the file.
        if counts != [1, 0, taken, 0, 0] {
            got.push(format!("{command} {params}: {counts:?}"));
        }
    }
    assert!(got.is_empty(), "{got:#?}");
}

#[test]
fn pdf_warns_of_an_incomplete_effect_when_only_raster_padding_reaches_the_artboard() {
    use vectorcraft_doc::{Effect, setup::Background};
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.edit("Set Up", |d, _| {
        d.raster_effects_ppi = 72.0;
        d.raster_effects.background = Background::White;
        d.raster_effects.clipping_mask = false;
        d.raster_effects.add_around = 20.0;
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(110.0, 30.0, 122.0, 42.0)), Appearance::default_art());
        path.appearance.effects = vec![
            Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true },
            Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
        ];
        d.insert(Some(d.layers[0].id), 0, path).unwrap();
        Ok(())
    })
    .unwrap();

    let out = s.execute("document.exportPdf", &json!({"compatibility": "1.7", "preserveEditing": false, "thumbnails": false})).unwrap();
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let image = b"/Subtype/Image";
    assert!(bytes.windows(image.len()).any(|w| w == image));
    let warnings = out["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| **w == INCOMPLETE_EFFECTS).count(), 1);
}

/// The editing copy and the pages of one file give the warning of an incomplete effect once.
#[test]
fn a_file_with_an_editing_copy_warns_once_of_an_incomplete_effect() {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 20, "height": 20})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
    s.edit("Set Up", |d, _| {
        d.node_mut(id).unwrap().appearance.effects.push(absent);
        Ok(())
    })
    .unwrap();
    for params in [json!({"format": "ai"}), json!({"format": "eps", "editableEps": true})] {
        let out = s.execute("document.export", &params).unwrap();
        let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
        assert_eq!(warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count(), 1, "{params}");
    }
}

/// An export warns of an incomplete effect in the brush art it draws.
#[test]
fn an_incomplete_effect_in_brush_art_gives_a_warning() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::TextKind;
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let made = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 60, "height": 20})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let black = |fill, stroke| Appearance::basic(fill, stroke, 1.0);
    let brushed = |brush: &str| {
        let mut look = black(Paint::None, Paint::solid(Color::BLACK));
        look.stroke_mut().unwrap().brush = Some(brush.into());
        look
    };
    let pdf_warnings = |s: &mut Session| {
        let out = s.execute("document.exportPdf", &json!({"preserveEditing": false, "thumbnails": false})).unwrap();
        out["warnings"].as_array().into_iter().flatten().filter(|w| **w == INCOMPLETE_EFFECTS).count()
    };
    let export_warnings = |s: &mut Session, params: &Value| {
        let out = s.execute("document.export", params).unwrap();
        let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
        warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count()
    };
    for (brush, want) in [("Stamps", 1), ("Other", 0)] {
        s.edit("Set Up", |d, _| {
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
            let plain = Node::path(NodeId(0), square, black(Paint::solid(Color::BLACK), Paint::None));
            let mut art = plain.clone();
            let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
            art.appearance.effects.push(absent);
            let brushes = [("Stamps", art), ("Other", plain)]
                .map(|(name, art)| Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) });
            vectorcraft_brush::store(d, &brushes);
            d.node_mut(id).unwrap().appearance = brushed(brush).into();
            Ok(())
        })
        .unwrap();
        let exports = [
            json!({"format": "svg"}),
            json!({"format": "eps"}),
            json!({"format": "emf"}),
            json!({"format": "dxf"}),
            json!({"format": "ai", "aiVersion": "7"}),
        ];
        for params in exports {
            assert_eq!(export_warnings(&mut s, &params), want, "{params}, {brush}");
        }
        assert_eq!(pdf_warnings(&mut s), want, "pdf, {brush}");
    }
    // An EPS and a legacy .ai hold the brush art as art made before they are written. They tell only of the
    // strokes that they show: not of one off the artboard, and not of a hidden one that the file leaves out.
    let eps = json!({"format": "eps", "useArtboards": true});
    let ai = |hidden: &str| json!({"format": "ai", "aiVersion": "7", "hiddenObjects": hidden});
    let cases =
        [("Stamps", true, 0.0, [1, 1, 1]), ("Stamps", false, 0.0, [0, 1, 0]), ("Stamps", true, 300.0, [0, 0, 0]), ("Other", true, 0.0, [0, 0, 0])];
    for (brush, visible, moved, want) in cases {
        s.edit("Set Up", |d, _| {
            let n = d.node_mut(id).unwrap();
            n.transform(Affine::translate((moved, 0.0)), false);
            n.visible = visible;
            n.appearance = brushed(brush).into();
            Ok(())
        })
        .unwrap();
        let got = [&eps, &ai("layer"), &ai("omit")].map(|params| export_warnings(&mut s, params));
        assert_eq!(got, want, "{brush}, visible: {visible}, moved by {moved}: EPS, then .ai with hidden objects kept and left out");
    }

    let line = s.execute("shape.line", &json!({"x1": 120, "y1": 50, "x2": 121, "y2": 50})).unwrap();
    let line = NodeId(line["id"].as_u64().unwrap());
    // The first stamp is 2.5 pt from the start.
    for (scale, want) in [(100, 0), (400, 1)] {
        s.edit("Set Up", |d, _| {
            let mut look = brushed("Stamps");
            look.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"scaleH": scale}), visible: true });
            d.node_mut(line).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
        assert_eq!(export_warnings(&mut s, &json!({"format": "svg"})), want, "svg, line scaled to {scale}%");
    }

    s.edit("Set Up", |d, _| {
        d.remove(line).unwrap();
        let mut frame = text(d, false, &[]);
        let NodeKind::Text(t) = &mut frame.kind else { panic!("expected text") };
        t.xf = Affine::IDENTITY;
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(110.0, 20.0, 180.0, 80.0)) };
        t.runs[0].text.clear();
        t.type_path_paint = Some(Box::new(brushed("Stamps")));
        d.insert(d.default_layer(), usize::MAX, frame).unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(pdf_warnings(&mut s), 1, "pdf, Stamps on the area type frame");
}

/// A legacy .ai warns of an incomplete effect only when it holds the object with it: a hidden object that
/// `hiddenObjects` leaves out gives no warning, but one on a hidden layer, which is written, does.
#[test]
fn a_legacy_ai_warns_of_an_incomplete_effect_only_for_the_objects_it_holds() {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 40, "width": 20, "height": 20})).unwrap();
    s.execute("layer.new", &json!({"name": "Other"})).unwrap();
    let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 20, "height": 20})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let layer = s.doc().unwrap().doc.layer_of(id).unwrap();
    let absent = vectorcraft_doc::Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true };
    // The object and its layer visible or not, and the warnings with hidden objects kept and left out.
    for (object, on, kept, omitted) in [(true, true, 1, 1), (false, true, 1, 0), (false, false, 1, 1), (true, false, 1, 1)] {
        s.edit("Set Up", |d, _| {
            let n = d.node_mut(id).unwrap();
            n.visible = object;
            n.appearance.effects = vec![absent.clone()];
            d.node_mut(layer).unwrap().visible = on;
            Ok(())
        })
        .unwrap();
        for (hidden, want) in [("layer", kept), ("omit", omitted)] {
            let out = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "hiddenObjects": hidden})).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            let got = warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count();
            assert_eq!(got, want, "the object visible: {object}, its layer visible: {on}, hidden objects: {hidden}");
        }
    }
}

/// A group whose effects are applied before an image in it is moved by a Transform effect has no live
/// effects left when the document is baked. The warning of one left incomplete stays.
#[test]
fn an_incomplete_effect_applied_before_an_image_is_placed_gives_a_warning() {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let made = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap();
    let member = NodeId(made["id"].as_u64().unwrap());
    let group = NodeId(s.execute("object.group", &json!({"ids": [member.0]})).unwrap()["id"].as_u64().unwrap());
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    for (id, want) in [("path.offsetPath", 0), ("plugin.test.engine.exportabsent", 1)] {
        s.edit("Set Up", |d, _| {
            let rasterize = effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72}));
            d.node_mut(member).unwrap().appearance.effects = vec![rasterize, effect("distort.transform", json!({"moveH": 10, "rotate": 30}))];
            d.node_mut(group).unwrap().appearance.effects = vec![effect(id, json!({})), effect("path.offsetPath", json!({"offset": 4}))];
            Ok(())
        })
        .unwrap();
        for format in ["svg", "eps", "emf"] {
            let out = s.execute("document.export", &json!({"format": format})).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            assert_eq!(warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count(), want, "{format}, {id}");
        }
        let out = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false, "thumbnails": false})).unwrap();
        let warnings = out["warnings"].as_array().into_iter().flatten();
        assert_eq!(warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count(), want, "pdf 1.3, {id}");
    }
}

/// A raster effect on a symbol's art or instance turns the art into an image. An incomplete
/// effect in that art gives the warning when the instance is shown.
#[test]
fn an_incomplete_effect_in_a_symbols_image_gives_a_warning() {
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let blur = || effect("blur.gaussian", json!({"radius": 3}));
    for raster_on_instance in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        // An export needs visible art while the instance is hidden.
        s.execute("shape.rectangle", &json!({"x": 100, "y": 40, "width": 20, "height": 20})).unwrap();
        let made = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        s.edit("Set Up", |d, _| {
            let effects = &mut d.node_mut(id).unwrap().appearance.effects;
            effects.push(effect("plugin.test.engine.exportabsent", json!({})));
            if !raster_on_instance {
                effects.push(blur());
            }
            Ok(())
        })
        .unwrap();
        let made = s.execute("symbol.new", &json!({"ids": [id.0], "name": "Mark"})).unwrap();
        let instance = NodeId(made["id"].as_u64().unwrap());
        if raster_on_instance {
            s.edit("Blur Instance", |d, _| {
                d.node_mut(instance).unwrap().appearance.effects.push(blur());
                Ok(())
            })
            .unwrap();
        }
        for shown in [true, false] {
            s.edit("Show", |d, _| {
                d.node_mut(instance).unwrap().visible = shown;
                Ok(())
            })
            .unwrap();
            for format in ["eps", "emf"] {
                let out = s.execute("document.export", &json!({"format": format})).unwrap();
                let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
                assert_eq!(
                    warnings.filter(|w| **w == INCOMPLETE_EFFECTS).count(),
                    usize::from(shown),
                    "{format}, shown {shown}, raster effect on instance {raster_on_instance}"
                );
            }
        }
    }
}

/// A group with a fill and a Transform effect loses the effect when the distorted Repeater in it does
/// not fit in the allowance. Flattening and Print as Bitmap then draw the Repeater, so no writer
/// finds it, and the reply still says once that the effect can be missing. A group without a fill
/// keeps its effect. Flatten Transparency would lose the distortion from the document, so it fails.
#[test]
fn flattened_art_warns_of_a_group_effect_lost_around_a_distorted_repeater() {
    use vectorcraft_render::effects::{GROUP_EFFECTS_LEFT_OUT, REPEATER_UNDISTORTED, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let [boundary, art] =
        [50, 10].map(|side| s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
    let made = s.execute("object.repeater.make", &json!({"ids": [boundary, art], "boundary": boundary, "distorted": true})).unwrap();
    s.execute("select.set", &json!({"ids": [made["id"]]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveV": 5}), visible: true };
    s.edit("Style Group", |d, _| {
        let n = d.node_mut(group).unwrap();
        n.opacity = 0.5;
        n.appearance.effects.push(moved);
        Ok(())
    })
    .unwrap();
    let flattener = json!({"advanced": {"flattenerPreset": "low"}});
    let mut wrong = vec![];
    for filled in [false, true] {
        if filled {
            s.edit("Fill Group", |d, _| {
                d.node_mut(group).unwrap().appearance.set_fill(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
                Ok(())
            })
            .unwrap();
        }
        for (what, command, params) in [
            ("EPS", "document.export", json!({"format": "eps"})),
            ("PDF 1.3", "document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})),
            ("Print as Bitmap", "file.print", json!({"settings": {"advanced": {"printAsBitmap": true}}})),
            ("a flattener preset in PDF", "file.print", json!({"format": "pdf", "settings": flattener})),
            ("a flattener preset in PostScript", "file.print", json!({"format": "postscript", "settings": flattener})),
        ] {
            let mut warned = || {
                let out = s.execute(command, &params).unwrap();
                let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
                warnings.filter(|w| *w == GROUP_EFFECTS_LEFT_OUT || (filled && *w == REPEATER_UNDISTORTED)).count()
            };
            let got = (warned(), with_repeater_allowance(0, warned));
            if got != (0, usize::from(filled)) {
                wrong.push(format!("{what}, filled {filled}: {got:?}"));
            }
        }
        // Flatten Transparency replaces the group, so it changes nothing when the Repeater does not fit.
        let (flatten, target) = ("object.flattenTransparency", json!({"ids": [group.0]}));
        let before = s.doc().unwrap().doc.clone();
        let refused = with_repeater_allowance(0, || s.execute(flatten, &target)).map_err(|e| e.to_string());
        if refused != Err("Flatten Transparency: a geometry effect could not be applied in full".to_owned()) {
            wrong.push(format!("Flatten Transparency past the allowance, filled {filled}: {refused:?}"));
        }
        assert_eq!(s.doc().unwrap().doc, before, "filled {filled}: a refused flattening changes nothing");
        let out = s.execute(flatten, &target).unwrap();
        if !out["warningDetails"].is_null() {
            wrong.push(format!("Flatten Transparency, filled {filled}: {}", out["warningDetails"]));
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // A native file keeps the group with its effect, although its PDF copy lacks it.
    let native = with_repeater_allowance(0, || s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap());
    if native["warnings"].as_array().into_iter().flatten().any(|w| *w == GROUP_EFFECTS_LEFT_OUT) {
        wrong.push(format!("a native file: {}", native["warnings"]));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The reply of an export says once that the steps of a blend between compound shapes can differ from
/// the canvas when the blend does not fit in the allowance.
#[test]
fn exports_warn_of_a_blend_of_compound_shapes_that_does_not_fit() {
    use vectorcraft_render::effects::{BLEND_STEPS_LEFT_OUT, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let shapes = [0, 100].map(|x| {
        let squares = [(x, 40), (x + 10, 20)].map(|(x, side)| {
            s.execute("shape.rectangle", &json!({"x": x, "y": x % 100, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap()
        });
        s.execute("object.compoundShape.make", &json!({"ids": squares, "mode": "subtract"})).unwrap()["id"].as_u64().unwrap()
    });
    s.execute("object.blend.make", &json!({"ids": shapes, "steps": 1})).unwrap();
    for (what, command, params) in [
        ("SVG", "document.export", json!({"format": "svg"})),
        ("EPS", "document.export", json!({"format": "eps"})),
        ("PDF", "document.export", json!({"format": "pdf"})),
        ("PDF with settings", "document.exportPdf", json!({"preserveEditing": false})),
        ("a print-ready PDF", "file.print", json!({"format": "pdf"})),
    ] {
        let mut warned = || {
            let out = s.execute(command, &params).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            warnings.filter(|w| *w == BLEND_STEPS_LEFT_OUT).count()
        };
        assert_eq!((warned(), with_repeater_allowance(0, warned)), (0, 1), "{what}");
    }
}

/// A print job or a PDF of some pages warns of a blend between compound shapes that does not fit only
/// when one of its pages shows the blend, or a symbol that holds it.
#[test]
fn pages_without_the_blend_of_compound_shapes_do_not_warn_of_it() {
    use vectorcraft_render::effects::{BLEND_STEPS_LEFT_OUT, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let shapes = [0, 100].map(|x| {
        let squares = [(x, 0, 40), (x + 10, 10, 20)].map(|(x, y, side)| {
            s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap()
        });
        s.execute("object.compoundShape.make", &json!({"ids": squares, "mode": "subtract"})).unwrap()["id"].as_u64().unwrap()
    });
    s.execute("object.blend.make", &json!({"ids": shapes, "steps": 1})).unwrap();
    let second = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("shape.rectangle", &json!({"x": second.x0 + 20.0, "y": second.y0 + 20.0, "width": 30, "height": 30})).unwrap();
    let warned = |s: &mut Session, page: usize| {
        let settings = json!({"artboards": "range", "range": page.to_string()});
        [
            ("file.print", json!({"format": "pdf", "settings": settings})),
            ("file.print", json!({"format": "postscript", "settings": settings})),
            ("document.exportPdf", json!({"artboards": [page - 1], "preserveEditing": false})),
            ("document.serialize", json!({"format": "pdf", "artboards": [page - 1], "preserveEditing": false})),
        ]
        .map(|(command, params)| {
            let out = with_repeater_allowance(0, || s.execute(command, &params)).unwrap();
            let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
            warnings.filter(|w| *w == BLEND_STEPS_LEFT_OUT).count()
        })
    };
    assert_eq!(warned(&mut s, 1), [1; 4], "the page with the blend");
    assert_eq!(warned(&mut s, 2), [0; 4], "the page without it");
    s.edit("Place Blend", |d, _| {
        let blend = d.layers[0].children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Blend { .. })).unwrap().clone();
        d.symbols.push(vectorcraft_doc::Symbol { name: "Steps".into(), art: blend, dynamic: false });
        let instance = NodeKind::SymbolInstance { symbol: "Steps".into(), xf: Affine::translate((second.x0, second.y0)) };
        let instance = Node::new(d.alloc_id(), instance);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(warned(&mut s, 2), [1; 4], "the page with a symbol of the blend");
}

/// The images `file.print` prints with `settings`: their pixel sizes and their places on the page
/// in the print-ready PDF (read back), their pixel sizes in the PostScript file (its image
/// dictionaries, each size once), and the warnings of both.
struct Printed {
    pdf: Vec<(u32, u32)>,
    placed: Vec<Rect>,
    ps: Vec<(u32, u32)>,
    warnings: Vec<String>,
}

fn printed_images(s: &mut Session, settings: &Value) -> Printed {
    let warnings = |v: &Value| -> Vec<String> { v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect() };
    let v = s.execute("file.print", &json!({ "settings": settings })).unwrap();
    let back = vectorcraft_pdf::import(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    let (mut pdf, mut placed) = (vec![], vec![]);
    back.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            pdf.push((im.width, im.height));
            placed.push(im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height))));
        }
    });
    let mut all = warnings(&v);
    let v = s.execute("file.print", &json!({ "settings": settings, "format": "postscript" })).unwrap();
    let ps = String::from_utf8_lossy(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).into_owned();
    let mut sizes = vec![];
    for part in ps.split("<< /ImageType ").skip(1) {
        let after = |key: &str| part.split_once(key).and_then(|(_, r)| r.split_whitespace().next()).and_then(|n| n.parse::<u32>().ok());
        if let (Some(w), Some(h)) = (after("/Width "), after("/Height ")) {
            sizes.push((w, h));
        }
    }
    sizes.sort_unstable();
    sizes.dedup();
    all.extend(warnings(&v));
    Printed { pdf, placed, ps: sizes, warnings: all }
}

const CAPPED: &str = "Print as Bitmap prints at";

/// `advanced.bitmapResolution` sets how many pixels Print as Bitmap prints the art with, in a
/// print-ready PDF and in PostScript, on the same place of the page; 0 or none keeps the
/// document's raster effects resolution.
#[test]
fn bitmap_resolution_sets_the_printed_image_size() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let mut places = vec![];
    for (ppi, size) in [(Value::Null, (200, 100)), (json!(0), (200, 100)), (json!(144), (400, 200)), (json!(36), (100, 50)), (json!(1), (3, 2))] {
        let mut advanced = json!({"printAsBitmap": true});
        if !ppi.is_null() {
            advanced["bitmapResolution"] = ppi.clone();
        }
        let p = printed_images(&mut s, &json!({ "advanced": advanced }));
        assert_eq!((p.pdf.as_slice(), p.ps.as_slice()), ([size].as_slice(), [size].as_slice()), "{ppi}");
        assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{ppi}: {:?}", p.warnings);
        // At 1 ppi the image is rounded up to whole pixels past the artboard.
        if ppi != json!(1) {
            places.extend(p.placed);
        }
    }
    let first = places[0];
    for r in &places {
        let apart = (r.x0 - first.x0).abs() + (r.y0 - first.y0).abs() + (r.width() - first.width()).abs() + (r.height() - first.height()).abs();
        assert!(apart < 1.0, "the image covers the same part of the page: {r:?} vs {first:?}");
    }
    // Art that does not print as a bitmap leaves it unused.
    let p = printed_images(&mut s, &json!({"advanced": {"bitmapResolution": 144}}));
    assert!(p.pdf.is_empty(), "{:?}", p.pdf);
}

#[test]
fn print_as_bitmap_keeps_its_resolution_at_unlinked_print_scales() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let set = json!({
        "advanced": {"printAsBitmap": true, "bitmapResolution": 144},
        "scaling": "custom", "scale": {"width": 200, "height": 100, "linked": false}
    });
    let p = printed_images(&mut s, &set);
    assert_eq!((p.pdf.as_slice(), p.ps.as_slice()), ([(800, 200)].as_slice(), [(800, 200)].as_slice()));
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    let [placed] = p.placed[..] else { panic!("one image: {:?}", p.placed) };
    assert!((placed.width() - 400.0).abs() < 0.01 && (placed.height() - 100.0).abs() < 0.01, "{placed:?}");
}

/// Print as Bitmap prints at `bitmapResolution` on paper: a job printed at 200% renders twice the
/// pixels, and so does one that Fit to Page enlarges, so the image keeps its resolution.
#[test]
fn print_as_bitmap_keeps_its_resolution_at_a_print_scale() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let advanced = json!({"printAsBitmap": true, "bitmapResolution": 144});
    let p = printed_images(&mut s, &json!({"advanced": advanced, "scaling": "custom", "scale": {"width": 200}}));
    assert_eq!((p.pdf.as_slice(), p.ps.as_slice()), ([(800, 400)].as_slice(), [(800, 400)].as_slice()));
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    let fit = printed_images(&mut s, &json!({"advanced": advanced, "scaling": "fit"}));
    let [(w, _)] = fit.pdf[..] else { panic!("one image: {:?}", fit.pdf) };
    let [placed] = fit.placed[..] else { panic!("one image: {:?}", fit.placed) };
    let ppi = f64::from(w) / placed.width() * 72.0;
    assert!((ppi - 144.0).abs() < 2.0, "{w} pixels across {} pt: {ppi} ppi", placed.width());
}

/// A `bitmapResolution` given to `file.print` applies to that job alone; `print.setup` saves it.
#[test]
fn a_bitmap_resolution_given_to_file_print_applies_to_that_job() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let undo = s.active().unwrap().history.undo.len();
    let p = printed_images(&mut s, &json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 144}}));
    assert_eq!(p.pdf, [(400, 200)]);
    assert!(doc(&s).print_setup.is_none(), "the saved settings stay as they are");
    assert_eq!(doc(&s).raster_effects_ppi, 72.0, "and so does the raster effects resolution");
    assert_eq!(s.active().unwrap().history.undo.len(), undo, "printing adds no undo step");
    let v = s.execute("print.setup", &json!({"settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 144}}})).unwrap();
    assert_eq!(v["settings"]["advanced"]["bitmapResolution"], 144.0);
    assert_eq!(printed_images(&mut s, &json!({})).pdf, [(400, 200)], "a job without settings prints at the saved one");
    assert_eq!(printed_images(&mut s, &json!({"advanced": {"bitmapResolution": 0}})).pdf, [(200, 100)], "0 over it: the document's");
    // A saved 0 is left out of the settings, which read it back as 0.
    let v = s.execute("print.setup", &json!({"settings": {"advanced": {"bitmapResolution": 0}}})).unwrap();
    assert!(v["settings"]["advanced"].get("bitmapResolution").is_none(), "{}", v["settings"]["advanced"]);
}

/// A `bitmapResolution` outside 0 and 1–9600 ppi, or that is not a number, is refused by
/// `print.setup`, `print.preview` and `file.print` alike, and nothing is saved.
#[test]
fn a_bitmap_resolution_out_of_range_is_refused() {
    let (mut s, _) = session();
    let undo = s.active().unwrap().history.undo.len();
    for bad in [json!(0.5), json!(-1), json!(-0.001), json!(9600.5), json!(1e300), json!("high"), json!(true), json!([300])] {
        let p = json!({"settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": bad}}});
        for cmd in ["print.setup", "print.preview", "file.print"] {
            let e = s.execute(cmd, &p).map(|v| panic!("{cmd} {bad}: {v}")).unwrap_err().to_string();
            assert!(!bad.is_number() || e.contains("advanced.bitmapResolution must be 1–9600 ppi"), "{cmd} {bad}: {e}");
        }
    }
    assert!(doc(&s).print_setup.is_none());
    assert_eq!(s.active().unwrap().history.undo.len(), undo);
    for ok in [1.0, 9600.0] {
        s.execute("print.preview", &json!({"settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": ok}}})).unwrap();
    }
}

/// A page the pixel limits print below the `bitmapResolution` asked for gets a warning that names
/// the resolution it prints at, in `file.print`'s PDF and PostScript replies and in
/// `print.preview`.
#[test]
fn a_bitmap_resolution_the_pixel_limits_lower_is_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 9000, "height": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 9000, "height": 2})).unwrap();
    let set = json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 600}});
    let p = printed_images(&mut s, &set);
    // 32,766 pixels across 9,000 pt: 262.1 ppi.
    let note = "Print as Bitmap prints at 262 ppi, not the 600 ppi bitmapResolution asks for";
    assert_eq!(p.warnings.iter().filter(|w| w.starts_with(note)).count(), 2, "{:?}", p.warnings);
    let [(w, _)] = p.pdf[..] else { panic!("one image: {:?}", p.pdf) };
    assert!((32_000..=vectorcraft_render::MAX_RASTER_SIDE).contains(&w), "{w} pixels");
    assert_eq!(p.ps, p.pdf);
    let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
    assert!(pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(note)), "{}", pv["warnings"]);
    // A resolution that fits, the document's resolution, and output that is not a bitmap: no note.
    for set in [
        json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 200}}),
        json!({"advanced": {"printAsBitmap": true}}),
        json!({"advanced": {"bitmapResolution": 600}}),
        json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 600}, "output": {"mode": "separations"}}),
    ] {
        let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
        assert!(!pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(CAPPED)), "{set}: {}", pv["warnings"]);
    }
}

/// An artboard with no art prints no image, so the pixel limits a bitmap of it would meet name no
/// lower resolution, also with only art that draws nothing on it in `file.print`; once a background
/// color or art that draws is on it, they do.
#[test]
fn an_empty_artboard_does_not_name_a_lower_bitmap_resolution() {
    let (mut s, _) = session();
    s.execute("artboard.new", &json!({"x": 0, "y": 500, "width": 9000, "height": 2})).unwrap();
    let set = json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 600}});
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 1, "only the artboard with art prints an image: {:?}", p.pdf);
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
    assert!(!pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(CAPPED)), "{}", pv["warnings"]);
    // A background color prints, in file.print and in what print.preview says alike.
    s.execute("artboard.setProps", &json!({"index": 1, "color": "#336699"})).unwrap();
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 2, "{:?}", p.pdf);
    assert_eq!(p.warnings.iter().filter(|w| w.starts_with(CAPPED)).count(), 2, "{:?}", p.warnings);
    let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
    assert!(pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(CAPPED)), "{}", pv["warnings"]);
    s.execute("artboard.setProps", &json!({"index": 1, "color": null})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 500, "width": 9000, "height": 2})).unwrap()["id"].clone();
    // Art that draws nothing prints no image either.
    s.execute("object.setProps", &json!({"ids": [id], "opacity": 0})).unwrap();
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 1, "{:?}", p.pdf);
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    s.execute("object.setProps", &json!({"ids": [id], "opacity": 100})).unwrap();
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 2, "{:?}", p.pdf);
    assert_eq!(p.warnings.iter().filter(|w| w.starts_with(CAPPED)).count(), 2, "{:?}", p.warnings);
}

#[test]
fn simulated_character_outlines_charge_glyph_clip_wrappers() {
    use std::cell::Cell;

    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let group = stroked_type_clip(&mut doc, &magenta);
    let reserved = Cell::new(0);
    let separated = effects::try_separate_type_clip_reserving(
        &group,
        |nodes| {
            reserved.set(reserved.get() + nodes);
            Ok::<_, ()>(())
        },
        |_| Ok(()),
    )
    .unwrap()
    .unwrap();
    let [inner, stroke] = separated.children().unwrap().as_slice() else { panic!("expected the glyph clip and the stroke") };
    assert!(inner.clips() && !stroke.clips());
    // The glyph clip path and the inner clip group are new; the clipped art and the stroke's
    // source type are not.
    assert_eq!(reserved.get(), 2, "the split charges the nodes it makes");

    let refused = effects::try_separate_type_clip_reserving(&group, |_| Err(()), |_| Ok(()));
    assert!(refused.is_err(), "a refused charge stops the split");
}

#[test]
fn simulated_character_outlines_keep_the_stroke_of_empty_glyph_clips() {
    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let mut group = stroked_type_clip(&mut doc, &magenta);
    let Some(NodeKind::Text(t)) = group.children_mut().and_then(|c| c.first_mut()).map(|c| &mut Arc::make_mut(c).kind) else {
        panic!("expected clipping text")
    };
    for run in &mut t.runs {
        run.text = "   ".into();
    }
    let mut visited = Vec::new();
    let separated = effects::try_separate_type_clip_reserving(
        &group,
        |_| Ok::<_, ()>(()),
        |piece| {
            visited.push(piece.name.clone());
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    assert!(named(&separated, "Clipped art").is_none(), "nothing shows through an empty glyph clip");
    assert_eq!(visited.len(), 1, "only the stroke is visited");
    assert_eq!(separated.children().map(Vec::len), Some(1), "the stroke stays outside the clip");
}
