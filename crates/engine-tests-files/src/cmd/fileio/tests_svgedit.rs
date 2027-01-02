//! SVG files that reopen as they were: Preserve Editing restores the document exactly (unless the
//! SVG was edited elsewhere), Save keeps hidden layers, symbols share one def, and linked images
//! stay linked.

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeKind};

use super::tests_svg::{image_session, svg};
use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_svgedit.rs");

#[test]
fn preserve_editing_restores_effects_symbols_and_patterns_exactly() {
    let mut s = rich();
    let before = comparable(&s.doc().unwrap().doc);
    assert!(before.symbols.iter().any(|x| x.name == "Mark") && before.pattern("Dots").is_some());
    let text = svg(&mut s, json!({"preserveEditing": true, "styling": "css"}));
    assert_eq!(text.matches("<use ").count(), 3, "{text}");
    let r = open(&mut s, "rich.svg", &text);
    assert_eq!(r["warnings"], json!([]), "{r}");
    let after = comparable(&s.doc().unwrap().doc);
    assert_eq!(after, before, "the document came back exactly");
    let mut effects = 0;
    after.walk(|n| effects += n.appearance.effects.len());
    assert_eq!(effects, 1, "the live effect is still live");
}

#[test]
fn save_keeps_hidden_layers_and_export_leaves_them_out() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    rect(&mut s, 10.0, 10.0);
    let notes = new_id(&s.execute("layer.new", &json!({"name": "Notes"})).unwrap());
    rect(&mut s, 50.0, 50.0);
    s.execute("layer.setProps", &json!({"id": notes, "visible": false})).unwrap();

    let exported = svg(&mut s, json!({}));
    assert!(!exported.contains("Notes"), "{exported}");
    let saved = s.execute("document.save", &json!({"format": "svg"})).unwrap();
    let saved = String::from_utf8(vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(saved.contains("id=\"Notes\"") && saved.contains("display=\"none\""), "{saved}");
    // Asked not to, Save leaves them out too.
    let r = s.execute("document.save", &json!({"format": "svg", "svg": {"hiddenLayers": false}})).unwrap();
    assert!(!String::from_utf8(vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()).unwrap().contains("Notes"));

    open(&mut s, "saved.svg", &saved);
    let d = &s.doc().unwrap().doc;
    let layers: Vec<(Option<&str>, bool, usize)> =
        d.layers.iter().map(|l| (l.name.as_deref(), l.visible, l.children().map_or(0, Vec::len))).collect();
    assert_eq!(layers, [(Some("Layer 1"), true, 1), (Some("Notes"), false, 1)]);
}

/// SVG has no filter for a Radial Blur. A saved SVG holds an image of the object with one on a hidden
/// layer, and the layer reopens hidden with that image. An export leaves both out.
#[test]
fn save_keeps_the_radial_blur_of_a_hidden_layer_as_an_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let notes = new_id(&s.execute("layer.new", &json!({"name": "Notes"})).unwrap());
    let square = rect(&mut s, 50.0, 50.0);
    s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [square], "params": {"amount": 4, "quality": "draft"}})).unwrap();
    s.execute("layer.setProps", &json!({"id": notes, "visible": false})).unwrap();

    assert!(!svg(&mut s, json!({})).contains("<image"));
    let saved = s.execute("document.save", &json!({"format": "svg", "svg": {"preserveEditing": false}})).unwrap();
    let saved = String::from_utf8(vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(saved.matches("<image").count(), 1, "{saved}");

    open(&mut s, "saved.svg", &saved);
    let d = &s.doc().unwrap().doc;
    let layer = d.layers.iter().find(|l| l.name.as_deref() == Some("Notes")).unwrap();
    let mut images = 0;
    layer.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!((layer.visible, images), (false, 1));
}

#[test]
fn link_mode_writes_no_data_uri() {
    let mut s = image_session();
    // An image placed linked: it has both its bytes and its file.
    s.edit("Link", |d, _| {
        let id = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
        if let Some(NodeKind::Image(im)) = d.node_mut(id).map(|n| &mut n.kind) {
            im.link = Some("art/dot.png".into());
        }
        Ok(())
    })
    .unwrap();
    let linked = svg(&mut s, json!({"images": "link"}));
    assert!(linked.contains("xlink:href=\"art/dot.png\"") && !linked.contains("data:"), "{linked}");
    let embedded = svg(&mut s, json!({"images": "embed"}));
    assert!(embedded.contains("href=\"data:image/png;base64,") && !embedded.contains("art/dot.png"), "{embedded}");
}
