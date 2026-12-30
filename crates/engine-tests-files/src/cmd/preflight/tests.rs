use crate::Session;
use serde_json::json;

include!("../../../../engine/src/tests/support/cmd/preflight/tests.rs");

/// While an opacity mask is edited, the type of the mask that doesn't fit its frame is reported on the
/// masked object alone, and not on its copy on the editing layer, which no output has.
#[test]
fn the_layer_of_an_edited_mask_is_not_checked() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let masked = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 200, "height": 100})).unwrap()["id"].clone();
    let words = "The quick brown fox jumps over the lazy dog. A second sentence follows the first one here.";
    let mask = s.execute("text.create", &json!({"x": 40, "y": 40, "size": 12, "area": {"width": 60, "height": 20}, "text": words})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked, mask["id"]]})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id": masked})).unwrap();
    for output in ["pdf", "print", "screen"] {
        let report = s.execute("document.preflight", &json!({"output": output})).unwrap();
        let overflow: Vec<_> = report["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "overflow").map(|f| f["ids"].clone()).collect();
        assert_eq!(overflow, [json!([masked])], "{output}: {report}");
    }
}

/// While a symbol without an instance is edited, its type that doesn't fit its frame is not reported on the
/// editing layer, which no output has. The object that the symbol was made from is.
#[test]
fn the_layer_of_an_edited_symbol_is_not_checked() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let words = "The quick brown fox jumps over the lazy dog. A second sentence follows the first one here.";
    let text = s.execute("text.create", &json!({"x": 40, "y": 40, "size": 12, "area": {"width": 60, "height": 20}, "text": words})).unwrap();
    s.execute("symbol.new", &json!({"name": "Label", "ids": [text["id"]], "keepArt": true})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Label", "x": 200, "y": 120})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    for output in ["pdf", "print", "screen"] {
        let report = s.execute("document.preflight", &json!({"output": output})).unwrap();
        let overflow: Vec<_> = report["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "overflow").map(|f| f["ids"].clone()).collect();
        assert_eq!(overflow, [json!([text["id"]])], "{output}: {report}");
    }
}

/// A blend step that shows a hidden linked image of a key reports the image's missing file, on the
/// blend and with the image's own id as the source; a step that copies the other key does not.
#[test]
fn a_blend_step_reports_the_missing_link_of_a_hidden_key() {
    for (steps, copied) in [(1, false), (2, true)] {
        let dir = vectorcraft_testkit::TempDir::new("preflight-blend-link");
        let path = dir.join("photo.png");
        std::fs::write(&path, png([200, 50, 10])).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("file.place", &json!({"path": path, "link": true, "at": [10, 10]})).unwrap();
        let image = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        let shown = s.execute("shape.rectangle", &json!({"x": 130, "y": 5, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [image.0, shown]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": steps})).unwrap();
        s.edit("Hide", |d, _| {
            d.node_mut(image).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        s.execute("links.check", &json!({})).unwrap();
        let report = s.execute("document.preflight", &json!({})).unwrap();
        let sources: Vec<_> =
            report["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "missingLink").map(|f| f["sourceId"].as_u64()).collect();
        assert_eq!(sources, if copied { vec![Some(image.0)] } else { vec![] }, "{steps} steps: {report}");
    }
}

/// Between two copies of a linked image, a blend step reports the missing file of the copy it is
/// made from: the hidden one has a finding only when a step nearer it draws it.
#[test]
fn a_blend_step_reports_the_missing_link_of_the_copy_it_draws() {
    for (steps, hidden_drawn) in [(1, false), (2, true)] {
        let dir = vectorcraft_testkit::TempDir::new("preflight-blend-copies");
        let path = dir.join("photo.png");
        std::fs::write(&path, png([200, 50, 10])).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("file.place", &json!({"path": path, "link": true, "at": [10, 10]})).unwrap();
        s.execute("edit.duplicate", &json!({"dx": 100})).unwrap();
        let ids: Vec<_> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let [hidden, shown] = ids[..] else { panic!("two images: {ids:?}") };
        s.execute("select.set", &json!({"ids": [hidden.0, shown.0]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": steps})).unwrap();
        s.edit("Hide", |d, _| {
            d.node_mut(hidden).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        s.execute("links.check", &json!({})).unwrap();
        let report = s.execute("document.preflight", &json!({})).unwrap();
        let sources: std::collections::BTreeSet<_> =
            report["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "missingLink").filter_map(|f| f["sourceId"].as_u64()).collect();
        let drawn = if hidden_drawn { vec![hidden.0, shown.0] } else { vec![shown.0] };
        assert_eq!(sources, drawn.into_iter().collect(), "{steps} steps: {report}");
    }
}
