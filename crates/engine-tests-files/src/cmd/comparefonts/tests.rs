use super::*;

include!("../../../../engine/src/tests/support/cmd/comparefonts/tests.rs");

fn compare_error(s: &mut Session, p: Value) -> String {
    s.execute("text.compareFonts", &p).unwrap_err().to_string()
}

/// Two and six fonts are compared, each with its own box, and the document and its undo history
/// stay as they were.
#[test]
fn two_to_six_fonts_are_compared_without_changing_the_document() {
    let mut s = session();
    let id = point_type(&mut s, "Compare");
    let six = json!([
        {"font": "Inter"},
        {"font": "JetBrains Mono"},
        {"font": "Source Serif 4"},
        {"font": "Inter", "style": "Medium"},
        {"font": "Source Sans 3", "style": "Bold"},
        {"font": "Source Sans 3"},
    ]);
    let two = json!([{"font": "Inter"}, {"font": "JetBrains Mono"}]);
    let (doc, undo) = (s.doc().unwrap().doc.clone(), steps(&s));
    for fonts in [two, six] {
        let r = s.execute("text.compareFonts", &json!({"fonts": fonts})).unwrap();
        assert_eq!(r["id"], id);
        let compared = r["fonts"].as_array().unwrap();
        assert_eq!(compared.len(), fonts.as_array().unwrap().len());
        for (given, got) in fonts.as_array().unwrap().iter().zip(compared) {
            assert_eq!((&got["font"], got.get("style")), (&given["font"], given.get("style")));
            assert!(got["bounds"]["width"].as_f64().unwrap() > 0.0, "{got}");
        }
        assert_ne!(compared[0]["bounds"], compared[1]["bounds"], "a wider font sets wider text");
    }
    assert!(Arc::ptr_eq(&doc, &s.doc().unwrap().doc), "the document is the same one");
    assert_eq!(steps(&s), undo);
}

#[test]
fn unpainted_text_has_null_bounds() {
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};

    let mut s = session();
    let id = NodeId(point_type(&mut s, "Compare"));
    let params = json!({"id": id.0, "fonts": [{"font": "Inter"}, {"font": "JetBrains Mono"}]});
    let compared = s.execute("text.compareFonts", &params).unwrap();
    assert!(compared["fonts"][0]["bounds"].is_object());

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let node = doc.node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut node.kind else { panic!("not text") };
    let mut fill = FillLayer::new(t.runs[0].style.fill.clone());
    for run in &mut t.runs {
        run.style.fill = Paint::None;
        run.style.stroke = Paint::None;
        run.style.underline = true;
    }
    node.appearance.items.clear();
    for opacity in [None, Some(0.0), Some(1.0)] {
        if let Some(opacity) = opacity {
            fill.opacity = opacity;
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            doc.node_mut(id).unwrap().appearance.items = vec![AppearanceItem::Fill(fill.clone())];
        }
        let compared = s.execute("text.compareFonts", &params).unwrap();
        for font in compared["fonts"].as_array().unwrap() {
            let bounds = font.get("bounds").unwrap();
            if opacity == Some(1.0) {
                assert!(bounds.is_object());
            } else {
                assert!(bounds.is_null());
            }
        }
    }
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let node = doc.node_mut(id).unwrap();
    node.appearance.items.clear();
    node.appearance.effects.push(Effect { id: "cropMarks".into(), params: json!({}), visible: true });
    let compared = s.execute("text.compareFonts", &params).unwrap();
    assert!(compared["fonts"][0]["bounds"].is_object());
}

/// A list of one or seven fonts, one that repeats a font and one that is no list are refused.
#[test]
fn wrong_font_lists_are_refused() {
    let mut s = session();
    point_type(&mut s, "Compare");
    let styles = ["Inter", "JetBrains Mono", "Source Serif 4", "Source Sans 3"].map(|f| json!({"font": f}));
    let more = ["Regular", "Bold", "Semibold"].map(|style| json!({"font": "Source Sans 3", "style": style}));
    let seven: Vec<Value> = styles.into_iter().chain(more).collect();
    for (fonts, message) in [
        (json!(&seven[..1]), "must name 2 to 6 fonts, not 1"),
        (json!(seven), "must name 2 to 6 fonts, not 7"),
        (json!([{"font": "Inter"}, {"font": "inter"}]), "names `Inter` twice"),
        (json!([{"font": "Inter", "style": "medium"}, {"font": "Inter", "style": "Medium"}]), "names `Inter Medium` twice"),
        (json!(["Inter", "JetBrains Mono"]), "must be a list of {font, style?}"),
        (json!("Inter"), "must be a list of {font, style?}"),
        (json!([{"font": "Inter"}, {"style": "Bold"}]), "`font` is required"),
        (json!([{"font": "Inter"}, {"font": 3}]), "`font` must be a string"),
        (json!([{"font": "Inter"}, {"font": "No Such Family 21433"}]), "font family `No Such Family 21433` is not available"),
        (json!([{"font": "Inter"}, {"font": "JetBrains Mono", "style": "Wavy"}]), "style `Wavy` of `JetBrains Mono` is not available"),
    ] {
        let error = compare_error(&mut s, json!({"fonts": fonts}));
        assert!(error.contains(message), "{fonts}: {error}");
    }
    assert!(compare_error(&mut s, json!({})).contains("must be a list of {font, style?}"));
}

/// Without `id` the one selected text is compared; anything else is refused, and so is empty text.
#[test]
fn only_one_text_object_with_text_is_compared() {
    let mut s = session();
    let fonts = json!([{"font": "Inter"}, {"font": "JetBrains Mono"}]);
    let id = point_type(&mut s, "Compare");
    let other = new_id(&s.execute("text.create", &json!({"x": 20, "y": 120, "text": "Other"})).unwrap());
    let shape = new_id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 50, "height": 50})).unwrap());
    for ids in [json!([]), json!([id, other]), json!([shape])] {
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        assert_eq!(selected_text(&s), None, "{ids}");
        assert!(compare_error(&mut s, json!({"fonts": fonts})).contains("select one text object"), "{ids}");
    }
    assert_eq!(s.execute("text.compareFonts", &json!({"id": id, "fonts": fonts})).unwrap()["id"], id, "an `id` needs no selection");
    assert!(compare_error(&mut s, json!({"id": shape, "fonts": fonts})).contains("is not a text object"));
    assert!(s.execute("text.compareFonts", &json!({"id": 999_999, "fonts": fonts})).is_err());
    s.execute("text.setText", &json!({"id": id, "text": ""})).unwrap();
    assert!(compare_error(&mut s, json!({"id": id, "fonts": fonts})).contains("is empty"));
    let error = s.execute("text.keepFont", &json!({"id": id, "font": "Inter"})).unwrap_err().to_string();
    assert!(error.contains("is empty"), "{error}");
}

/// Locked or hidden text is refused by both commands, also when the lock is on its layer or on
/// another frame of its thread.
#[test]
fn locked_and_hidden_text_is_refused() {
    let mut s = session();
    let [first, second] = threaded(&mut s);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    for (id, prop, word) in [(first, "locked", "locked"), (first, "visible", "hidden"), (layer, "locked", "locked"), (layer, "visible", "hidden")] {
        let on = prop == "locked";
        s.execute("layer.setProps", &json!({"id": id, prop: on})).unwrap();
        let undo = steps(&s);
        let compare = compare_error(&mut s, json!({"id": second, "fonts": [{"font": "Inter"}, {"font": "JetBrains Mono"}]}));
        let keep = s.execute("text.keepFont", &json!({"id": second, "font": "Inter"})).unwrap_err().to_string();
        for error in [compare, keep] {
            assert!(error.contains(&format!("the text is {word}")), "{prop} on {id}: {error}");
        }
        assert_eq!(steps(&s), undo);
        s.execute("layer.setProps", &json!({"id": id, prop: !on})).unwrap();
    }
    s.execute("text.keepFont", &json!({"id": second, "font": "Inter"})).unwrap();
}

#[test]
fn text_on_a_locked_artboard_is_refused() {
    let mut s = session();
    let id = point_type(&mut s, "Compare");
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let compare = compare_error(&mut s, json!({"id": id, "fonts": [{"font": "Inter"}, {"font": "JetBrains Mono"}]}));
    let keep = s.execute("text.keepFont", &json!({"id": id, "font": "Inter"})).unwrap_err().to_string();
    for error in [compare, keep] {
        assert!(error.contains("the text is on a locked artboard"), "{error}");
    }
}
