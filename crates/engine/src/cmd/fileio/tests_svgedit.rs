//! SVG files that reopen as they were: Preserve Editing restores the document exactly (unless the
//! SVG was edited elsewhere), Save keeps hidden layers, symbols share one def, and linked images
//! stay linked.

use serde_json::{Value, json};
use vectorcraft_doc::Document;

use super::tests_svg::svg;
use super::*;

include!("../../tests/support/cmd/fileio/tests_svgedit.rs");

#[test]
fn an_svg_edited_elsewhere_opens_as_plain_svg_with_a_warning() {
    let mut s = rich();
    let text = svg(&mut s, json!({"preserveEditing": true}));
    // Another app changes a colour (the pattern's red).
    let edited = text.replacen("#ff0000", "#00ff00", 1);
    assert_ne!(edited, text);
    let r = open(&mut s, "edited.svg", &edited);
    assert_eq!(r["warnings"][0], load::EDITING_STALE, "{r}");
    let d = &s.doc().unwrap().doc;
    // (SVG import keeps symbols since M4.41, so the roughen's result tells the plain import.)
    let mut effects = 0;
    d.walk(|n| effects += n.appearance.effects.len());
    assert!(effects == 0 && d.patterns.iter().all(|p| p.name != "Dots"), "plain import: the roughen as its result, no named pattern");
    // Unreadable editing data (the hash only covers the markup around it) falls back too.
    let damaged = text.replacen("<![CDATA[", "<![CDATA[!!", 1);
    let r = open(&mut s, "damaged.svg", &damaged);
    assert_eq!(r["warnings"][0], load::EDITING_DAMAGED, "{r}");
}

/// #4646: a pixel document with a ruler guide, written at a physical size. A plain SVG reopens in
/// the root's units without the guide; with Preserve Editing it reopens with both, from the native
/// document while the SVG is unchanged and from the settings beside it once another app changed
/// the SVG.
#[test]
fn preserve_editing_keeps_units_and_guides_when_the_svg_opens_as_plain_art() {
    for command in ["document.save", "document.export"] {
        for preserve in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 144, "height": 72})).unwrap();
            s.execute("document.setUnits", &json!({"units": "pixels"})).unwrap();
            s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap();
            rect(&mut s, 10.0, 10.0);
            let options = json!({"format": "svg", "svg": {"responsive": false, "units": "in", "preserveEditing": preserve}});
            let result = s.execute(command, &options).unwrap();
            let text = String::from_utf8(vectorcraft_format::base64_decode(result["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
            assert!(text.contains("width=\"2in\" height=\"1in\"") && text.contains("viewBox=\"0 0 144 72\""), "{command}: {text}");
            assert_eq!(text.contains("<vectorcraft:settings"), preserve, "{command}, preserve {preserve}: {text}");
            // Another app adds a shape: the native document no longer matches the markup.
            let edited = text.replacen("</svg>", "<rect width=\"1\" height=\"1\"/></svg>", 1);
            let opened = if preserve { [text.as_str(), edited.as_str()].to_vec() } else { vec![text.as_str()] };
            for (i, svg) in opened.into_iter().enumerate() {
                let r = open(&mut s, "pixels.svg", svg);
                let d = &s.doc().unwrap().doc;
                let guides: Vec<_> = d.ruler_guides().iter().map(|g| (g.vertical, (g.pos * 1000.0).round() / 1000.0)).collect();
                if preserve {
                    assert_eq!(r["warnings"].get(0).and_then(Value::as_str), (i == 1).then_some(load::EDITING_STALE), "{command}: {r}");
                    assert_eq!((d.units, guides), (vectorcraft_doc::Unit::Pixels, vec![(true, 50.0)]), "{command}, edited: {}", i == 1);
                } else {
                    assert_eq!((d.units, guides), (vectorcraft_doc::Unit::Inches, vec![]), "{command}: a plain SVG keeps only the root's units");
                }
                assert!((d.artboards[0].rect.width() - 144.0).abs() < 1e-6, "{command}");
            }
        }
    }
}
