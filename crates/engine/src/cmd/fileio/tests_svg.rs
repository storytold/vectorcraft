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
            "effect" | "raster effect" => {
                let id = create(json!({"x": 40, "y": 200, "text": "Ab", "size": 40, "font": FONT}));
                let effect = if outlined == "effect" { "warp.arc" } else { "blur.radial" };
                s.execute("effect.apply", &json!({"id": id, "effect": effect, "item": null})).unwrap();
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
        if outlined == "raster effect" {
            assert!(String::from_utf8(svg).unwrap().contains("<image"));
        }
        assert!(!warnings.iter().any(|w| w.contains(MIX)), "{outlined}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains(LIVE)), "{outlined}: {warnings:?}");
        warnings.iter().filter(|w| w.contains(FONT)).count()
    };
    assert_eq!(warned("none", true, json!({})), 0, "live type names its font");
    assert_eq!(warned("none", true, json!({"embedFonts": true})), 1, "SVG 1.1 names the missing live font when embedding fonts");
    assert_eq!(warned("none", true, json!({"profile": "tiny12", "embedFonts": true})), 0, "SVG Tiny keeps type live without embedding fonts");
    for outlined in ["vertical", "symbol", "effect", "raster effect", "effect in a symbol", "inside stroke", "clip", "mask", "composite"] {
        for live in [false, true] {
            assert_eq!(warned(outlined, live, json!({})), 1, "{outlined}, beside live type: {live}");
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
