//! Graphic style libraries: the built-in libraries, adding to the document (deduped, one undo step,
//! applied, patterns brought along), saving and loading `.vcstyles` and user libraries.

use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{GraphicStyle, Node, NodeId, OpacityMask, PatternDef};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn names(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect()
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap())
}

#[test]
fn builtin_libraries_are_listed_with_original_styles_using_catalogued_effects() {
    let mut s = session();
    let list = run(&mut s, "graphicStyle.libraries", json!({}));
    let libs = list["libraries"].as_array().unwrap();
    assert!(libs.len() >= 8 && libs.iter().all(|l| l["category"] == "builtIn"), "{libs:?}");
    assert!(libs.iter().any(|l| l["id"] == "game-hud" && l["name"] == "Game HUD"), "{libs:?}");
    assert!(libs.iter().any(|l| l["id"] == "status-effects" && l["name"] == "Status Effects"), "{libs:?}");
    assert!(libs.iter().any(|l| l["id"] == "textures" && l["name"] == "Textures" && l["count"] == 8), "{libs:?}");
    assert!(libs.iter().any(|l| l["id"] == "neon-glow" && l["name"] == "Neon & Glow" && l["count"] == 6), "{libs:?}");
    assert!(libs.iter().any(|l| l["id"] == "paper-cutouts" && l["name"] == "Paper Cutouts" && l["count"] == 6), "{libs:?}");
    assert!(libs.iter().any(|l| l["id"] == "rarity-tiers" && l["name"] == "Rarity Tiers"), "{libs:?}");
    for l in libs {
        let id = l["id"].as_str().unwrap();
        let g = run(&mut s, "graphicStyle.library", json!({"library": id}));
        let styles = g["styles"].as_array().unwrap();
        assert!(!styles.is_empty() && l["count"].as_u64() == Some(styles.len() as u64), "{id}");
        let (_, lib) = cmd::stylelib::library(&s, id).unwrap();
        for st in &lib.styles {
            let ap = &st.appearance;
            let item_fx = ap.items.iter().flat_map(|i| i.effects());
            for e in ap.effects.iter().chain(item_fx) {
                assert!(vectorcraft_render::effects::effect_info(&e.id).is_some(), "{id} / {}: unknown effect {}", st.name, e.id);
            }
        }
    }
    let game = run(&mut s, "graphicStyle.library", json!({"library": "game-hud"}));
    let game_names: Vec<&str> = game["styles"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(game_names, ["Health Fill", "Mana Glow", "Damage Flash", "Quest Outline", "Coin Shine", "Boss Alert"]);
    let status = run(&mut s, "graphicStyle.library", json!({"library": "status-effects"}));
    let status_names: Vec<&str> = status["styles"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(status_names, ["Poison Tint", "Freeze Edge", "Burn Aura", "Stun Pulse", "Stealth Fade", "Shield Buff"]);
    let textures = run(&mut s, "graphicStyle.library", json!({"library": "textures"}));
    let texture_names: Vec<&str> = textures["styles"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    let expected = ["Fine Grain", "Canvas Weave", "Burlap Sack", "Cracked Glaze", "Mosaic Floor", "Quilted Squares", "Leaded Glass", "Damp Paper"];
    assert_eq!(texture_names, expected);
    let neon = run(&mut s, "graphicStyle.library", json!({"library": "neon-glow"}));
    let neon_names: Vec<&str> = neon["styles"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(neon_names, ["Cyan Neon", "Magenta Laser", "Amber Tube", "Electric Lime", "Pulse Violet", "Cobalt Phosphor"]);
    let id = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "game-hud", "name": "Mana Glow", "apply": true, "ids": [id.0]}));
    assert_eq!((names(&r["added"]), r["applied"].as_str()), (vec!["Mana Glow"], Some("Mana Glow")));
    let node = doc(&s).node(id).unwrap();
    assert_eq!(node.appearance.fill_paint(), Paint::solid(vectorcraft_color::Color::from_hex("#3498db").unwrap()));
    assert_eq!(node.appearance.stroke_paint(), Paint::None);
    assert_eq!(node.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.outerGlow"]);
    let id2 = rect(&mut s, 60.0, 20.0, 40.0, 30.0);
    let r2 = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "status-effects", "name": "Poison Tint", "apply": true, "ids": [id2.0]}));
    assert_eq!((names(&r2["added"]), r2["applied"].as_str()), (vec!["Poison Tint"], Some("Poison Tint")));
    let node2 = doc(&s).node(id2).unwrap();
    assert_eq!(node2.appearance.fill_paint(), Paint::solid(vectorcraft_color::Color::from_hex("#2ecc71").unwrap()));
    assert_eq!(node2.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.outerGlow"]);
    // By name in any case.
    assert_eq!(run(&mut s, "graphicStyle.library", json!({"library": "shadows and glows"}))["id"], "shadows-glows");
    assert!(s.execute("graphicStyle.library", &json!({"library": "nope"})).is_err());
}

#[test]
fn paper_cutout_style_applies_to_an_object_and_undoes_together() {
    let mut s = session();
    let id = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    let before = doc(&s).node(id).unwrap().appearance.clone();
    let undo_before = undo_len(&s);
    let result =
        run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "paper-cutouts", "name": "Coral Layers", "apply": true, "ids": [id.0]}));
    assert_eq!((names(&result["added"]), result["applied"].as_str()), (vec!["Coral Layers"], Some("Coral Layers")));
    assert_eq!(undo_len(&s), undo_before + 1);
    let applied = &doc(&s).node(id).unwrap().appearance;
    assert_eq!(applied.items.len(), 3);
    assert_eq!(applied.effects[0].id, "stylize.dropShadow");
    assert_eq!(applied.effects[0].params["blur"], 0.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(doc(&s).node(id).unwrap().appearance, before);
}

/// The inside of a square, a circle and a star with each filter style is near the style's fill, or drawn in
/// black strokes on white, and shows the filter's texture.
#[test]
fn painted_and_textured_styles_keep_their_colors_on_any_shape() {
    use std::collections::BTreeMap;

    // The columns and rows inside each shape, clear of its outline.
    let insides = [(30..70, 30..70), (130..170, 30..70), (240..260, 43..63)];
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
    let mut seen = 0;
    for library in ["painted-sketched", "textures"] {
        for g in &cmd::stylelib::library(&session(), library).unwrap().1.styles {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 300, "height": 100}));
            for (shape, place) in [
                ("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})),
                ("shape.ellipse", json!({"x": 110, "y": 10, "width": 80, "height": 80})),
                ("shape.star", json!({"cx": 250, "cy": 53, "radius1": 43, "radius2": 20, "points": 5})),
            ] {
                run(&mut s, shape, place);
                run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": g.name, "apply": true}));
            }
            let drawn = vectorcraft_render::Renderer::new().render(doc(&s), 300, 100, craft_geom::Affine::IDENTITY, &opts);
            for (columns, rows) in insides.clone() {
                let mut counts: BTreeMap<[u8; 3], usize> = BTreeMap::new();
                for (x, y) in rows.flat_map(|y| columns.clone().map(move |x| (x, y))) {
                    let [r, g, b, _] = drawn.pixel(x, y);
                    *counts.entry([r, g, b]).or_default() += 1;
                }
                let all: usize = counts.values().sum();
                let mean = [0, 1, 2].map(|c| counts.iter().map(|(v, n)| f64::from(v[c]) * *n as f64).sum::<f64>() / all as f64);
                match g.name.as_str() {
                    // Black strokes on white.
                    "Charcoal Shade" | "Fine Pen" => assert!((30.0..180.0).contains(&mean[0]), "{}: {mean:?}", g.name),
                    // Panes of a gradient between black borders.
                    "Leaded Glass" => assert!(mean[0] > 90.0 && mean[0] > 2.0 * mean[2], "{}: {mean:?}", g.name),
                    _ => {
                        let Paint::Solid { color, .. } = g.appearance.fill_paint() else { panic!("{}: a solid fill", g.name) };
                        let far = color.to_rgba8(1.0).into_iter().zip(mean).map(|(fill, v)| (f64::from(fill) - v).abs()).fold(0.0, f64::max);
                        assert!(far < 40.0, "{}: {mean:?} is {far} from the fill", g.name);
                    }
                }
                // Ink Contour draws along the outline only.
                assert!(counts.len() > 1 || g.name == "Ink Contour", "{} is one flat color", g.name);
                seen += 1;
            }
        }
    }
    assert_eq!(seen, 3 * 15);
}

/// The weave of Pastel Heather is as light in each quarter of a shape as in the others.
#[test]
fn pastel_heather_weaves_evenly_across_any_shape() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 300, "height": 100}));
    for (shape, place) in [
        ("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})),
        ("shape.ellipse", json!({"x": 110, "y": 10, "width": 80, "height": 80})),
        ("shape.star", json!({"cx": 250, "cy": 53, "radius1": 43, "radius2": 20, "points": 5})),
    ] {
        run(&mut s, shape, place);
        run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "painted-sketched", "name": "Pastel Heather", "apply": true}));
    }
    let opts = vectorcraft_render::RenderOptions { background: None, ..Default::default() };
    let drawn = vectorcraft_render::Renderer::new().render(doc(&s), 300, 100, craft_geom::Affine::IDENTITY, &opts);
    for (shape, left, middle) in [("square", 0, 50), ("circle", 100, 50), ("star", 200, 53)] {
        // The sum of each channel and the number of the pixels that the shape covers, by quarter.
        let mut quarters = [([0.0; 3], 0.0); 4];
        for (x, y) in (0..100).flat_map(|y| (left..left + 100).map(move |x| (x, y))) {
            let [color @ .., alpha] = drawn.pixel(x, y);
            if alpha == 255 {
                let (sum, count) = &mut quarters[usize::from(x >= left + 50) + 2 * usize::from(y >= middle)];
                sum.iter_mut().zip(color).for_each(|(sum, v)| *sum += f64::from(v));
                *count += 1.0;
            }
        }
        let fewest = quarters.iter().fold(f64::MAX, |fewest, (_, count)| fewest.min(*count));
        assert!(fewest > 400.0, "{shape}: {quarters:?}");
        let means = quarters.map(|(sum, count)| sum.map(|v| v / count));
        for c in 0..3 {
            let (least, most) = means.iter().fold((f64::MAX, f64::MIN), |(least, most), mean| (least.min(mean[c]), most.max(mean[c])));
            assert!(most - least < 4.0, "{shape}, channel {c}: {means:?}");
        }
    }
}

#[test]
fn painted_and_sketched_styles_set_every_effect_setting_and_reopen_applied() {
    let mut s = session();
    let list = run(&mut s, "graphicStyle.libraries", json!({}));
    let libs = list["libraries"].as_array().unwrap();
    let at = libs.iter().position(|l| l["id"] == "painted-sketched").expect("listed");
    assert_eq!((libs[at]["name"].as_str(), libs[at]["count"].as_u64()), (Some("Painted and Sketched"), Some(7)));
    assert_eq!(libs[at - 1]["id"], "textures");
    let g = run(&mut s, "graphicStyle.library", json!({"library": "Painted and Sketched"}));
    let listed: Vec<(&str, &str, Vec<&str>)> =
        g["styles"].as_array().unwrap().iter().map(|x| (x["name"].as_str().unwrap(), x["fill"].as_str().unwrap(), names(&x["effects"]))).collect();
    let want = [
        ("Washed Blue", "#8ab9c9", "artistic.sponge"),
        ("Bristle Ochre", "#c4975a", "artistic.paintDaubs"),
        ("Pastel Heather", "#a78ca5", "texture.texturizer"),
        ("Charcoal Shade", "#666666", "sketch.graphicPen"),
        ("Ink Contour", "#d9e2df", "brushStrokes.inkOutlines"),
        ("Wet Ink", "#3a4b54", "artistic.smudgeStick"),
        ("Fine Pen", "#8f8b80", "sketch.graphicPen"),
    ];
    assert_eq!(listed, want.iter().map(|&(n, f, e)| (n, f, vec![e])).collect::<Vec<_>>());
    // Every setting of each effect is given, with the catalog's key and kind of value.
    let (_, lib) = cmd::stylelib::library(&s, "painted-sketched").unwrap();
    for st in &lib.styles {
        let e = &st.appearance.effects[0];
        let defaults = vectorcraft_render::effects::effect_info(&e.id).unwrap().defaults;
        let (set, all) = (e.params.as_object().unwrap(), defaults.as_object().unwrap());
        let keys = |m: &serde_json::Map<String, Value>| m.keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(set), keys(all), "{}", st.name);
        for (k, v) in set {
            let kind = |v: &Value| (v.is_number(), v.is_string(), v.is_boolean());
            assert_eq!(kind(v), kind(&all[k]), "{} / {k}", st.name);
        }
    }
    let strokes: Vec<(&str, f64)> =
        lib.styles.iter().filter(|g| g.appearance.stroke_paint() != Paint::None).map(|g| (g.name.as_str(), g.appearance.stroke_width())).collect();
    assert_eq!(strokes, [("Ink Contour", 2.0)]);

    // Each one adds and applies to a rectangle in one undo step.
    let mut ids = vec![];
    for (i, (name, fill, effect)) in want.iter().enumerate() {
        let id = rect(&mut s, 10.0 + 25.0 * i as f64, 20.0, 20.0, 30.0);
        let before = undo_len(&s);
        let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "painted-sketched", "name": name, "apply": true, "ids": [id.0]}));
        assert_eq!((names(&r["added"]), r["applied"].as_str()), (vec![*name], Some(*name)));
        assert_eq!(undo_len(&s), before + 1, "{name}");
        let node = doc(&s).node(id).unwrap();
        assert_eq!(node.appearance.fill_paint(), Paint::solid(vectorcraft_color::Color::from_hex(fill).unwrap()), "{name}");
        assert_eq!(node.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [*effect]);
        assert_eq!(node.appearance.effects[0].params, lib.style(name).unwrap().appearance.effects[0].params, "{name}");
        ids.push((id, *name));
    }
    // Adding one again reuses it: no new style, no undo step.
    let before = (undo_len(&s), doc(&s).graphic_styles.len());
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "painted-sketched", "name": "Wet Ink"}));
    assert_eq!((names(&r["added"]), names(&r["existing"])), (vec![], vec!["Wet Ink"]));
    assert_eq!((undo_len(&s), doc(&s).graphic_styles.len()), before);
    // An unknown style or library changes nothing.
    assert!(s.execute("graphicStyle.addFromLibrary", &json!({"library": "painted-sketched", "names": ["Wet Ink", "Nope"]})).is_err());
    assert!(s.execute("graphicStyle.addFromLibrary", &json!({"library": "painted-and-sketched", "name": "Wet Ink"})).is_err());
    assert_eq!((undo_len(&s), doc(&s).graphic_styles.len()), before);

    // Saved and opened again, the styles keep their effects and the rectangles stay linked to them.
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    run(&mut s, "document.open", json!({"name": "painted.vectorcraft", "dataBase64": b64}));
    for (id, name) in &ids {
        let d = doc(&s);
        let style = d.graphic_style(name).unwrap();
        assert!(style.same_look(lib.style(name).unwrap()), "{name}");
        let node = d.node(*id).unwrap();
        assert_eq!((node.extras().graphic_style, &node.appearance.effects), (Some(style.id), &style.appearance.effects), "{name}");
    }

    // Empty `names` adds the whole library in order.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "painted-sketched", "name": "Fine Pen"}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "painted-sketched", "names": []}));
    assert_eq!((names(&r["added"]), names(&r["existing"])), (want[..6].iter().map(|w| w.0).collect::<Vec<_>>(), vec!["Fine Pen"]));
}

#[test]
fn add_dedupes_names_as_one_undo_step() {
    let mut s = session();
    let before = (undo_len(&s), doc(&s).graphic_styles.len());
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "names": ["Halo", "Ember", "Halo"]}));
    assert_eq!((names(&r["added"]), names(&r["existing"])), (vec!["Halo", "Ember"], vec![]));
    assert_eq!(undo_len(&s), before.0 + 1, "one undo step");
    let d = doc(&s);
    assert_eq!(d.graphic_styles.len(), before.1 + 2);
    let halo = d.graphic_style("Halo").unwrap();
    assert!(halo.id != 0 && d.graphic_styles.iter().filter(|g| g.id == halo.id).count() == 1, "a fresh id");
    // Adding again finds them and changes nothing (no undo step).
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo"}));
    assert_eq!((names(&r["added"]), names(&r["existing"])), (vec![], vec!["Halo"]));
    assert_eq!(undo_len(&s), before.0 + 1);
    // A name taken by another look gets a number.
    let id = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    run(&mut s, "graphicStyle.new", json!({"name": "Feathered", "id": id.0}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "names": ["Feathered"]}));
    assert_eq!(names(&r["added"]), ["Feathered 2"]);
    assert_eq!(doc(&s).graphic_style("Feathered 2").unwrap().appearance.effects[0].id, "stylize.feather");
    // The whole library; undo removes a whole add.
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "hand-drawn"}));
    let all = cmd::stylelib::library(&s, "hand-drawn").unwrap().1.len();
    assert_eq!(r["added"].as_array().unwrap().len(), all);
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).graphic_style("Sketchy Line").is_none() && doc(&s).graphic_style("Feathered 2").is_some());
    assert!(s.execute("graphicStyle.addFromLibrary", &json!({"library": "hand-drawn", "name": "Nope"})).is_err());
}

#[test]
fn add_with_apply_styles_the_selection_in_the_same_undo_step() {
    let mut s = session();
    let id = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    let before = undo_len(&s);
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "gradient-finishes", "name": "Spotlight", "apply": true}));
    assert_eq!(r["applied"], "Spotlight");
    assert_eq!(undo_len(&s), before + 1, "added and applied as one step");
    let (g, linked) = s.selection_graphic_style().unwrap();
    assert_eq!((g.name.as_str(), linked), ("Spotlight", true));
    // The unit-box gradient lands at the same place relative to the object's bounds.
    let Paint::Gradient(gp) = doc(&s).node(id).unwrap().appearance.fill_paint() else { panic!("a gradient") };
    let geom = gp.geom.unwrap();
    assert!((geom.start - Point::new(10.0 + 0.35 * 100.0, 20.0 + 0.3 * 50.0)).hypot() < 1e-6, "{geom:?}");
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).graphic_style("Spotlight").is_none());
    assert_eq!(doc(&s).node(id).unwrap().extras().graphic_style, None);
    // `ids` targets objects without a selection; an existing style is applied as is.
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "blends-transparency", "name": "Ghosted"}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "blends-transparency", "name": "Ghosted", "apply": true, "ids": [id.0]}));
    assert_eq!((names(&r["existing"]), r["applied"].as_str()), (vec!["Ghosted"], Some("Ghosted")));
    assert_eq!(doc(&s).node(id).unwrap().opacity, 0.4);
}

#[test]
fn add_with_apply_and_nothing_selected_styles_the_next_object() {
    let mut s = session();
    let new_art = |s: &mut Session| run(s, "appearance.newArt", json!({}));
    let before = undo_len(&s);
    let params = json!({"library": "shadows-glows", "names": ["Halo", "Ember"], "apply": true});
    let r = run(&mut s, "graphicStyle.addFromLibrary", params.clone());
    assert_eq!((names(&r["added"]), r["newArt"].clone(), r.get("applied")), (vec!["Halo", "Ember"], json!(true), None));
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    assert_eq!(new_art(&mut s)["graphicStyle"], "Halo", "the first one");
    rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    let (g, linked) = s.selection_graphic_style().expect("the new rectangle is linked");
    assert_eq!((g.name.as_str(), linked), ("Halo", true));

    // A style the document already has is set again without an undo step.
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Ember"}));
    let before = undo_len(&s);
    let r = run(&mut s, "graphicStyle.addFromLibrary", params);
    assert_eq!((names(&r["existing"]), r["newArt"].clone()), (vec!["Halo", "Ember"], json!(true)));
    assert_eq!((undo_len(&s), new_art(&mut s)["graphicStyle"].clone()), (before, json!("Halo")));

    // Without `apply`, new art keeps its look.
    let q = new_art(&mut s);
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Haze"}));
    assert_eq!((names(&r["added"]), r.get("newArt")), (vec!["Haze"], None));
    assert_eq!(new_art(&mut s), q);
}

/// `add` stacks the added style on the look new art has, which keeps its opacity: the next object shows both, unlinked.
#[test]
fn add_on_top_with_nothing_selected_stacks_the_style_on_new_art() {
    let mut s = session();
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "blends-transparency", "name": "Ghosted", "apply": true}));
    let before = undo_len(&s);
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Ember", "apply": true, "add": true}));
    assert_eq!((names(&r["added"]), r["newArt"].clone(), undo_len(&s)), (vec!["Ember"], json!(true), before + 1));
    let id = rect(&mut s, 10.0, 80.0, 100.0, 50.0);
    let (n, look) = (doc(&s).node(id).unwrap(), |name| &doc(&s).graphic_style(name).unwrap().appearance);
    let fills: Vec<Paint> = n.appearance.items.iter().filter(|it| it.is_fill()).map(|it| it.paint().clone()).collect();
    assert_eq!(fills, [look("Ghosted").fill_paint(), look("Ember").fill_paint()]);
    assert_eq!((n.appearance.stroke_paint(), n.opacity), (look("Ghosted").stroke_paint(), 0.4));
    assert_eq!(n.appearance.effects, look("Ember").effects);
    assert_eq!(n.extras().graphic_style, None);
}

/// A targeted layer with nothing selected takes the style; new art does not.
#[test]
fn add_with_apply_styles_a_targeted_layer() {
    let mut s = session();
    let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "layer.target", json!({"id": layer}));
    assert!(s.doc().unwrap().selection.objects.is_empty());
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo", "apply": true}));
    assert_eq!((r["applied"].as_str(), r.get("newArt")), (Some("Halo"), None));
    let d = doc(&s);
    assert_eq!(d.node(NodeId(layer)).unwrap().extras().graphic_style, Some(d.graphic_style("Halo").unwrap().id));
}

/// The style set for new art is the one added, under the number it got, not the document's style of its name.
#[test]
fn new_art_takes_a_library_style_added_under_a_number() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    run(&mut s, "graphicStyle.new", json!({"name": "Halo", "id": id.0}));
    run(&mut s, "select.none", json!({}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo", "apply": true}));
    assert_eq!((names(&r["added"]), r["newArt"].clone()), (vec!["Halo 2"], json!(true)));
    rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    let (g, linked) = s.selection_graphic_style().unwrap();
    assert_eq!((g.name.as_str(), linked), ("Halo 2", true));
}

#[test]
fn applying_an_empty_library_is_refused() {
    let mut s = session();
    let data = vectorcraft_doc::style_libs::write(&vectorcraft_doc::StyleLibrary { name: "Bare".into(), ..Default::default() });
    let loaded = run(&mut s, "graphicStyle.loadLibrary", json!({"data": data, "name": "Bare.vcstyles"}));
    assert_eq!(loaded["count"], 0);
    let params = |apply: bool| json!({"library": loaded["library"], "apply": apply});
    let (before, new_art) = (undo_len(&s), run(&mut s, "appearance.newArt", json!({})));
    assert!(s.execute("graphicStyle.addFromLibrary", &params(true)).is_err());
    assert_eq!((undo_len(&s), run(&mut s, "appearance.newArt", json!({}))), (before, new_art));
    assert_eq!(names(&run(&mut s, "graphicStyle.addFromLibrary", params(false))["added"]), Vec::<&str>::new());
}

/// Undoing the add takes the style out of the document; the next object drawn has its look, unlinked.
#[test]
fn new_art_is_not_linked_to_a_library_style_whose_add_was_undone() {
    let mut s = session();
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo", "apply": true}));
    let look = doc(&s).graphic_style("Halo").unwrap().appearance.clone();
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).graphic_style("Halo").is_none());
    let id = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    let n = doc(&s).node(id).unwrap();
    assert_eq!(n.extras().graphic_style, None);
    assert_eq!((n.appearance.fill_paint(), &n.appearance.effects), (look.fill_paint(), &look.effects));
}

#[test]
fn add_with_null_or_empty_ids_is_refused_and_adds_nothing() {
    let mut s = session();
    let before = undo_len(&s);
    let new_art = run(&mut s, "appearance.newArt", json!({}));
    for ids in [Value::Null, json!([])] {
        let params = json!({"library": "shadows-glows", "name": "Halo", "apply": true, "ids": ids});
        assert!(s.execute("graphicStyle.addFromLibrary", &params).is_err(), "{ids}");
        assert!(doc(&s).graphic_style("Halo").is_none(), "{ids}");
        assert_eq!(undo_len(&s), before, "{ids}");
        assert_eq!(run(&mut s, "appearance.newArt", json!({})), new_art, "{ids}");
    }
    let added = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo", "apply": true}));
    assert_eq!(names(&added["added"]), ["Halo"]);
    assert!(added.get("applied").is_none());
}

#[test]
fn add_with_ids_left_out_applies_to_selection() {
    let mut s = session();
    let id = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    let before = undo_len(&s);
    let result = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo", "apply": true}));
    assert_eq!(result["applied"], "Halo");
    assert_eq!(undo_len(&s), before + 1);
    let (style, linked) = s.selection_graphic_style().unwrap();
    assert_eq!((style.name.as_str(), linked), ("Halo", true));
    assert_eq!(doc(&s).node(id).unwrap().extras().graphic_style, Some(style.id));
}

#[test]
fn textures_styles_apply_their_texture_effects_and_keep_their_params_through_save_and_open() {
    let mut s = session();
    let (_, lib) = cmd::stylelib::library(&s, "textures").unwrap();
    let mut ids = vec![];
    for (i, g) in lib.styles.iter().enumerate() {
        let id = rect(&mut s, (i % 4) as f64 * 50.0, (i / 4) as f64 * 50.0, 40.0, 40.0);
        let before = undo_len(&s);
        let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "textures", "name": g.name, "apply": true, "ids": [id.0]}));
        assert_eq!((names(&r["added"]), r["applied"].as_str()), (vec![g.name.as_str()], Some(g.name.as_str())));
        assert_eq!(undo_len(&s), before + 1, "{}: added and applied as one step", g.name);
        ids.push(id);
    }
    let effects = |s: &Session| -> Vec<Vec<(String, Value)>> {
        ids.iter().map(|id| doc(s).node(*id).unwrap().appearance.effects.iter().map(|e| (e.id.clone(), e.params.clone())).collect()).collect()
    };
    let applied = effects(&s);
    let effect_ids: Vec<Vec<&str>> = applied.iter().map(|fx| fx.iter().map(|(id, _)| id.as_str()).collect()).collect();
    assert_eq!(
        effect_ids,
        [
            ["texture.grain"],
            ["texture.texturizer"],
            ["texture.texturizer"],
            ["texture.craquelure"],
            ["texture.mosaicTiles"],
            ["texture.patchwork"],
            ["texture.stainedGlass"],
            ["sketch.waterPaper"],
        ]
    );

    let rarity = run(&mut s, "graphicStyle.library", json!({"library": "rarity-tiers"}));
    let rarity_names: Vec<&str> = rarity["styles"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(rarity_names, ["Common Fill", "Rare Glow", "Epic Edge", "Legendary Aura", "Mythic Pulse", "Unique Shine"]);
    assert_eq!(applied[1][0].1["texture"], "canvas");
    assert_eq!(applied[3][0].1["crackSpacing"], 12.0);
    for (fx, g) in applied.iter().zip(&lib.styles) {
        let want: Vec<(String, Value)> = g.appearance.effects.iter().map(|e| (e.id.clone(), e.params.clone())).collect();
        assert_eq!(fx, &want, "{} applies the library's params", g.name);
    }
    let b64 = run(&mut s, "document.serialize", json!({"format": "vectorcraft"}))["dataBase64"].as_str().unwrap().to_string();
    run(&mut s, "document.open", json!({"name": "textures.vectorcraft", "dataBase64": b64}));
    assert_eq!(effects(&s), applied, "the params survive a save and open");
    for g in &lib.styles {
        let saved = doc(&s).graphic_style(&g.name).unwrap();
        assert!(saved.same_look(g), "{} keeps its look", g.name);
        assert!(ids.iter().any(|id| doc(&s).node(*id).unwrap().extras().graphic_style == Some(saved.id)), "{} stays linked", g.name);
    }
}

/// A document with pattern `name` (a dot) and its swatch.
fn add_pattern(s: &mut Session, name: &str, radius: f64) {
    s.edit("Pattern", |d, _| {
        let dot = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(0.0, 0.0, radius, radius)), vectorcraft_doc::Appearance::default_art());
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new(name, vec![Arc::new(dot)]) });
        d.swatches.push(Swatch { name: name.into(), paint: pattern(name), global: false, spot: false });
        Ok(())
    })
    .unwrap();
}

fn pattern(name: &str) -> Paint {
    Paint::Pattern { pattern: name.into(), xf: Default::default() }
}

/// A style whose pattern tile is painted with a global swatch: the document it was loaded from has the style already, and
/// another document takes the tile in the colors it shows, linked to no swatch of its own.
#[test]
fn a_style_with_a_linked_pattern_tile_is_reused_and_comes_in_unlinked() {
    let mut s = session();
    add_pattern(&mut s, "Dots", 4.0);
    run(&mut s, "swatch.new", json!({"name": "Ink One", "color": "#cc3300", "global": true}));
    let ink = doc(&s).tint_paint("Ink One", 1.0).unwrap();
    s.edit("Ink", |d, _| {
        Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(ink.clone());
        Ok(())
    })
    .unwrap();
    let id = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    run(&mut s, "paint.setFill", json!({"swatch": "Dots"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Dotted", "id": id.0}));
    let data = run(&mut s, "document.serialize", json!({}))["dataBase64"].clone();
    let library = run(&mut s, "graphicStyle.loadLibrary", json!({"dataBase64": data, "name": "Kit.vectorcraft"}))["library"].clone();

    let before = doc(&s).clone();
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Dotted"}));
    assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Dotted"])));
    assert_eq!(*doc(&s), before, "the document's own style and tile are used");

    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink One", "color": "#0033cc", "global": true}));
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Dotted"}));
    let tile = doc(&s).pattern("Dots").unwrap().art[0].appearance.fill_paint();
    assert_eq!(tile, Paint::solid(ink.color().unwrap()));
}

/// A gradient between two spot inks, which are added to the document's swatches.
fn two_ink_gradient(s: &mut Session) -> Paint {
    let inks = [("Warm Ink", Color::rgb(1.0, 0.2, 0.0)), ("Cool Ink", Color::rgb(0.2, 0.6, 1.0))];
    s.edit("Spot inks", |d, _| {
        for (name, color) in inks {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        }
        Ok(())
    })
    .unwrap();
    let stops = inks
        .into_iter()
        .zip([0.0, 1.0])
        .map(|((name, color), offset)| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color) })
        .collect();
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
}

/// The stops of gradient paint `p`.
fn stops(p: &Paint) -> Vec<GradientStop> {
    let Paint::Gradient(g) = p else { panic!("a gradient") };
    g.gradient.stops.clone()
}

/// A gradient between two spot inks in a style's own fill, or in the art of the brush it strokes with, keeps the colors
/// of the inks printed over each other, without the links, in a library file and in a library loaded from the document.
/// The document finds its own fill and its own brush in the library again.
#[test]
fn a_style_library_fill_and_brush_keep_the_overlap_of_two_spot_inks() {
    use vectorcraft_color::cms;
    for mode in ["rgb", "cmyk"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": mode}));
        let paint = two_ink_gradient(&mut s);
        let art = rect(&mut s, 0.0, 0.0, 40.0, 10.0);
        run(&mut s, "brush.new", json!({"type": "art", "name": "Slab", "ids": [art.0]}));
        let filled = rect(&mut s, 0.0, 20.0, 40.0, 40.0);
        let inked = rect(&mut s, 0.0, 80.0, 40.0, 40.0);
        run(&mut s, "brush.apply", json!({"ids": [inked.0], "name": "Slab"}));
        s.edit("Gradient", |d, _| {
            d.node_mut(filled).unwrap().appearance.set_fill(paint.clone());
            let mut brushes = vectorcraft_brush::library(d);
            brushes.iter_mut().find(|b| b.name == "Slab").unwrap().art_mut()[0].appearance.set_fill(paint.clone());
            vectorcraft_brush::store(d, &brushes);
            Ok(())
        })
        .unwrap();
        run(&mut s, "graphicStyle.new", json!({"name": "Filled", "id": filled.0}));
        run(&mut s, "graphicStyle.new", json!({"name": "Inked", "id": inked.0}));
        let d = doc(&s);
        let colors = cms::for_document(d.color_profiles.rgb.as_deref(), d.color_profiles.cmyk.as_deref());
        let mut shown = cms::with_active(colors, || vectorcraft_doc::inks::shown_paint(d, &paint).into_owned());
        vectorcraft_doc::style_libs::unlink_paint(&mut shown);
        let expected = stops(&shown);
        assert!(expected.len() > stops(&paint).len(), "{mode}");

        let file = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Filled", "Inked"], "name": "Kit"}))["data"].clone();
        let document = run(&mut s, "document.serialize", json!({}))["dataBase64"].clone();
        for source in [json!({"data": file, "name": "Kit.vcstyles"}), json!({"dataBase64": document, "name": "Inks.vectorcraft"})] {
            let name = source["name"].clone();
            let library = run(&mut s, "graphicStyle.loadLibrary", source)["library"].clone();
            let (_, lib) = cmd::stylelib::library(&s, library.as_str().unwrap()).unwrap();
            assert_eq!(stops(&lib.style("Filled").unwrap().appearance.fill_paint()), expected, "{mode}, {name}: the fill");
            let brush = lib.brushes.iter().find(|b| b["name"] == "Slab").unwrap_or_else(|| panic!("{mode}, {name}: the brush"));
            let brush = vectorcraft_brush::Brush::from_json(brush.clone()).unwrap();
            assert_eq!(stops(&brush.art()[0].appearance.fill_paint()), expected, "{mode}, {name}: the brush");
            let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "names": ["Filled", "Inked"]}));
            assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Filled", "Inked"])), "{mode}, {name}");
        }
    }
}

/// A style whose fill or stroke is linked to a swatch is not added again from a library saved from the document or
/// loaded from it, and keeps its links. After the swatch changes color, the style in the library is another one.
#[test]
fn a_style_linked_to_swatches_is_reused_with_its_links() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink One", "color": "#cc3300", "global": true}));
    let id = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let tint = doc(&s).tint_paint("Ink One", 0.5).unwrap();
    let ink = doc(&s).tint_paint("Ink One", 1.0).unwrap();
    s.edit("Ink", |d, _| {
        let look = &mut d.node_mut(id).unwrap().appearance;
        look.set_fill(tint.clone());
        look.set_stroke(ink.clone());
        Ok(())
    })
    .unwrap();
    run(&mut s, "graphicStyle.new", json!({"name": "Inked", "id": id.0}));
    let file = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Inked"], "name": "Kit"}))["data"].clone();
    let document = run(&mut s, "document.serialize", json!({}))["dataBase64"].clone();
    let before = doc(&s).clone();
    let steps = undo_len(&s);
    let sources = [json!({"data": file, "name": "Kit.vcstyles"}), json!({"dataBase64": document, "name": "Inks.vectorcraft"})];
    let libraries = sources.map(|source| run(&mut s, "graphicStyle.loadLibrary", source)["library"].clone());
    for library in &libraries {
        let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Inked"}));
        assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Inked"])), "{library}");
        assert_eq!(*doc(&s), before, "{library}: the document's own style is used");
        assert_eq!(undo_len(&s), steps, "{library}");
    }
    let style = doc(&s).graphic_style("Inked").unwrap();
    assert_eq!((style.appearance.fill_paint(), style.appearance.stroke_paint()), (tint, ink));

    run(&mut s, "swatch.edit", json!({"name": "Ink One", "color": "#0033cc"}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": libraries[0], "name": "Inked"}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Inked 2"]), &json!([])));
}

/// In a CMYK document with a profile of its own, a style's gradient between two spot inks is saved in the inks of that
/// profile, also while a document without one is in front. The document finds the style again.
#[test]
fn a_saved_style_mixes_two_spot_inks_with_the_documents_own_cmyk_profile() {
    use vectorcraft_color::cms;
    // The commands make each document's profiles active in the whole process.
    if !crate::tests::in_own_process("tests::stylelib::a_saved_style_mixes_two_spot_inks_with_the_documents_own_cmyk_profile") {
        return;
    }
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    run(&mut s, "edit.assignProfile", json!({"cmyk": cms::FOGRA51_CMYK}));
    let paint = two_ink_gradient(&mut s);
    let id = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    s.edit("Gradient", |d, _| {
        d.node_mut(id).unwrap().appearance.set_fill(paint.clone());
        Ok(())
    })
    .unwrap();
    run(&mut s, "graphicStyle.new", json!({"name": "Filled", "id": id.0}));
    let mixed = |s: &Session, colors| {
        let mut shown = cms::with_active(colors, || vectorcraft_doc::inks::shown_paint(doc(s), &paint).into_owned());
        vectorcraft_doc::style_libs::unlink_paint(&mut shown);
        stops(&shown)
    };
    let expected = mixed(&s, cmd::colormgmt::doc_cms(doc(&s)));
    assert_ne!(expected, mixed(&s, cms::working()), "the profiles mix the inks differently");

    // Another session brings a document without profiles to the front.
    let mut other = Session::new();
    let mut working_in_front = || run(&mut other, "file.new", json!({"width": 100, "height": 100}));
    working_in_front();
    let file = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Filled"], "name": "Kit"}))["data"].clone();
    working_in_front();
    let library = run(&mut s, "graphicStyle.loadLibrary", json!({"data": file, "name": "Kit.vcstyles"}))["library"].clone();
    let (_, lib) = cmd::stylelib::library(&s, library.as_str().unwrap()).unwrap();
    assert_eq!(stops(&lib.style("Filled").unwrap().appearance.fill_paint()), expected);
    working_in_front();
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Filled"}));
    assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Filled"])));
}

/// A pattern tile with a gradient between two spot inks keeps, in a library loaded from its document, the colors of the
/// inks printed over each other, without the links. The document finds its own tile again; another one takes the
/// library's.
#[test]
fn a_style_library_tile_keeps_the_overlap_of_two_spot_inks() {
    let mut s = session();
    add_pattern(&mut s, "Dots", 4.0);
    let paint = two_ink_gradient(&mut s);
    s.edit("Tile", |d, _| {
        Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(paint.clone());
        Ok(())
    })
    .unwrap();
    let id = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    run(&mut s, "paint.setFill", json!({"swatch": "Dots"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Dotted", "id": id.0}));
    let data = run(&mut s, "document.serialize", json!({}))["dataBase64"].clone();
    let loaded = run(&mut s, "graphicStyle.loadLibrary", json!({"dataBase64": data, "name": "Inks.vectorcraft"}));
    let library = loaded["library"].as_str().unwrap();
    let (_, lib) = cmd::stylelib::library(&s, library).unwrap();
    let tile = lib.patterns[0].art[0].appearance.fill_paint();
    let shown = stops(&tile);
    assert!(shown.len() > stops(&paint).len());
    assert_eq!(shown.iter().filter_map(|stop| stop.swatch.as_deref()).collect::<Vec<_>>(), [""; 0], "no links");
    let mut expected = vectorcraft_doc::inks::shown_paint(doc(&s), &paint).into_owned();
    vectorcraft_doc::style_libs::unlink_paint(&mut expected);
    assert_eq!(tile, expected);

    let before = doc(&s).clone();
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Dotted"}));
    assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Dotted"])));
    assert_eq!(*doc(&s), before);

    run(&mut s, "graphicStyle.delete", json!({"name": "Dotted"}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Dotted"}));
    assert_eq!(r["added"], json!(["Dotted"]));
    assert_eq!(doc(&s).patterns, before.patterns);
    assert_eq!(doc(&s).graphic_style("Dotted").unwrap().appearance.fill_paint(), pattern("Dots"));

    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Dotted"}));
    assert_eq!(doc(&s).pattern("Dots").unwrap().art[0].appearance.fill_paint(), tile);
}

#[test]
fn save_and_load_round_trip_with_patterns_and_unlinked_swatches() {
    let mut s = session();
    add_pattern(&mut s, "Dots", 4.0);
    run(&mut s, "swatch.edit", json!({"name": "Red", "global": true}));
    let id = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    run(&mut s, "paint.setFill", json!({"swatch": "Dots"}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Red"}));
    run(&mut s, "transparency.set", json!({"opacity": 50, "blend": "Multiply"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Dotted", "id": id.0}));
    let r = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Dotted", "Sunshine"], "name": "Kit"}));
    assert_eq!(r["count"], 2);
    let data = r["data"].as_str().unwrap().to_string();
    assert!(data.contains("\"vcstyles\""));
    let r = run(&mut s, "graphicStyle.loadLibrary", json!({"data": data, "name": "kit.vcstyles"}));
    assert_eq!((r["name"].as_str(), r["count"].as_u64()), (Some("Kit"), Some(2)));
    let lib_id = r["library"].as_str().unwrap().to_string();
    let (_, lib) = cmd::stylelib::library(&s, &lib_id).unwrap();
    let dotted = lib.style("Dotted").unwrap();
    let mine = doc(&s).graphic_style("Dotted").unwrap();
    assert!(dotted.same_look(&mine.standalone()) && (dotted.opacity, dotted.id) == (0.5, 0));
    let red = doc(&s).swatch("Red").and_then(|w| w.paint.color()).unwrap();
    assert_eq!(mine.appearance.stroke_paint(), Paint::Solid { color: red, swatch: Some("Red".into()), tint: 1.0 });
    assert_eq!(dotted.appearance.stroke_paint(), Paint::solid(red), "unlinked from the swatch");
    assert_eq!(lib.patterns.len(), 1);
    let list = run(&mut s, "graphicStyle.libraries", json!({}));
    assert!(list["libraries"].as_array().unwrap().iter().any(|l| l["id"] == lib_id.as_str() && l["category"] == "loaded"));

    // Into another document: the pattern comes along (with its swatch), once.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": lib_id, "name": "Dotted"}));
    let d = doc(&s);
    assert_eq!(d.pattern("Dots"), lib.patterns.first());
    assert!(d.swatch("Dots").is_some());
    assert_eq!(d.graphic_style("Dotted").unwrap().appearance.fill_paint(), pattern("Dots"));
    // A document whose "Dots" is another pattern gets the library's under a free name.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    add_pattern(&mut s, "Dots", 8.0);
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": lib_id}));
    let d = doc(&s);
    assert_eq!(d.graphic_style("Dotted").unwrap().appearance.fill_paint(), pattern("Dots 2"));
    assert_eq!(d.patterns.len(), 2);
    // A Pucker & Bloat amount past 100% makes a file that earlier apps draw differently.
    for (amount, warned) in [(100, false), (150, true)] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40}));
        run(&mut s, "effect.apply", json!({"effect": "distort.puckerBloat", "params": {"amount": amount}}));
        run(&mut s, "graphicStyle.new", json!({"name": "Puckered"}));
        let r = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Puckered"]}));
        assert_eq!(r["warnings"].is_array(), warned, "{amount}%: {r}");
    }
    assert!(s.execute("graphicStyle.saveLibrary", &json!({"names": ["Nope"]})).is_err());
    assert!(s.execute("graphicStyle.saveLibrary", &json!({"user": true})).is_err(), "no user folder in a headless session");
}

#[test]
fn a_plain_library_gives_its_new_pattern_fresh_ids_and_reuses_it_on_repeat() {
    let mut source = session();
    add_pattern(&mut source, "Dots", 4.0);
    let tile = doc(&source).pattern("Dots").unwrap().art[0].clone();
    let shape = rect(&mut source, 0.0, 0.0, 40.0, 40.0);
    run(&mut source, "paint.setFill", json!({"ids": [shape.0], "swatch": "Dots"}));
    run(&mut source, "graphicStyle.new", json!({"name": "Dotted", "id": shape.0}));
    let saved = run(&mut source, "graphicStyle.saveLibrary", json!({"names": ["Dotted"]}));

    let mut target = session();
    let existing = rect(&mut target, 0.0, 0.0, 30.0, 30.0);
    assert_eq!(existing, tile.id, "the source tile's ID must already belong to a canvas object");
    add_pattern(&mut target, "Dots", 8.0);
    let existing_tile = doc(&target).pattern("Dots").unwrap().art[0].id;
    let loaded = run(&mut target, "graphicStyle.loadLibrary", json!({"data": saved["data"], "name": "dots.vcstyles"}));
    let library = loaded["library"].clone();
    let first = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "apply": true, "ids": [existing.0]}));
    assert_eq!(first["applied"], "Dotted");
    let imported = &doc(&target).pattern("Dots 2").unwrap().art[0];
    assert_ne!(imported.id, existing, "the imported tile must receive a different ID from the canvas object");
    assert_ne!(imported.id, existing_tile);
    assert_eq!(imported.kind, tile.kind);
    assert_eq!(doc(&target).pattern("Dots").unwrap().art[0].id, existing_tile);

    let undo_after_add = undo_len(&target);
    let repeat = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(repeat["existing"], json!(["Dotted"]));
    assert_eq!(repeat["added"], json!([]));
    assert_eq!(undo_len(&target), undo_after_add);
    run(&mut target, "edit.undo", json!({}));
    assert!(doc(&target).graphic_style("Dotted").is_none());
    assert!(doc(&target).pattern("Dots 2").is_none());
    assert_eq!(doc(&target).pattern("Dots").unwrap().art[0].id, existing_tile);
    assert!(doc(&target).node(existing).is_some());
}

/// An object here, or a style or a pattern tile of the library, names a pattern that neither the document nor the
/// library has. A pattern of the library does not come in under that name, so none of them is painted with it. Added
/// again, the style is the one that came in.
#[test]
fn a_library_pattern_takes_no_name_that_art_or_a_style_gives_for_a_missing_one() {
    // Whether a style and whether the pattern's own tile are painted with a missing "Dots 2".
    for (of_style, of_tile, name) in [(false, false, "Dots 2"), (true, false, "Dots 3"), (false, true, "Dots 3")] {
        let mut source = session();
        add_pattern(&mut source, "Dots", 4.0);
        if of_tile {
            source
                .edit("Fill", |d, _| {
                    Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(pattern("Dots 2"));
                    Ok(())
                })
                .unwrap();
        }
        let shape = rect(&mut source, 0.0, 0.0, 40.0, 40.0);
        let mut styles = vec![];
        if of_style {
            styles.push("Lost");
            source
                .edit("Fill", |d, _| {
                    d.node_mut(shape).unwrap().appearance.set_fill(pattern("Dots 2"));
                    Ok(())
                })
                .unwrap();
            run(&mut source, "graphicStyle.new", json!({"name": "Lost", "id": shape.0}));
        }
        styles.push("Dotted");
        run(&mut source, "paint.setFill", json!({"ids": [shape.0], "swatch": "Dots"}));
        run(&mut source, "graphicStyle.new", json!({"name": "Dotted", "id": shape.0}));
        // A library file holds no tile that is painted with a pattern, but a document can be the library.
        let file = if of_tile {
            json!({"dataBase64": run(&mut source, "document.serialize", json!({}))["dataBase64"], "name": "dots.vectorcraft"})
        } else {
            json!({"data": run(&mut source, "graphicStyle.saveLibrary", json!({"names": styles}))["data"], "name": "dots.vcstyles"})
        };

        let mut target = session();
        let ours = rect(&mut target, 0.0, 0.0, 30.0, 30.0);
        target
            .edit("Fill", |d, _| {
                d.node_mut(ours).unwrap().appearance.set_fill(pattern("Dots"));
                Ok(())
            })
            .unwrap();
        let library = run(&mut target, "graphicStyle.loadLibrary", file)["library"].clone();
        let first = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": styles}));
        assert_eq!(first["added"], json!(styles), "{first}");
        let painted = |style: &str| doc(&target).graphic_style(style).unwrap().appearance.fill_paint();
        assert_eq!(painted("Dotted"), pattern(name), "{first}");
        if of_style {
            assert_eq!(painted("Lost"), pattern("Dots 2"), "{first}");
        }
        if of_tile {
            assert_eq!(doc(&target).pattern(name).unwrap().art[0].appearance.fill_paint(), pattern("Dots 2"), "{first}");
        }
        assert_eq!(doc(&target).node(ours).unwrap().appearance.fill_paint(), pattern("Dots"), "{first}");
        let patterns: Vec<&str> = doc(&target).patterns.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(patterns, [name], "{first}");

        let steps = undo_len(&target);
        let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": styles}));
        assert_eq!((&again["existing"], &again["added"]), (&json!(styles), &json!([])), "{first}");
        assert_eq!(undo_len(&target), steps, "{first}");
    }
}

/// The tile of the library's "Dots" is painted with its "Dots 2", and an object here names a missing "Dots". The
/// library's "Dots" gets a number that leaves "Dots 2" to the other pattern, whether or not a style that comes in paints
/// with that one and whichever comes in first, so its tile is not painted with itself.
#[test]
fn a_numbered_library_pattern_takes_no_name_of_another_pattern_of_the_library() {
    let mut source = session();
    add_pattern(&mut source, "Dots", 4.0);
    add_pattern(&mut source, "Dots 2", 6.0);
    source
        .edit("Fill", |d, _| {
            Arc::make_mut(&mut d.patterns[0].art[0]).appearance.set_fill(pattern("Dots 2"));
            Ok(())
        })
        .unwrap();
    let shape = rect(&mut source, 0.0, 0.0, 40.0, 40.0);
    for (style, swatch) in [("Dotted", "Dots"), ("Second", "Dots 2")] {
        run(&mut source, "paint.setFill", json!({"ids": [shape.0], "swatch": swatch}));
        run(&mut source, "graphicStyle.new", json!({"name": style, "id": shape.0}));
    }
    let file = run(&mut source, "document.serialize", json!({}))["dataBase64"].clone();

    for (styles, brought) in [
        (&["Dotted"][..], &["Dots 3", "Dots 2"][..]),
        (&["Dotted", "Second"][..], &["Dots 3", "Dots 2"][..]),
        (&["Second", "Dotted"][..], &["Dots 2", "Dots 3"][..]),
    ] {
        let mut target = session();
        let ours = rect(&mut target, 0.0, 0.0, 30.0, 30.0);
        target
            .edit("Fill", |d, _| {
                d.node_mut(ours).unwrap().appearance.set_fill(pattern("Dots"));
                Ok(())
            })
            .unwrap();
        let loaded = run(&mut target, "graphicStyle.loadLibrary", json!({"dataBase64": file, "name": "dots.vectorcraft"}));
        let library = loaded["library"].clone();
        let first = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": styles}));
        assert_eq!(first["added"], json!(styles), "{first}");
        let patterns: Vec<&str> = doc(&target).patterns.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(patterns, brought, "{first}");
        let painted = |style: &str| doc(&target).graphic_style(style).unwrap().appearance.fill_paint();
        assert_eq!(painted("Dotted"), pattern("Dots 3"), "{first}");
        if styles.contains(&"Second") {
            assert_eq!(painted("Second"), pattern("Dots 2"), "{first}");
        }
        assert_eq!(doc(&target).pattern("Dots 3").unwrap().art[0].appearance.fill_paint(), pattern("Dots 2"), "{first}");

        let steps = undo_len(&target);
        let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": styles}));
        assert_eq!((&again["existing"], &again["added"]), (&json!(styles), &json!([])), "{again}");
        assert_eq!(undo_len(&target), steps, "{again}");
    }
}

/// Patterns of a dot with the given radius. With a third entry, the dot and its opacity mask are painted with the
/// pattern of that name.
fn add_painted_patterns(s: &mut Session, tiles: &[(&str, f64, Option<&str>)]) {
    for &(name, radius, painted) in tiles {
        add_pattern(s, name, radius);
        let Some(painted) = painted else { continue };
        s.edit("Paint", |d, _| {
            let id = d.alloc_id();
            let dot = Arc::make_mut(&mut d.pattern_mut(name).unwrap().art[0]);
            dot.appearance.set_fill(pattern(painted));
            let mut mask = dot.clone();
            mask.id = id;
            dot.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            Ok(())
        })
        .unwrap();
    }
}

/// A document with [`add_painted_patterns`] and a graphic style "Style X" that fills with each pattern "X".
fn painted_patterns_source(tiles: &[(&str, f64, Option<&str>)]) -> Session {
    let mut source = session();
    add_painted_patterns(&mut source, tiles);
    let shape = rect(&mut source, 0.0, 0.0, 40.0, 40.0);
    for (name, ..) in tiles {
        run(&mut source, "paint.setFill", json!({"ids": [shape.0], "swatch": name}));
        run(&mut source, "graphicStyle.new", json!({"name": format!("Style {name}"), "id": shape.0}));
    }
    source
}

/// The library of the styles of `source`, read from its document file and loaded in `target`.
fn load_document_library(target: &mut Session, source: &mut Session) -> Value {
    let file = run(source, "document.serialize", json!({}))["dataBase64"].clone();
    run(target, "graphicStyle.loadLibrary", json!({"dataBase64": file, "name": "tiles.vectorcraft"}))["library"].clone()
}

/// The patterns of the document in panel order, each with the patterns its dot and the mask of the dot are painted with.
fn painted_patterns(s: &Session) -> Vec<(&str, Vec<String>)> {
    let name = |paint: Paint| match paint {
        Paint::Pattern { pattern, .. } => Some(pattern),
        _ => None,
    };
    let painted = |p: &PatternDef| {
        let dot = &p.art[0];
        let mask = dot.extras().mask.as_deref().map(|mask| mask.art.appearance.fill_paint());
        [Some(dot.appearance.fill_paint()), mask].into_iter().flatten().filter_map(name).collect()
    };
    doc(s).patterns.iter().map(|p| (p.name.as_str(), painted(p))).collect()
}

/// The names that [`painted_patterns`] gives when the dot and its mask are painted with the same pattern.
fn twice(name: &str) -> Vec<String> {
    vec![name.to_string(); 2]
}

/// The tile of the library's "A" is painted with its "B", whose tile is painted with "C". An object here names a missing
/// "B", so the library's comes in as "B 2", and the tile of "A" names it so, whichever style comes in first and also when
/// no style that comes in paints with "B". The object keeps its name, and the same styles again add nothing.
#[test]
fn a_library_tile_names_the_patterns_it_is_painted_with_as_the_document_does() {
    let mut source = painted_patterns_source(&[("A", 4.0, Some("B")), ("B", 6.0, Some("C")), ("C", 2.0, None)]);
    for (styles, brought) in
        [(&["Style A"][..], ["A", "B 2", "C"]), (&["Style A", "Style B"][..], ["A", "B 2", "C"]), (&["Style B", "Style A"][..], ["B 2", "C", "A"])]
    {
        let mut target = session();
        let ours = rect(&mut target, 0.0, 0.0, 30.0, 30.0);
        target
            .edit("Fill", |d, _| {
                d.node_mut(ours).unwrap().appearance.set_fill(pattern("B"));
                Ok(())
            })
            .unwrap();
        let library = load_document_library(&mut target, &mut source);
        let steps = undo_len(&target);
        let first = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": styles}));
        assert_eq!(first["added"], json!(styles), "{first}");
        assert_eq!(undo_len(&target), steps + 1, "{first}");
        let painted = painted_patterns(&target);
        assert_eq!(painted.iter().map(|(name, _)| *name).collect::<Vec<_>>(), brought, "{first}");
        for (name, wanted) in [("A", twice("B 2")), ("B 2", twice("C")), ("C", vec![])] {
            assert!(painted.contains(&(name, wanted)), "{name}: {painted:?}");
        }
        assert_eq!(doc(&target).node(ours).unwrap().appearance.fill_paint(), pattern("B"), "{first}");

        let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": styles}));
        assert_eq!((&again["existing"], &again["added"]), (&json!(styles), &json!([])), "{again}");
        assert_eq!(undo_len(&target), steps + 1, "{again}");
        assert_eq!(doc(&target).patterns.len(), brought.len(), "{again}");
    }
}

/// The document has a pattern with the tile of the library's "A". It is used for the library's style when the pattern
/// that its tile is painted with is the library's "B" too, under any name. Otherwise the library's "A" comes in beside
/// it, with the "B" that its tile names, and the document's tile keeps its name.
#[test]
fn a_library_pattern_matches_by_the_patterns_its_tile_is_painted_with() {
    let mut source = painted_patterns_source(&[("A", 4.0, Some("B")), ("B", 6.0, None)]);
    let same = [("A", 4.0, Some("Ink")), ("Ink", 6.0, None)];
    let other = [("A", 4.0, Some("B")), ("B", 2.0, None)];
    let missing = [("A", 4.0, Some("Gone"))];
    for (own, painted, style) in [
        (&same[..], vec![("A", twice("Ink")), ("Ink", vec![])], "A"),
        (&other[..], vec![("A", twice("B")), ("B", vec![]), ("A 2", twice("B 2")), ("B 2", vec![])], "A 2"),
        (&missing[..], vec![("A", twice("Gone")), ("A 2", twice("B")), ("B", vec![])], "A 2"),
    ] {
        let mut target = session();
        add_painted_patterns(&mut target, own);
        let library = load_document_library(&mut target, &mut source);
        let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": ["Style A"]}));
        assert_eq!(added["added"], json!(["Style A"]), "{own:?}");
        assert_eq!(painted_patterns(&target), painted, "{own:?}");
        assert_eq!(doc(&target).graphic_style("Style A").unwrap().appearance.fill_paint(), pattern(style), "{own:?}");

        let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": ["Style A"]}));
        assert_eq!((&again["existing"], &again["added"]), (&json!(["Style A"]), &json!([])), "{own:?}");
        assert_eq!(painted_patterns(&target), painted, "{own:?}");
    }
}

/// A library file whose two tiles are painted with each other can't be drawn, so adding a style that fills with one of
/// them is refused and the document stays as it is.
#[test]
fn library_patterns_painted_with_each_other_are_refused_without_an_edit() {
    let source = painted_patterns_source(&[("A", 4.0, None), ("B", 6.0, None)]);
    let styles = ["Style A".to_string(), "Style B".to_string()];
    let mut lib = vectorcraft_doc::StyleLibrary::from_document(doc(&source), &styles, "Loop".into()).unwrap();
    for (tile, painted) in lib.patterns.iter_mut().zip(["B", "A"]) {
        Arc::make_mut(&mut tile.art[0]).appearance.set_fill(pattern(painted));
    }
    let mut target = session();
    let data = vectorcraft_doc::style_libs::write(&lib);
    let library = run(&mut target, "graphicStyle.loadLibrary", json!({"data": data, "name": "loop.vcstyles"}))["library"].clone();
    let steps = undo_len(&target);
    let refused = target.execute("graphicStyle.addFromLibrary", &json!({"library": library, "names": ["Style A"]}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(undo_len(&target), steps);
    assert!(doc(&target).patterns.is_empty() && doc(&target).graphic_style("Style A").is_none());
}

/// The connector in a library pattern's tile stays attached to a square in a clip group of the tile
/// and to one beside it. The pattern matches the library's wherever each keeps the clipping path.
#[test]
fn a_library_pattern_keeps_its_connector_attached_and_is_reused_on_repeat() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::connector::{Binding, Connector, Port, Route};

    let mut source = session();
    source
        .edit("Pattern", |d, _| {
            let mut square = |x: f64| {
                let look = vectorcraft_doc::Appearance::default_art();
                Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 4.0)), look)
            };
            let (a, b, mut clip) = (square(0.0), square(10.0), square(0.0));
            clip.set_clipping_path(true);
            let line = Route::Straight.path(Point::new(4.0, 2.0), Point::new(10.0, 2.0), Default::default(), Default::default());
            let mut wire = Node::path(d.alloc_id(), line, vectorcraft_doc::Appearance::default_art());
            wire.extras_mut().connector = Some(Connector {
                route: Route::Straight,
                start: Some(Binding { object: a.id, port: Port::Right }),
                end: Some(Binding { object: b.id, port: Port::Left }),
                keep_copied_route: false,
            });
            let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(a), Arc::new(clip)], clip: true });
            d.patterns.push(PatternDef::new("Joints", [clipped, b, wire].into_iter().map(Arc::new).collect()));
            d.swatches.push(Swatch { name: "Joints".into(), paint: pattern("Joints"), global: false, spot: false });
            Ok(())
        })
        .unwrap();
    let shape = rect(&mut source, 0.0, 0.0, 40.0, 40.0);
    run(&mut source, "paint.setFill", json!({"ids": [shape.0], "swatch": "Joints"}));
    run(&mut source, "graphicStyle.new", json!({"name": "Joined", "id": shape.0}));
    let saved = run(&mut source, "graphicStyle.saveLibrary", json!({"names": ["Joined"]}));

    let mut target = session();
    let loaded = run(&mut target, "graphicStyle.loadLibrary", json!({"data": saved["data"], "name": "joints.vcstyles"}));
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": loaded["library"]}));
    assert_eq!(added["added"], json!(["Joined"]));
    let art = &doc(&target).pattern("Joints").unwrap().art;
    let clip = art[0].clipping_path().unwrap().id;
    let square = art[0].children().unwrap().iter().find(|c| c.id != clip).unwrap().id;
    let connector = art[2].extras().connector.expect("a connector");
    assert_eq!([connector.start, connector.end].map(|end| end.map(|end| end.object)), [Some(square), Some(art[1].id)]);

    let repeat = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": loaded["library"]}));
    assert_eq!((&repeat["added"], &repeat["existing"]), (&json!([]), &json!(["Joined"])));
}

#[test]
fn a_plain_library_reuses_the_pattern_named_by_an_existing_style() {
    let mut source = session();
    add_pattern(&mut source, "Dots", 4.0);
    let source_tile = doc(&source).pattern("Dots").unwrap().art[0].id;
    let shape = rect(&mut source, 0.0, 0.0, 40.0, 40.0);
    run(&mut source, "paint.setFill", json!({"ids": [shape.0], "swatch": "Dots"}));
    run(&mut source, "graphicStyle.new", json!({"name": "Dotted", "id": shape.0}));
    let saved = run(&mut source, "graphicStyle.saveLibrary", json!({"names": ["Dotted"]}));

    let mut target = session();
    let shape = rect(&mut target, 0.0, 0.0, 40.0, 40.0);
    add_pattern(&mut target, "Equivalent", 4.0);
    add_pattern(&mut target, "Dots", 4.0);
    let alternate = doc(&target).pattern("Equivalent").unwrap().art[0].id;
    let named = doc(&target).pattern("Dots").unwrap().art[0].id;
    assert_ne!(source_tile, alternate);
    assert_ne!(source_tile, named);
    assert_ne!(alternate, named);
    run(&mut target, "paint.setFill", json!({"ids": [shape.0], "swatch": "Dots"}));
    run(&mut target, "graphicStyle.new", json!({"name": "Dotted", "id": shape.0}));
    let undo_before = undo_len(&target);
    let loaded = run(&mut target, "graphicStyle.loadLibrary", json!({"data": saved["data"], "name": "dots.vcstyles"}));
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": loaded["library"]}));

    assert_eq!(added["existing"], json!(["Dotted"]), "the existing style names the second equivalent tile");
    assert_eq!(added["added"], json!([]));
    assert_eq!(doc(&target).graphic_style("Dotted").unwrap().appearance.fill_paint(), pattern("Dots"));
    assert_eq!(undo_len(&target), undo_before);
    run(&mut target, "edit.undo", json!({}));
    assert!(doc(&target).graphic_style("Dotted").is_none());
}

/// A library whose pattern art has a part that can't be used warns: a loaded one in the reply of the
/// load, and a User Defined one when a style of it is added.
#[test]
fn a_style_library_that_lost_settings_warns() {
    let mut s = session();
    add_pattern(&mut s, "Dots", 4.0);
    let shape = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    run(&mut s, "paint.setFill", json!({"ids": [shape.0], "swatch": "Dots"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Dotted", "id": shape.0}));
    let saved = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Dotted"]}));
    let mut file: Value = serde_json::from_str(saved["data"].as_str().unwrap()).unwrap();
    file["patterns"][0]["art"][0]["mockup"] = json!({});
    let text = file.to_string();
    let note = vectorcraft_doc::lost::Lost { mockups: 1, ..Default::default() }.notes().concat();

    let mut target = session();
    let loaded = run(&mut target, "graphicStyle.loadLibrary", json!({"data": text, "name": "dots.vcstyles"}));
    assert_eq!(loaded["warnings"], json!([note]));

    let dir = std::env::temp_dir().join(format!("vc-stylelib-lost-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Lost.vcstyles"), &text).unwrap();
    target.style_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let add = json!({"library": "user/Lost.vcstyles", "name": "Dotted"});
    let r = run(&mut target, "graphicStyle.addFromLibrary", add.clone());
    assert_eq!((names(&r["added"]), r["warning"].as_str()), (vec!["Dotted"], Some(note.as_str())));
    let r = run(&mut target, "graphicStyle.addFromLibrary", add);
    assert_eq!((names(&r["existing"]), r["warning"].as_str()), (vec!["Dotted"], None));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn user_libraries_and_other_documents_styles() {
    let dir = std::env::temp_dir().join(format!("vc-stylelib-user-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = session();
    s.style_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let r = run(&mut s, "graphicStyle.saveLibrary", json!({"user": true, "name": "My: Looks"}));
    assert_eq!(r["library"], "user/My- Looks.vcstyles");
    let path = r["path"].as_str().unwrap().to_string();
    let list = run(&mut s, "graphicStyle.libraries", json!({}));
    let user: Vec<&Value> = list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "user").collect();
    assert_eq!(user.len(), 1);
    assert_eq!((user[0]["name"].as_str(), user[0]["count"].as_u64()), (Some("My: Looks"), Some(doc(&s).graphic_styles.len() as u64)));
    assert_eq!(list["userFolder"].as_str(), Some(dir.to_string_lossy().as_ref()));
    // Opening a file of the user folder gives its User Defined library, and so does a file with the
    // same bytes in another folder.
    assert_eq!(run(&mut s, "graphicStyle.loadLibrary", json!({ "path": path }))["library"], "user/My- Looks.vcstyles");
    let elsewhere = dir.with_file_name(format!("vc-stylelib-elsewhere-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let copy = elsewhere.join("Looks.vcstyles");
    std::fs::copy(&path, &copy).unwrap();
    assert_eq!(run(&mut s, "graphicStyle.loadLibrary", json!({ "path": copy.to_string_lossy() }))["library"], "user/My- Looks.vcstyles");
    let _ = std::fs::remove_dir_all(elsewhere);
    let _ = std::fs::remove_dir_all(dir);

    // Another document's graphic styles load as a library.
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    run(&mut s, "graphicStyle.new", json!({"name": "Poster Look", "id": id.0}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let r = run(&mut s, "graphicStyle.loadLibrary", json!({"dataBase64": b64, "name": "Poster.vectorcraft"}));
    assert_eq!(r["name"], "Poster");
    let (_, lib) = cmd::stylelib::library(&s, r["library"].as_str().unwrap()).unwrap();
    assert!(lib.style("Poster Look").is_some_and(|g: &GraphicStyle| g.id == 0));
    assert!(s.execute("graphicStyle.loadLibrary", &json!({"data": "hello", "name": "x.txt"})).is_err());
}

#[test]
fn every_builtin_style_paints_visibly_on_a_rectangle() {
    let mut s = session();
    let mut renderer = vectorcraft_render::Renderer::new();
    for b in vectorcraft_doc::style_libs::STYLE_LIBRARIES {
        let (_, lib) = cmd::stylelib::library(&s, b.id).unwrap();
        for g in &lib.styles {
            run(&mut s, "file.new", json!({"width": 100, "height": 100}));
            // Art under the rectangle: a blend mode shows only against art, not the bare page.
            let under = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
            run(&mut s, "paint.setFill", json!({"color": "#336699", "ids": [under.0]}));
            run(&mut s, "paint.setStroke", json!({"none": true, "ids": [under.0]}));
            let id = rect(&mut s, 25.0, 30.0, 50.0, 40.0);
            run(&mut s, "graphicStyle.addFromLibrary", json!({"library": b.id, "name": g.name, "apply": true}));
            assert_eq!(doc(&s).node(id).unwrap().extras().graphic_style, doc(&s).graphic_style(&g.name).map(|x| x.id), "{}", g.name);
            let img = renderer.render_region(doc(&s), Rect::new(0.0, 0.0, 100.0, 100.0), 0.5, true);
            let bare = img.pixel(0, 0);
            let painted = (0..img.height).flat_map(|y| (0..img.width).map(move |x| (x, y))).filter(|&(x, y)| img.pixel(x, y) != bare).count();
            assert!(painted > 40, "{} / {} paints {painted} pixels", b.id, g.name);
        }
    }
}

#[test]
fn neon_and_glow_library_adds_and_applies_multi_stroke_styles() {
    let mut s = session();
    let list = run(&mut s, "graphicStyle.libraries", json!({}));
    let libs = list["libraries"].as_array().unwrap();
    let at = libs.iter().position(|l| l["id"] == "neon-glow").expect("neon-glow listed");
    assert_eq!(libs[at]["name"], "Neon & Glow");
    assert_eq!(libs[at]["count"], 6);

    let (_, lib) = cmd::stylelib::library(&s, "neon-glow").unwrap();
    assert_eq!(lib.len(), 6);

    let want = [
        ("Cyan Neon", 2, "stylize.dropShadow"),
        ("Magenta Laser", 2, "stylize.outerGlow"),
        ("Amber Tube", 2, "stylize.outerGlow"),
        ("Electric Lime", 2, "stylize.outerGlow"),
        ("Pulse Violet", 2, "stylize.innerGlow"),
        ("Cobalt Phosphor", 2, "blur.gaussian"),
    ];

    for (i, (name, stroke_count, first_effect)) in want.iter().enumerate() {
        let id = rect(&mut s, 10.0 + 30.0 * i as f64, 15.0, 25.0, 25.0);
        let before_undo = undo_len(&s);
        let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "neon-glow", "name": name, "apply": true, "ids": [id.0]}));
        assert_eq!((names(&r["added"]), r["applied"].as_str()), (vec![*name], Some(*name)));
        assert_eq!(undo_len(&s), before_undo + 1, "{name}");

        let node = doc(&s).node(id).unwrap();
        let strokes = node.appearance.items.iter().filter(|it| matches!(it, vectorcraft_doc::AppearanceItem::Stroke(_))).count();
        assert_eq!(strokes, *stroke_count, "{name}");
        assert_eq!(node.appearance.effects[0].id, *first_effect, "{name}");
    }

    // Adding existing style dedupes and creates no new undo step.
    let before = (undo_len(&s), doc(&s).graphic_styles.len());
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "neon-glow", "name": "Cyan Neon"}));
    assert_eq!((names(&r["added"]), names(&r["existing"])), (vec![], vec!["Cyan Neon"]));
    assert_eq!((undo_len(&s), doc(&s).graphic_styles.len()), before);

    // Round-trip through serialize / open
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    run(&mut s, "document.open", json!({"name": "neon.vectorcraft", "dataBase64": b64}));
    for (name, _, _) in want {
        let d = doc(&s);
        let st = d.graphic_style(name).unwrap();
        assert!(st.same_look(lib.style(name).unwrap()), "{name}");
    }
}
