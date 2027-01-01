//! SVG Options through the engine: every option changes the output, artboards write one file
//! each, junk is rejected, and Save writes SVG with remembered options.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_svg.rs");

/// An SVG that keeps type as text names missing fonts of type it holds as outlines or pixels,
/// including alongside live type in the same font or within the same object.
#[test]
fn an_svg_names_the_missing_fonts_of_the_type_it_outlines() {
    const FONT: &str = "No Such Svg Family";
    const MIX: &str = "Svg Outlined Mix";
    const LIVE: &str = "No Such Svg Live Run Family";
    let warned = |outlined: &str, live: bool, params: Value| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let mut create = |p: Value| s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
        if live {
            create(json!({"x": 40, "y": 60, "text": "Ab", "size": 40, "font": FONT}));
        }
        let vertical = json!({"x": 200, "y": 60, "text": "Ab", "size": 40, "font": FONT, "vertical": true});
        match outlined {
            "none" => {}
            "vertical" => {
                create(vertical);
            }
            "symbol" | "effect in a symbol" => {
                let id = create(if outlined == "symbol" { vertical } else { json!({"x": 40, "y": 200, "text": "Ab", "size": 40, "font": FONT}) });
                if outlined != "symbol" {
                    s.execute("effect.apply", &json!({"id": id, "effect": "warp.arc"})).unwrap();
                }
                s.execute("symbol.new", &json!({"name": "Sign", "ids": [id]})).unwrap();
            }
            "effect" | "raster effect" | "raster shadow" => {
                let id = create(json!({"x": 40, "y": 200, "text": "Ab", "size": 40, "font": FONT}));
                let (effect, params) = match outlined {
                    "effect" => ("warp.arc", json!({})),
                    "raster effect" => ("blur.radial", json!({})),
                    _ => ("stylize.dropShadow", json!({"shade": "darkness", "darkness": 50})),
                };
                s.execute("effect.apply", &json!({"id": id, "effect": effect, "params": params, "item": null})).unwrap();
            }
            "inside stroke" => {
                let id = create(json!({"x": 40, "y": 200, "text": "Ab", "size": 40, "font": LIVE}));
                let style =
                    json!({"id": id, "start": 0, "end": 1, "font": FONT, "stroke": "#000000", "strokeOptions": {"weight": 2, "align": "inside"}});
                assert_eq!(s.execute("text.setRangeStyle", &style).unwrap()["runs"], 2);
            }
            "clip" | "mask" => {
                let id = create(json!({"x": 40, "y": 200, "text": "Ab", "size": 40, "font": FONT}));
                let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 120, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
                s.execute("object.arrange.sendToBack", &json!({"ids": [rect]})).unwrap();
                if outlined == "mask" {
                    s.execute("effect.apply", &json!({"id": id, "effect": "warp.arc", "item": null})).unwrap();
                    s.execute("transparency.makeOpacityMask", &json!({"ids": [rect, id]})).unwrap();
                } else {
                    s.execute("object.clippingMask.make", &json!({"ids": [rect, id]})).unwrap();
                }
            }
            "composite" => {
                let font = json!({"name": MIX, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": FONT}}});
                s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
                s.execute("text.create", &json!({"x": 40, "y": 200, "text": "Ab", "size": 40, "font": MIX})).unwrap();
            }
            other => panic!("{other}"),
        }
        // A document exported while another is in front uses its own composite fonts.
        let doc = s.doc().unwrap().doc.clone();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        if outlined == "composite" && !live {
            let (_, warnings) = super::encode::encode_with_warnings(&doc, "psd", &json!({})).unwrap();
            assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), 1, "PSD: {warnings:?}");
            assert!(!warnings.iter().any(|w| w.contains(MIX)), "PSD: {warnings:?}");
        }
        let (svg, warnings) = super::encode::encode_with_warnings(&doc, "svg", &params).unwrap();
        if outlined.starts_with("raster") {
            assert!(String::from_utf8(svg).unwrap().contains("<image"));
        }
        assert!(!warnings.iter().any(|w| w.contains(MIX)), "{outlined}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains(LIVE)), "{outlined}: {warnings:?}");
        warnings.iter().filter(|w| w.contains(FONT)).count()
    };
    assert_eq!(warned("none", true, json!({})), 0, "live type names its font");
    assert_eq!(warned("none", true, json!({"embedFonts": true})), 1, "SVG 1.1 names the missing live font when embedding fonts");
    assert_eq!(warned("none", true, json!({"profile": "tiny12", "embedFonts": true})), 0, "SVG Tiny keeps type live without embedding fonts");
    let all = ["vertical", "symbol", "effect", "raster effect", "raster shadow", "effect in a symbol", "inside stroke", "clip", "mask", "composite"];
    for outlined in all {
        for live in [false, true] {
            assert_eq!(warned(outlined, live, json!({})), 1, "{outlined}, beside live type: {live}");
        }
    }
}

#[test]
fn svg_attributes_raster_images_to_the_effects_that_make_them() {
    const LIVE: &str = "No Such Svg Live Filter Family";
    const RASTER: &str = "No Such Svg Radial Blur Family";
    for (effect, params, warns_live) in
        [("blur.gaussian", json!({"radius": 4}), false), ("stylize.dropShadow", json!({"shade": "darkness", "darkness": 50}), true)]
    {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let live = s.execute("text.create", &json!({"x": 40, "y": 60, "text": "Live", "size": 30, "font": LIVE})).unwrap()["id"].clone();
        let radial = s.execute("text.create", &json!({"x": 40, "y": 160, "text": "Blur", "size": 30, "font": RASTER})).unwrap()["id"].clone();
        s.execute("effect.apply", &json!({"id": radial, "effect": "blur.radial", "item": null})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 40, "y": 200, "width": 40, "height": 40})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [radial, rect]})).unwrap();
        let inner = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [live, inner]})).unwrap();
        let outer = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        s.execute("effect.apply", &json!({"id": outer, "effect": effect, "params": params, "item": null})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let (svg, warnings) = super::encode::encode_with_warnings(doc, "svg", &json!({"profile": "svg11"})).unwrap();
        let svg = String::from_utf8(svg).unwrap();
        assert!(svg.contains("<text") && svg.contains("<image"), "{effect}");
        if !warns_live {
            assert!(svg.contains("<feGaussianBlur"), "{effect}");
        }
        assert_eq!(warnings.iter().filter(|w| w.contains(RASTER)).count(), 1, "{effect}: {warnings:?}");
        assert_eq!(warnings.iter().any(|w| w.contains(LIVE)), warns_live, "{effect}: {warnings:?}");
    }
}

/// An instance of a symbol that a raster effect or a warp makes other art is checked apart from the
/// live instances of the same symbol.
#[test]
fn an_svg_names_the_missing_font_of_one_outlined_instance_beside_a_live_one() {
    const FONT: &str = "No Such Svg Symbol Family";
    for (effect, named) in [(None, 0), (Some("blur.radial"), 1), (Some("warp.arc"), 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let create = json!({"x": 40, "y": 60, "text": "Ab", "size": 40, "font": FONT});
        let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
        s.execute("symbol.new", &json!({"name": "Sign", "ids": [id]})).unwrap();
        let placed = s.execute("symbol.place", &json!({"name": "Sign", "x": 200, "y": 300})).unwrap()["id"].as_u64().unwrap();
        if let Some(effect) = effect {
            s.execute("effect.apply", &json!({"id": placed, "effect": effect, "item": null})).unwrap();
        }
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        assert!(String::from_utf8(svg).unwrap().contains("<text"), "CONTROL: {effect:?} leaves the other instance live");
        assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), named, "{effect:?}: {warnings:?}");
    }
}

/// A symbol whose art holds plain and warped type in one missing font is written with the plain type
/// live, and the warped type still names the font. Moved type stays live and names none.
#[test]
fn an_svg_names_the_missing_font_of_warped_type_beside_live_type_in_one_symbol() {
    const FONT: &str = "No Such Svg Mixed Symbol Family";
    for (effect, params, named) in [("warp.arc", json!({}), 1), ("distort.transform", json!({"moveH": 20}), 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let mut create = |y: u32| {
            let create = json!({"x": 40, "y": y, "text": "Ab", "size": 40, "font": FONT});
            s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap()
        };
        let ids = [create(60), create(160)];
        s.execute("effect.apply", &json!({"id": ids[1], "effect": effect, "params": params, "item": null})).unwrap();
        s.execute("symbol.new", &json!({"name": "Sign", "ids": ids})).unwrap();
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        assert!(String::from_utf8(svg).unwrap().contains("<text"), "CONTROL: {effect} leaves the plain type live");
        assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), named, "{effect}: {warnings:?}");
    }
}

/// Copies that a Transform effect makes of live type do not make up for warped type in the same missing
/// font, in the art of a symbol or of a symbol inside it. Live mask type also cannot stand in for the
/// warped type. Without warped type no font is named.
#[test]
fn an_svg_names_the_missing_font_of_warped_type_beside_live_copies_in_one_symbol() {
    const FONT: &str = "No Such Svg Copied Symbol Family";
    for (warped, nested, masked) in [(true, false, false), (true, true, false), (false, false, false), (false, true, false), (true, false, true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let mut create = |y: u32| {
            let create = json!({"x": 40, "y": y, "text": "Ab", "size": 40, "font": FONT});
            s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap()
        };
        let ids = [create(60), create(160)];
        let copies = json!({"moveH": 60, "copies": 2});
        s.execute("effect.apply", &json!({"id": ids[0], "effect": "distort.transform", "params": copies, "item": null})).unwrap();
        if masked {
            let mask = s.execute("text.create", &json!({"x": 50, "y": 160, "text": "Mask", "size": 40, "font": FONT})).unwrap()["id"].clone();
            s.execute("transparency.makeOpacityMask", &json!({"ids": [ids[1], mask], "clip": false})).unwrap();
            // An unlinked mask stays straight when the object's type bends.
            s.execute("transparency.unlinkOpacityMask", &json!({"ids": [ids[1]]})).unwrap();
        }
        if warped {
            s.execute("effect.apply", &json!({"id": ids[1], "effect": "warp.arc", "item": null})).unwrap();
        }
        let inner = s.execute("symbol.new", &json!({"name": "Sign", "ids": ids})).unwrap()["id"].as_u64().unwrap();
        if nested {
            s.execute("symbol.new", &json!({"name": "Holder", "ids": [inner]})).unwrap();
        }
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        let svg = String::from_utf8(svg).unwrap();
        let live = svg.matches("<text").count();
        assert!(live >= 3 + usize::from(masked), "CONTROL: the copies and any mask type stay live, {live}");
        if masked {
            let (_, mask) = svg.split_once("<mask ").unwrap();
            assert!(mask.split_once("</mask>").unwrap().0.contains("<text"), "CONTROL: the mask contains live type");
        }
        let named = warnings.iter().filter(|w| w.contains(FONT)).count();
        assert_eq!(named, usize::from(warped), "warped {warped}, nested {nested}, masked {masked}: {warnings:?}");
    }
}

/// Type in the opacity mask of a painted clipping path clips nothing and stays live, so in a symbol that
/// is written as other art, for the live copies in it, it names no font. A hidden clipping path draws no
/// mask and names none.
#[test]
fn an_svg_names_no_missing_font_of_live_type_in_the_mask_of_a_clipping_path() {
    const FONT: &str = "No Such Svg Clip Mask Family";
    for visible in [true, false] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let create = |s: &mut Session, y: u32| {
            let create = json!({"x": 40, "y": y, "text": "Ab", "size": 40, "font": FONT});
            s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap()
        };
        let square = |s: &mut Session, x: u32| {
            let square = json!({"x": x, "y": 150, "width": 100, "height": 80});
            s.execute("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap()
        };
        let copied = create(&mut s, 60);
        let copies = json!({"moveH": 60, "copies": 2});
        s.execute("effect.apply", &json!({"id": copied, "effect": "distort.transform", "params": copies, "item": null})).unwrap();
        let (content, clip) = (square(&mut s, 60), square(&mut s, 30));
        // The topmost object becomes the mask.
        let mask = create(&mut s, 200);
        s.execute("transparency.makeOpacityMask", &json!({"ids": [clip, mask], "clip": false})).unwrap();
        let set = s.execute("object.clippingMask.make", &json!({"ids": [content, clip]})).unwrap()["id"].as_u64().unwrap();
        s.edit("Paint the clipping path", |d, _| {
            let clip = d.node_mut(vectorcraft_doc::NodeId(clip)).unwrap();
            clip.appearance = vectorcraft_doc::Appearance::default_art().into();
            clip.visible = visible;
            assert!(clip.extras().mask.is_some(), "CONTROL: the clipping path has its opacity mask");
            Ok(())
        })
        .unwrap();
        s.execute("symbol.new", &json!({"name": "Sign", "ids": [copied, set]})).unwrap();
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        let svg = String::from_utf8(svg).unwrap();
        let in_mask = svg.split_once("<mask ").is_some_and(|(_, mask)| mask.split_once("</mask>").unwrap().0.contains("<text"));
        assert_eq!(in_mask, visible, "CONTROL: the file has the live mask type when the clipping path paints");
        assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), 0, "visible {visible}: {warnings:?}");
    }
}

/// In the art of a symbol, warped type names its missing font only when it draws: not outside the
/// clipping path around it, and not for characters that don't fit their frame. The live type beside it,
/// with and without copies, uses the same font.
#[test]
fn an_svg_names_no_missing_font_of_warped_type_that_a_symbol_does_not_draw() {
    const FONT: &str = "No Such Svg Undrawn Symbol Family";
    const MIX: &str = "Svg Undrawn Symbol Mix";
    for (clipped, drawn) in [(true, true), (true, false), (false, true), (false, false)] {
        for (copied, nested) in [(true, false), (false, false), (true, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let font = json!({"name": MIX, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": FONT}}});
            s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
            let mut create = |p: Value| s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
            let live = create(json!({"x": 40, "y": 60, "text": "Ab", "size": 40, "font": FONT}));
            let warped = if clipped {
                create(json!({"x": 40, "y": 160, "text": "Ab", "size": 40, "font": FONT}))
            } else {
                let area = json!({"width": if drawn { 300 } else { 50 }, "height": 60});
                create(json!({"x": 40, "y": 160, "text": "漢字Ab", "size": 40, "font": MIX, "area": area}))
            };
            if copied {
                let copies = json!({"moveH": 60, "copies": 2});
                s.execute("effect.apply", &json!({"id": live, "effect": "distort.transform", "params": copies, "item": null})).unwrap();
            }
            s.execute("effect.apply", &json!({"id": warped, "effect": "warp.arc", "item": null})).unwrap();
            let other = if clipped {
                let clip = json!({"x": 30, "y": if drawn { 140 } else { 300 }, "width": 80, "height": 40});
                let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap();
                s.execute("object.clippingMask.make", &json!({"ids": [warped, clip]})).unwrap()["id"].as_u64().unwrap()
            } else {
                warped
            };
            let inner = s.execute("symbol.new", &json!({"name": "Sign", "ids": [live, other]})).unwrap()["id"].as_u64().unwrap();
            if nested {
                s.execute("symbol.new", &json!({"name": "Holder", "ids": [inner]})).unwrap();
            }
            let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
            let live = String::from_utf8(svg).unwrap().matches("<text").count();
            assert!(live >= if copied { 3 } else { 1 }, "CONTROL: the plain type stays live, {live}");
            let named = warnings.iter().filter(|w| w.contains(FONT)).count();
            assert_eq!(named, usize::from(drawn), "clipped {clipped}, drawn {drawn}, copied {copied}, nested {nested}: {warnings:?}");
        }
    }
}

/// Warped type outside the clipping path around it draws nothing, so the live type in the same missing
/// font is all that uses it. Inside the clipping path the warped type names the font.
#[test]
fn an_svg_names_no_missing_font_of_warped_type_outside_its_clipping_path() {
    const FONT: &str = "No Such Svg Clipped Family";
    for (clip_y, named) in [(140, 1), (300, 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let mut create = |y: u32| {
            let create = json!({"x": 40, "y": y, "text": "Ab", "size": 40, "font": FONT});
            s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap()
        };
        let (_live, warped) = (create(60), create(160));
        s.execute("effect.apply", &json!({"id": warped, "effect": "warp.arc", "params": {}, "item": null})).unwrap();
        let clip = json!({"x": 30, "y": clip_y, "width": 80, "height": 40});
        let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap();
        s.execute("object.clippingMask.make", &json!({"ids": [warped, clip]})).unwrap();
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        assert!(String::from_utf8(svg).unwrap().contains("<text"), "CONTROL: the plain type stays live");
        assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), named, "clip at {clip_y}: {warnings:?}");
    }
}

/// An effect moves a linked opacity mask with its object, so warped type in the mask of an object that a
/// Transform moves into the clipping path around it names its missing font. Without the effect the object
/// is outside the clipping path and names none, and so it is with a Transform by zero, stored whole or left
/// out.
#[test]
fn an_svg_names_the_missing_font_of_a_mask_that_an_effect_moves_into_its_clipping_path() {
    const FONT: &str = "No Such Svg Moved Mask Family";
    let transforms = [Some(json!({"moveV": -150})), None, Some(json!({"moveH": 0, "moveV": 0})), Some(json!({}))];
    for (transform, in_symbol) in transforms.iter().flat_map(|t| [(t, false), (t, true)]) {
        let moved = transform.as_ref().is_some_and(|t| t["moveV"] == -150);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let live = json!({"x": 40, "y": 60, "text": "Ab", "size": 40, "font": FONT});
        let live = s.execute("text.create", &live).unwrap()["id"].as_u64().unwrap();
        let square = json!({"x": 60, "y": 300, "width": 120, "height": 60});
        let square = s.execute("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap();
        // The topmost object becomes the mask.
        let mask = json!({"x": 70, "y": 345, "text": "Ab", "size": 40, "font": FONT});
        let mask = s.execute("text.create", &mask).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"id": mask, "effect": "warp.arc", "item": null})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({"ids": [square, mask], "clip": false})).unwrap();
        if let Some(params) = transform {
            s.execute("effect.apply", &json!({"id": square, "effect": "distort.transform", "params": params, "item": null})).unwrap();
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let stored = &mut doc.node_mut(vectorcraft_doc::NodeId(square)).unwrap().appearance.effects;
            assert_eq!(stored.len(), 1);
            stored[0].params = params.clone();
        }
        let clip = json!({"x": 30, "y": 140, "width": 200, "height": 80});
        let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap();
        let set = s.execute("object.clippingMask.make", &json!({"ids": [square, clip]})).unwrap()["id"].as_u64().unwrap();
        if in_symbol {
            s.execute("symbol.new", &json!({"name": "Sign", "ids": [live, set]})).unwrap();
        }
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        assert!(String::from_utf8(svg).unwrap().contains("<text"), "CONTROL: the plain type stays live");
        let named = warnings.iter().filter(|w| w.contains(FONT)).count();
        assert_eq!(named, usize::from(moved), "{transform:?}, in a symbol {in_symbol}: {warnings:?}");
    }
}

/// An opacity mask draws nothing without its object: warped type in a mask that lies inside the clipping path
/// names its missing font only when the masked object, a path or a group, is inside too.
#[test]
fn an_svg_names_no_missing_font_of_a_mask_whose_object_is_outside_its_clipping_path() {
    const FONT: &str = "No Such Svg Masked Outside Family";
    for (y, grouped, named) in [(150, false, 1), (300, false, 0), (150, true, 1), (300, true, 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let live = json!({"x": 40, "y": 60, "text": "Ab", "size": 40, "font": FONT});
        s.execute("text.create", &live).unwrap();
        let square = json!({"x": 60, "y": y, "width": 120, "height": 60});
        let mut masked = s.execute("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap();
        if grouped {
            s.execute("select.set", &json!({"ids": [masked]})).unwrap();
            masked = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        }
        let mask = json!({"x": 70, "y": 195, "text": "Ab", "size": 40, "font": FONT});
        let mask = s.execute("text.create", &mask).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"id": mask, "effect": "warp.arc", "item": null})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({"ids": [masked, mask], "clip": false})).unwrap();
        let clip = json!({"x": 30, "y": 140, "width": 200, "height": 80});
        let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap();
        s.execute("object.clippingMask.make", &json!({"ids": [masked, clip]})).unwrap();
        let (svg, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &json!({})).unwrap();
        assert!(String::from_utf8(svg).unwrap().contains("<text"), "CONTROL: the plain type stays live");
        let found = warnings.iter().filter(|w| w.contains(FONT)).count();
        assert_eq!(found, named, "object at {y}, grouped {grouped}: {warnings:?}");
    }
}

/// The parts of a composite font count where the file draws them: a Ruby reading can be the only
/// type in its part, and characters that don't fit their frame draw nothing.
#[test]
fn an_svg_names_the_missing_part_of_a_reading_but_not_of_overset_type() {
    const FONT: &str = "No Such Reading Family";
    const MIX: &str = "Svg Reading Mix";
    for (ruby, small, named) in [(false, false, 0), (true, false, 1), (false, true, 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let font = json!({"name": MIX, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": FONT}}});
        s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
        let mut create = json!({"x": 40, "y": 60, "text": "漢字", "size": 40, "font": MIX});
        if small {
            create["text"] = json!("漢字Ab");
            create["area"] = json!({"width": 50, "height": 60});
        }
        let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
        if ruby {
            s.execute("type.ruby", &json!({"ids": [id], "text": "ab", "start": 0, "end": 3})).unwrap();
        }
        let doc = s.doc().unwrap().doc.clone();
        let used = crate::cmd::fonts::used_fonts(&doc).into_iter().any(|(family, ..)| family == FONT);
        assert_eq!(used, ruby || small, "the fonts of the whole type, ruby {ruby}, overset {small}");
        for format in ["svg", "psd"] {
            let (_, warnings) = super::encode::encode_with_warnings(&doc, format, &json!({})).unwrap();
            assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), named, "{format}, ruby {ruby}, overset {small}: {warnings:?}");
        }
    }
}

/// SVG Tiny leaves opacity masks out, so outlined type in a mask gives no missing font warning there.
#[test]
fn svg_tiny_names_no_missing_font_of_a_mask_it_leaves_out() {
    const FONT: &str = "No Such Mask Family";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 300, "height": 300})).unwrap()["id"].as_u64().unwrap();
    let create = json!({"x": 100, "y": 60, "text": "Ab", "size": 40, "font": FONT, "vertical": true});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [rect, id]})).unwrap();
    for (params, named) in [(json!({}), 1), (json!({"profile": "tiny12"}), 0)] {
        let (_, warnings) = super::encode::encode_with_warnings(&s.doc().unwrap().doc, "svg", &params).unwrap();
        assert_eq!(warnings.iter().filter(|w| w.contains(FONT)).count(), named, "{params}: {warnings:?}");
    }
}

/// Unreadable or changed editing data falls back to the current root's units.
#[test]
fn editing_svg_point_roots_fall_back_to_artwork() {
    let doc = vectorcraft_doc::Document::new(216.0, 144.0);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, units: Some(vectorcraft_svg::SizeUnit::Pt), ..Default::default() };
    let native = vectorcraft_format::save(&doc, false);
    let intact = vectorcraft_svg::export_full(&doc, &opts, Some(&native)).svg;
    let damaged = vectorcraft_svg::export_full(&doc, &opts, Some(b"unreadable document")).svg;
    let stale = intact.replace(r#"width="216pt""#, r#"width="108pt""#);
    for (text, expected, warning) in [(damaged, "216pt", load::EDITING_DAMAGED), (stale, "108pt", load::EDITING_STALE)] {
        let mut s = Session::new();
        let r =
            s.execute("document.open", &json!({"name": "fallback.svg", "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())})).unwrap();
        assert_eq!(r["restored"], false, "{r}");
        assert!(r["warnings"].as_array().unwrap().contains(&json!(warning)), "{r}");
        let out = svg(&mut s, json!({}));
        assert!(out.contains(&format!(r#"width="{expected}""#)), "{out}");
    }
}
