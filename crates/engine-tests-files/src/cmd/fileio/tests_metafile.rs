//! EMF and WMF through the commands: export of one artboard or each, raster effects as images,
//! open, place, paste, and the format lists.

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_testkit::fixtures::{art_nodes, top_level_ids};
use vectorcraft_testkit::raster::render_artboard;

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_metafile.rs");

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// The EMF's record types.
pub(super) fn emf_kinds(b: &[u8]) -> Vec<u32> {
    let mut out = vec![];
    let mut at = 0;
    while at + 8 <= b.len() {
        out.push(u32_at(b, at));
        at += u32_at(b, at + 4) as usize;
    }
    out
}

#[test]
fn export_writes_an_emf_or_wmf_of_one_artboard() {
    let mut s = two_boards();
    let r = s.execute("document.export", &json!({"format": "emf"})).unwrap();
    assert_eq!(r["format"], "emf");
    let emf = b64(&r);
    assert_eq!(vectorcraft_metafile::sniff(&emf), Some(vectorcraft_metafile::Kind::Emf));
    // The first artboard's frame in 0.01 mm.
    let side = (100.0 * 2540.0 / 72.0f64).round() as i32;
    assert_eq!([i32_at(&emf, 24), i32_at(&emf, 28), i32_at(&emf, 32), i32_at(&emf, 36)], [0, 0, side, side]);
    assert_eq!(emf_kinds(&emf).iter().filter(|k| **k == 62).count(), 1, "one rectangle on it");
    // The second artboard alone; serialize gives the same bytes.
    let second = b64(&s.execute("document.export", &json!({"format": "emf", "artboard": 1})).unwrap());
    assert_eq!(emf_kinds(&second).iter().filter(|k| **k == 62).count(), 1);
    assert_eq!(b64(&s.execute("document.serialize", &json!({"format": "emf"})).unwrap()), emf);
    let wmf = b64(&s.execute("document.export", &json!({"format": "wmf"})).unwrap());
    assert_eq!(vectorcraft_metafile::sniff(&wmf), Some(vectorcraft_metafile::Kind::Wmf));
    assert_eq!(writable_format(None, Some("x/pic.wmf")).unwrap().id, "wmf");
    assert_eq!(writable_format(Some("EMF"), None).unwrap().id, "emf");
    // One file holds one artboard.
    assert!(s.execute("document.export", &json!({"format": "emf", "artboards": [0, 1]})).is_err());
}

#[test]
fn use_artboards_writes_one_picture_each_or_the_art() {
    let mut s = two_boards();
    let r = s.execute("document.export", &json!({"format": "wmf", "useArtboards": true})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files[0]["name"].as_str().unwrap().ends_with("-Artboard-1.wmf"), "{files:?}");
    // Without artboards: the bounds of the art (both rectangles).
    let r = s.execute("document.export", &json!({"format": "emf", "useArtboards": false})).unwrap();
    let emf = b64(&r);
    let width_pt = f64::from(i32_at(&emf, 32)) / 2540.0 * 72.0;
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    assert!((width_pt - (second + 30.0)).abs() < 0.05, "{width_pt}");
}

#[test]
fn raster_effects_are_written_as_images() {
    let mut s = session(200.0, 200.0, 1);
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 60, "height": 60})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let r = s.execute("document.export", &json!({"format": "emf"})).unwrap();
    assert!(r["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("raster effects")), "{r}");
    let kinds = emf_kinds(&b64(&r));
    assert!(kinds.contains(&114), "the shadow is an image with transparency");
}

/// Metafiles hold no opacity masks, so a raster effect of a CMYK document is an image with its own
/// transparency there, as in an RGB one.
#[test]
fn raster_effects_of_a_cmyk_document_keep_their_transparency() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 60, "height": 60})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let r = s.execute("document.export", &json!({"format": "emf"})).unwrap();
    assert!(!r["warnings"].to_string().contains("opacity masks"), "{r}");
    assert!(emf_kinds(&b64(&r)).contains(&114), "the shadow is an image with transparency");
}

/// Metafiles hold no blending modes either, so a raster effect of art in a spot ink and process colors is
/// one image of both there, not an image of the ink over one of the process colors.
#[test]
fn raster_effects_of_art_in_a_spot_ink_are_one_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 60, "height": 60})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 50, "ids": [id]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00", "ids": [id]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.feather", "params": {"radius": 5}, "ids": [id]})).unwrap();
    let r = s.execute("document.export", &json!({"format": "emf"})).unwrap();
    assert!(!r["warnings"].to_string().contains("blending modes"), "{r}");
    let images = emf_kinds(&b64(&r)).into_iter().filter(|kind| *kind == 114).count();
    assert_eq!(images, 1, "images with transparency");
}

/// A 300 pt document with one object in #6c5124 and a fill over that, or a stroke for "stroke", which has
/// `settings` of `appearance.setItem` and effect `id` with `params`. "framed" is type with a painted frame, and "on a
/// path" is type with a painted path. In "group" the fill is one of a group around a rectangle. "whole group" is the
/// same with the effect on the group.
fn mixed(mode: &str, kind: &str, settings: &Value, (id, params): (&str, &Value)) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300, "colorMode": mode})).unwrap();
    let (command, art) = match kind {
        "type" => ("text.create", json!({"x": 40, "y": 180, "text": "I", "size": 200, "font": "Source Sans 3"})),
        "framed" => {
            ("text.create", json!({"x": 10, "y": 10, "text": "I", "size": 200, "font": "Source Sans 3", "area": {"width": 260, "height": 280}}))
        }
        "on a path" => {
            let line = s.execute("shape.line", &json!({"x1": 40, "y1": 180, "x2": 260, "y2": 180})).unwrap()["id"].clone();
            ("text.createInPath", json!({"path": line, "mode": "onPath", "text": "I", "size": 200, "font": "Source Sans 3"}))
        }
        _ => ("shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 120})),
    };
    let mut made = NodeId(s.execute(command, &art).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#6c5124"})).unwrap();
    let grouped = ["group", "whole group"].contains(&kind);
    if kind == "path" || grouped {
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    }
    if grouped {
        made = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    }
    if kind != "stroke" {
        s.execute("appearance.addFill", &json!({})).unwrap();
    }
    let at = s.doc().unwrap().doc.node(made).unwrap().appearance.items.len() - 1;
    let mut settings = settings.clone();
    settings["index"] = json!(at);
    s.execute("appearance.setItem", &settings).unwrap();
    let item = if kind == "whole group" { Value::Null } else { json!(at) };
    s.execute("effect.apply", &json!({"effect": id, "item": item, "params": params})).unwrap();
    for (framed, command) in [("framed", "paint.setFill"), ("on a path", "paint.setStroke")] {
        if kind == framed {
            s.execute(command, &json!({"ids": [made.0], "typePaths": true, "color": "#ffe680"})).unwrap();
        }
    }
    s
}

/// The document of `s` as its `format` file shows it when it is opened again.
fn opened_again(s: &mut Session, format: &str) -> Document {
    opened_file(format, &s.execute("document.export", &json!({"format": format})).unwrap()["dataBase64"])
}

/// The document that a `format` file with the bytes `data`, in Base64, opens as.
fn opened_file(format: &str, data: &Value) -> Document {
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": format!("art.{format}"), "dataBase64": data})).unwrap();
    opened.doc().unwrap().doc.as_ref().clone()
}

/// Metafiles hold no blend modes, and only the images and gradients of an EMF hold opacity. An object whose own
/// fills and strokes mix is one image there and has the colors of the canvas.
#[test]
fn fills_that_mix_have_the_colors_of_the_canvas_in_a_metafile() {
    let (feather, blur, shadow) = ("stylize.feather", "blur.gaussian", "stylize.dropShadow");
    let blue = "#2060d0";
    let (multiply, sixty) = (json!({"color": blue, "blend": "multiply"}), json!({"color": blue, "opacity": 60}));
    let stops = json!([{"offset": 0, "color": blue}, {"offset": 1, "color": blue}]);
    let faded = |kind: &str| json!({"gradient": {"kind": kind, "stops": stops}, "opacity": 60});
    let (gradient, contour, stroke) = (faded("linear"), faded("contour"), json!({"color": blue, "weight": 12}));
    let mut contour_stroke = contour.clone();
    contour_stroke["weight"] = json!(12);
    let (usual, red) = (json!({}), json!({"color": "#ff0000", "mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 100}));
    // The last column is the color where the fill or its shadow lies over #6c5124. A shadow is as opaque as its fill.
    for (kind, settings, effect, params, want) in [
        ("type", &multiply, feather, &usual, [14, 30, 29]),
        ("type", &multiply, shadow, &red, [14, 0, 0]),
        ("type", &sixty, shadow, &red, [62, 71, 131]),
        ("framed", &multiply, feather, &usual, [14, 30, 29]),
        ("framed", &sixty, shadow, &red, [62, 71, 131]),
        ("path", &multiply, feather, &usual, [14, 30, 29]),
        ("path", &multiply, blur, &usual, [14, 30, 29]),
        ("path", &multiply, shadow, &usual, [3, 8, 7]),
        ("path", &sixty, feather, &usual, [62, 90, 139]),
        ("path", &sixty, shadow, &usual, [43, 75, 133]),
        ("path", &gradient, shadow, &red, [62, 71, 131]),
        ("path", &contour, shadow, &red, [62, 71, 131]),
        ("stroke", &contour_stroke, shadow, &red, [62, 71, 131]),
        ("stroke", &stroke, shadow, &red, [108, 0, 0]),
        ("stroke", &stroke, shadow, &usual, [108, 81, 36]),
        ("group", &multiply, feather, &usual, [14, 30, 29]),
        ("group", &multiply, shadow, &red, [14, 0, 0]),
        ("group", &sixty, feather, &usual, [62, 90, 139]),
        ("whole group", &multiply, shadow, &usual, [14, 30, 29]),
    ] {
        let mut s = mixed("rgb", kind, settings, (effect, params));
        check_mixed_color(&mut s, &["wmf", "emf", "pict"], want, &format!("{kind} {settings} {effect} {params}"));
    }
}

/// The canvas of `s` shows `want`, and its files in `formats` show it on about as many pixels.
fn check_mixed_color(s: &mut Session, formats: &[&str], want: [u8; 3], case: &str) {
    let near = |p: [u8; 4]| want.iter().zip(p).all(|(w, c)| c.abs_diff(*w) <= 8);
    let canvas = render_artboard(&s.doc().unwrap().doc).count(near);
    assert!(canvas > 400, "{case}: {canvas}");
    for format in formats {
        // The pixels at the edges of an image mix.
        let file = render_artboard(&opened_again(s, format)).count(near);
        assert!(file * 4 > canvas * 3, "{case} {format}: {file} of {canvas} pixels");
    }
}

/// The EMF that Copy offers has the colors of the canvas for a group whose fill multiplies, when the fill or the group
/// has a raster effect.
#[test]
fn a_copied_group_whose_fill_mixes_has_the_colors_of_the_canvas_in_its_emf() {
    let multiply = json!({"color": "#2060d0", "blend": "multiply"});
    for (kind, effect) in [("group", "stylize.feather"), ("whole group", "stylize.dropShadow")] {
        let mut s = mixed("rgb", kind, &multiply, (effect, &json!({})));
        s.execute("edit.copy", &json!({})).unwrap();
        let copied = s.clipboard.emf().unwrap().expect("a metafile");
        let file = opened_file("emf", &json!(vectorcraft_format::base64_encode(&copied.bytes)));
        let near = |p: [u8; 4]| [14u8, 30, 29].iter().zip(p).all(|(w, c)| c.abs_diff(*w) <= 8);
        let [canvas, file] = [s.doc().unwrap().doc.as_ref(), &file].map(|d| render_artboard(d).count(near));
        // The pixels at the edges of an image mix.
        assert!(canvas > 400 && file * 4 > canvas * 3, "{kind}: {file} of {canvas} pixels");
    }
}

/// Type with a painted frame or path has the colors of the canvas in a metafile when a fill of it multiplies and has a
/// Feather, also when an effect that is not a raster effect changes all of the type, and when it is in a clip group, a
/// symbol or a pattern tile.
#[test]
fn framed_type_with_a_geometry_effect_has_the_colors_of_the_canvas_in_a_metafile() {
    let multiply = json!({"color": "#2060d0", "blend": "multiply"});
    let moved = ("distort.transform", json!({"moveH": 5}));
    let offset = ("path.offsetPath", json!({"offset": 3}));
    for (kind, (effect, params), place) in [
        ("framed", &moved, "page"),
        ("framed", &offset, "page"),
        ("on a path", &moved, "page"),
        ("framed", &moved, "clip group"),
        ("framed", &moved, "symbol"),
        ("framed", &moved, "pattern"),
    ] {
        let mut s = mixed("rgb", kind, &multiply, ("stylize.feather", &json!({})));
        let id = art_nodes(&s.doc().unwrap().doc)[0].id.0;
        s.execute("effect.apply", &json!({"ids": [id], "effect": effect, "item": null, "params": params})).unwrap();
        let page = json!({"x": 0, "y": 0, "width": 300, "height": 300});
        match place {
            "clip group" => {
                s.execute("shape.rectangle", &page).unwrap();
                s.execute("select.all", &json!({})).unwrap();
                s.execute("object.clippingMask.make", &json!({})).unwrap();
            }
            "symbol" => {
                s.execute("symbol.new", &json!({"name": "Framed", "ids": [id]})).unwrap();
            }
            "pattern" => {
                s.execute("object.pattern.make", &json!({"name": "Framed", "ids": [id], "edit": false})).unwrap();
                s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
                let filled = s.execute("shape.rectangle", &page).unwrap()["id"].clone();
                s.execute("paint.setFill", &json!({"ids": [filled], "swatch": "Framed"})).unwrap();
            }
            _ => {}
        }
        // A WMF or PICT holds no pattern tiles: it has one color for the pattern.
        let formats: &[&str] = if place == "pattern" { &["emf"] } else { &["wmf", "emf", "pict"] };
        check_mixed_color(&mut s, formats, [14, 30, 29], &format!("{kind} {effect} {place}"));
    }
}

/// An instance that gives the framed type of its symbol another color, or has an effect that inverts its colors, shows
/// these colors under the multiplied fill of the type in a metafile: alone, in a Repeat, and in a Repeat in another
/// symbol.
#[test]
fn a_changed_instance_in_a_repeat_has_its_own_colors_in_a_metafile() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{SymbolOverride, symbol_overrides::part};

    let multiply = json!({"color": "#2060d0", "blend": "multiply"});
    let (grid, mirror) = (Some("object.repeat.grid"), Some("object.repeat.mirror"));
    for (inverted, repeat, nested) in [
        (false, None, false),
        (false, grid, false),
        (false, mirror, false),
        (false, grid, true),
        (true, None, false),
        (true, grid, false),
        (true, grid, true),
    ] {
        let mut s = mixed("rgb", "framed", &multiply, ("stylize.feather", &json!({})));
        let id = art_nodes(&s.doc().unwrap().doc)[0].id.0;
        let made = s.execute("symbol.new", &json!({"name": "Framed", "ids": [id], "type": "dynamic"})).unwrap();
        let instance = made["id"].as_u64().unwrap();
        if inverted {
            s.execute("effect.apply", &json!({"ids": [instance], "effect": "addon.color.invert", "item": null, "params": {}})).unwrap();
        } else {
            let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
            let art = doc.symbols.iter().find(|symbol| symbol.name == "Framed").unwrap().art.clone();
            let path = if part(&art, &[0]).is_some() { vec![0] } else { vec![] };
            assert!(matches!(part(&art, &path).unwrap().kind, NodeKind::Text(_)));
            let fill = Some(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
            doc.node_mut(NodeId(instance)).unwrap().extras_mut().symbol_overrides = vec![SymbolOverride { path, fill, ..Default::default() }];
        }
        if let Some(command) = repeat {
            let params = if repeat == grid { json!({"ids": [instance], "rows": 1, "cols": 2}) } else { json!({"ids": [instance]}) };
            s.execute(command, &params).unwrap();
        }
        if nested {
            let repeated = top_level_ids(&s.doc().unwrap().doc)[0].0;
            s.execute("symbol.new", &json!({"name": "Around", "ids": [repeated]})).unwrap();
        }
        // The blue fill multiplies with yellow, or the inverted fill with the inverted brown.
        let want = if inverted { [129, 108, 40] } else { [32, 96, 0] };
        check_mixed_color(&mut s, &["wmf", "emf", "pict"], want, &format!("inverted {inverted}, {repeat:?}, in another symbol {nested}"));
    }
}

/// A group whose fill multiplies over its members has no image in a metafile when neither has a raster effect, and when
/// the image cannot be made. The export warns about the blend mode.
#[test]
fn a_group_without_an_image_stays_paths_in_a_metafile() {
    use vectorcraft_render::effects::render_allowance::{Allowance, with_allowance};

    let multiply = json!({"color": "#2060d0", "blend": "multiply"});
    for refused in [false, true] {
        let mut s = mixed("rgb", "group", &multiply, ("stylize.feather", &json!({})));
        if !refused {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        for format in ["wmf", "emf", "pict"] {
            let allowance = Allowance { images: u32::MAX, pixels: u64::MAX, refused };
            let exported = with_allowance(allowance, || s.execute("document.export", &json!({"format": format})).unwrap()).0;
            assert!(exported["warnings"].to_string().contains("blending modes"), "{format}, refused {refused}: {exported}");
            let d = opened_file(format, &exported["dataBase64"]);
            let count = |kind: fn(&NodeKind) -> bool| art_nodes(&d).iter().filter(|n| kind(&n.kind) && !n.is_clipping_path()).count();
            let found = [count(|k| matches!(k, NodeKind::Path { .. })), count(|k| matches!(k, NodeKind::Image(_)))];
            assert_eq!(found, [2, 0], "paths and images, {format}, refused {refused}");
        }
    }
}

/// A black shadow has one color over art with its blend mode and without it, also in black ink. The shadow of a fill
/// that hides the rest of the object shows on none of that, whatever its color. A fill at 0% opacity, on top in each
/// of these objects, paints nothing.
#[test]
fn fills_that_do_not_mix_stay_paths_in_a_metafile() {
    let (fill, stroke) = (json!({"color": "#2060d0"}), json!({"color": "#2060d0", "weight": 12}));
    let (black, red) = (json!({}), json!({"color": "#ff0000", "mode": "multiply"}));
    let (all, emf) = (["wmf", "emf", "pict"], ["emf"]);
    for (kind, settings, params, formats) in
        [("path", &fill, &black, &all[..]), ("path", &fill, &red, &all[..]), ("stroke", &stroke, &black, &emf[..])]
    {
        for mode in ["rgb", "cmyk"] {
            let mut s = mixed(mode, kind, settings, ("stylize.dropShadow", params));
            s.execute("appearance.addFill", &json!({})).unwrap();
            s.execute("appearance.setItem", &json!({"index": if kind == "stroke" { 2 } else { 3 }, "opacity": 0})).unwrap();
            for format in formats {
                let d = opened_again(&mut s, format);
                let paths = art_nodes(&d).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. }) && !n.is_clipping_path()).count();
                assert_eq!(paths, 2, "{kind} {params} {mode} {format}");
            }
        }
    }
}

#[test]
fn cropped_pdf_and_emf_keep_overlapping_opaque_raster_padding() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    for (x, trim, expected) in [(110, false, true), (110, true, true), (700, true, false)] {
        let mut s = session(100.0, 100.0, 1);
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 30, "width": 12, "height": 12})).unwrap()["id"].clone();
        s.execute("effect.apply", &json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}, "ids": [id]})).unwrap();
        s.execute("document.rasterEffectsSettings", &json!({"resolution": 72, "background": "white", "clippingMask": false, "addAround": 20}))
            .unwrap();
        with_trim_inner_lobes(trim, || {
            let pdf = b64(&s.execute("document.serialize", &json!({"format": "pdf", "artboard": 0, "preserveEditing": false})).unwrap());
            let emf = b64(&s.execute("document.serialize", &json!({"format": "emf", "artboard": 0})).unwrap());
            let pdf_has_image = String::from_utf8_lossy(&pdf).contains("/Subtype/Image");
            let emf_has_image = emf_kinds(&emf).iter().any(|k| matches!(k, 81 | 114));
            assert_eq!((pdf_has_image, emf_has_image), (expected, expected), "PDF and EMF, source x={x}, trim={trim}");
        });
    }
}

/// Two placed images whose pixel data can't be decoded are left out of an EMF or WMF, and
/// `warnings` holds the note raster exports give, once, without naming either image's key.
#[test]
fn images_that_cant_be_decoded_give_the_raster_note_once() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(200.0, 100.0, 1);
    crate::tests_menucmds::place_undecodable_png(&mut s);
    crate::tests_menucmds::place_undecodable_png_sized(&mut s, 32, 16);
    let keys: Vec<String> = s.doc().unwrap().doc.images.keys().cloned().collect();
    assert_eq!(keys.len(), 2);
    for format in ["emf", "wmf"] {
        let r = s.execute("document.export", &json!({"format": format})).unwrap();
        let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(w.iter().filter(|w| **w == NOTE).count(), 1, "{format}: {w:?}");
        assert!(!w.iter().any(|w| keys.iter().any(|k| w.contains(k.as_str()))), "{format}: {w:?}");
    }
}

/// Raster effects are images in an EMF, WMF or PICT, made for every artboard. One that lacks a
/// damaged image gives the note raster exports give, once, also beside another damaged image, and
/// only in a picture that shows it.
#[test]
fn metafiles_note_an_image_missing_from_a_raster_effect() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(100.0, 100.0, 2);
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 28, 14);
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    super::tests_pdf::image_in_effect(&mut s, cut, (boards[1].x0 + 20.0, boards[1].y0 + 20.0), &blur);
    let notes = |s: &mut Session, format: &str, pick: &Value| {
        let mut p = pick.clone();
        p["format"] = json!(format);
        let r = s.execute("document.export", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        r["warnings"].as_array().unwrap().iter().filter(|w| *w == NOTE).count()
    };
    for format in ["emf", "wmf", "pict"] {
        for (pick, count) in [(json!({"artboard": 0}), 0), (json!({"artboard": 1}), 1), (json!({"useArtboards": true}), 1)] {
            assert_eq!(notes(&mut s, format, &pick), count, "{format} {pick}");
        }
    }
    // The writer misses this one itself.
    let plain = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 36, 9);
    let at = s.doc().unwrap().doc.node(plain).and_then(|n| n.geometric_bounds()).unwrap();
    let (dx, dy) = (boards[1].x0 + 55.0 - at.x0, boards[1].y0 + 70.0 - at.y0);
    s.execute("object.move", &json!({"ids": [plain.0], "dx": dx, "dy": dy})).unwrap();
    for format in ["emf", "wmf", "pict"] {
        assert_eq!(notes(&mut s, format, &json!({"artboard": 1})), 1, "{format} with a second damaged image");
    }
}

/// An image that a raster effect draws and whose pixels the document doesn't hold gives an EMF, WMF
/// or PICT the note once, only in a picture that shows it.
#[test]
fn metafiles_note_an_image_without_pixels_in_a_raster_effect() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(100.0, 100.0, 2);
    let board = s.doc().unwrap().doc.artboards[1].rect;
    let missing = crate::tests_menucmds::place_png_sized(&mut s, 28, 14);
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    super::tests_pdf::image_in_effect(&mut s, missing, (board.x0 + 20.0, board.y0 + 20.0), &blur);
    let notes = |s: &mut Session, format: &str, artboard: usize| {
        let p = json!({"format": format, "artboard": artboard});
        let r = s.execute("document.export", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        r["warnings"].as_array().unwrap().iter().filter(|w| *w == NOTE).count()
    };
    for format in ["emf", "wmf", "pict"] {
        assert_eq!(notes(&mut s, format, 1), 0, "{format} with the pixels");
    }
    crate::tests_menucmds::drop_pixels(&mut s, missing);
    for format in ["emf", "wmf", "pict"] {
        for (artboard, count) in [(0, 0), (1, 1)] {
            assert_eq!(notes(&mut s, format, artboard), count, "{format} of artboard {artboard} without the pixels");
        }
    }
}

/// An EMF, WMF or PICT holds no opacity masks, so an image missing from the art of one gives only
/// the warning about the mask.
#[test]
fn metafiles_skip_the_missing_image_note_for_an_omitted_mask() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(100.0, 100.0, 1);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap()["id"].clone();
    let missing = crate::tests_menucmds::place_png_sized(&mut s, 28, 14);
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    let mask = super::tests_pdf::image_in_effect(&mut s, missing, (20.0, 20.0), &blur);
    crate::tests_menucmds::drop_pixels(&mut s, missing);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();

    for format in ["emf", "wmf", "pict"] {
        let r = s.execute("document.export", &json!({"format": format})).unwrap();
        let warnings = r["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w == "opacity masks are left out"), "{format}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w == NOTE), "{format}: {warnings:?}");
    }
}

#[test]
fn metafiles_open_and_place() {
    let mut s = two_boards();
    let emf = b64(&s.execute("document.export", &json!({"format": "emf"})).unwrap());
    let wmf = b64(&s.execute("document.export", &json!({"format": "wmf"})).unwrap());
    for (name, bytes) in [("pic.emf", &emf), ("pic.wmf", &wmf)] {
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        assert_eq!(r["format"], &name[4..]);
        assert_eq!(r["warnings"], json!([]));
        let st = s.doc().unwrap();
        let ab = st.doc.artboards[0].rect;
        assert!((ab.width() - 100.0).abs() < 0.05 && (ab.height() - 100.0).abs() < 0.05, "{ab:?}");
        let fill = st.doc.layers[0].children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Path { .. })).unwrap().clone();
        let b = fill.geometric_bounds().unwrap();
        assert!((b.x0 - 10.0).abs() < 0.05 && (b.width() - 30.0).abs() < 0.05, "{b:?}");
        // Save can't write the file back: the document has no path.
        assert!(s.doc().unwrap().path.is_none());
    }
    // Placed: one group clipped to the picture's frame, named after the file.
    let mut s = session(300.0, 300.0, 1);
    let r = s.execute("file.place", &json!({"name": "pic.emf", "dataBase64": vectorcraft_format::base64_encode(&emf), "at": [150, 150]})).unwrap();
    assert_eq!(r["format"], "emf");
    assert!((r["width"].as_f64().unwrap() - 100.0).abs() < 0.05);
    let st = s.doc().unwrap();
    let placed = st.doc.layers[0].children().unwrap().last().unwrap().clone();
    assert_eq!(placed.name.as_deref(), Some("pic.emf"));
    assert!(matches!(placed.kind, NodeKind::Group { clip: true, .. }));
    let ext = crate::cmd::fileio::PLACE_EXTS;
    assert!(ext.contains(&"emf") && ext.contains(&"wmf") && OPEN_EXTS.contains(&"emf") && OPEN_EXTS.contains(&"wmf"));
}

#[test]
fn formats_list_emf_and_wmf() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    for k in ["readable", "writable"] {
        let ids: Vec<&str> = r[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(ids.contains(&"emf") && ids.contains(&"wmf"), "{k}: {ids:?}");
    }
    let emf = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "emf").unwrap();
    assert_eq!(emf["mime"], "image/emf");
    assert!(emf["options"]["useArtboards"].is_object());
    assert!(open_filters().any(|(label, ext)| label == "EMF" && ext == ["emf"]));
    assert!(place_filters().any(|(label, ext)| label == "WMF" && ext == ["wmf"]));
}

#[test]
fn a_pasted_metafile_becomes_objects() {
    let mut src = two_boards();
    let emf = b64(&src.execute("document.export", &json!({"format": "emf"})).unwrap());
    let mut s = session(300.0, 300.0, 1);
    let r = s.execute("clipboard.importEmf", &json!({"dataBase64": vectorcraft_format::base64_encode(&emf), "center": [150, 150]})).unwrap();
    assert_eq!(r["count"], 1);
    s.execute("edit.paste", &json!({"center": [150, 150]})).unwrap();
    let pasted = s.doc().unwrap().doc.layers[0].children().unwrap().clone();
    assert_eq!(pasted.len(), 1);
    let b = pasted[0].geometric_bounds().unwrap();
    assert!((b.center().x - 150.0).abs() < 0.05 && (b.width() - 30.0).abs() < 0.05, "{b:?}");
    assert!(s.execute("clipboard.importEmf", &json!({"dataBase64": vectorcraft_format::base64_encode(b"%PDF-1.7")})).is_err());
}
