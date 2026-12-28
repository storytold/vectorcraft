use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::Session;

mod dirty_tests {
    use super::*;

    #[test]
    fn selection_never_marks_modified_and_undo_to_saved_is_clean() {
        let mut s = Session::new();
        s.add_document(Document::new(100.0, 100.0), None);
        let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.doc_mut().unwrap().mark_saved();
        s.execute("select.none", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        assert!(!s.doc().unwrap().is_dirty(), "selecting is not an edit");
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        assert!(s.doc().unwrap().is_dirty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!s.doc().unwrap().is_dirty(), "back to the saved state");
    }
}

mod open_tests {
    use super::*;

    #[test]
    fn list_says_how_each_font_resolved() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        // "Black Wide" is a style no Source Sans 3 has, bundled or installed, so it is always a
        // substitute (the installed family can hold a real Black).
        for (text, font, style) in
            [("Exact", "Source Sans 3", "Semibold"), ("Closest", "Source Sans 3", "Black Wide"), ("Gone", "No Such Font Family", "Regular")]
        {
            s.execute("text.create", &json!({"x": 10, "y": 20, "text": text, "font": font, "style": style})).unwrap();
        }
        let list = s.execute("text.fonts", &json!({})).unwrap();
        let rows: Vec<(String, String, String, String)> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["style"].as_str().unwrap().into(),
                    f["status"].as_str().unwrap().into(),
                    f["resolved"]["family"].as_str().unwrap().into(),
                    f["resolved"]["style"].as_str().unwrap().into(),
                )
            })
            .collect();
        let row = |style: &str| rows.iter().find(|r| r.0 == style).cloned().unwrap();
        assert_eq!(row("Semibold").1, "exact");
        assert_eq!(row("Black Wide").1, "substitute", "{rows:?}");
        assert_eq!(row("Black Wide").2, "Source Sans 3");
        assert_eq!((row("Regular").1.as_str(), row("Regular").2.as_str()), ("missing", vectorcraft_text::FALLBACK_FAMILY));
        s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ab 雅楽", "font": "Inter"})).unwrap();
        let inter = s.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().find(|f| f["family"] == "Inter").cloned().unwrap();
        assert_eq!(inter["missingGlyphs"], 2, "雅 and 楽 come from a fallback font: {inter}");
    }

    /// `missingGlyphs` counts the characters drawn: the capitals in All Caps and Small Caps, in a
    /// font and in a composite font's part.
    #[test]
    fn missing_glyphs_are_those_of_the_characters_drawn() {
        const FAMILY: &str = "Cased Inventory Test";
        let outline = craft_geom::Shape::to_path(&Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
        let glyphs = ['H', 'x'].map(|ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 });
        let info = vectorcraft_text::FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ..Default::default() };
        vectorcraft_text::FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
        for font in [FAMILY, "CF Cased Inventory"] {
            // The characters the font lacks of "hH " and of "x", as typed and in each case setting.
            for (case, upper, lower) in [(json!({}), 1, 0), (json!({"allCaps": true}), 0, 1), (json!({"smallCaps": true}), 0, 1)] {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
                let composite = json!({"name": "CF Cased Inventory", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": FAMILY}}});
                s.execute("type.compositeFonts.set", &json!({"fonts": [composite]})).unwrap();
                let mut total = 0;
                for (text, missing) in [("hH ", upper), ("x", lower)] {
                    let id = s.execute("text.create", &json!({"x": 10, "y": 20, "text": text, "font": font})).unwrap()["id"].clone();
                    if case != json!({}) {
                        let mut params = case.clone();
                        params["ids"] = json!([id]);
                        s.execute("text.setFormat", &params).unwrap();
                    }
                    total += missing;
                    let fonts = s.execute("text.fonts", &json!({})).unwrap();
                    let row = fonts.as_array().unwrap().iter().find(|f| f["family"] == font).unwrap();
                    assert_eq!(row["missingGlyphs"], total, "{text:?} with {case}: {row}");
                }
            }
        }
    }

    /// An accent typed as a combining mark is not missing in a font that has the composed letter.
    #[test]
    fn missing_glyphs_leave_out_the_marks_of_composed_letters() {
        const FAMILY: &str = "Composed Inventory Test";
        let outline = craft_geom::Shape::to_path(&Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
        let glyphs = ['e', 'é'].map(|ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 });
        let info = vectorcraft_text::FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ..Default::default() };
        vectorcraft_text::FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
        for (text, red, missing) in [("e\u{301}é", false, 0), ("e\u{302}", false, 1), ("e\u{301}", true, 1)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            let made = s.execute("text.create", &json!({"x": 10, "y": 20, "text": text, "font": FAMILY})).unwrap();
            if red {
                s.execute("text.setRangeStyle", &json!({"id": made["id"], "start": 1, "end": 3, "fill": "#ff0000"})).unwrap();
            }
            let fonts = s.execute("text.fonts", &json!({})).unwrap();
            let row = fonts.as_array().unwrap().iter().find(|f| f["family"] == FAMILY).unwrap();
            assert_eq!(row["missingGlyphs"], missing, "{text:?}: {row}");
        }
    }

    #[test]
    fn export_warns_when_a_style_is_drawn_in_another_style() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Hi", "font": "Source Sans 3", "style": "Black Wide"})).unwrap();
        let out = s.execute("document.export", &json!({"format": "pdf"})).unwrap();
        let warnings = out["warnings"].to_string();
        assert!(warnings.contains("Source Sans 3 Black Wide was drawn in Source Sans 3"), "{out}");
    }

    #[test]
    fn setting_type_in_a_font_it_cant_draw_warns() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let warning = |out: &Value| out["warning"].as_str().map(str::to_string);
        let made = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Hi", "font": "Source Sans 3", "style": "Black Wide"})).unwrap();
        assert!(warning(&made).is_some_and(|w| w.contains("Source Sans 3 Black Wide is drawn in Source Sans 3")), "{made}");
        let gone = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Gone", "font": "No Such Font Family"})).unwrap();
        let w = warning(&gone).unwrap_or_default();
        assert!(w.contains("No Such Font Family") && w.contains(vectorcraft_text::FALLBACK_FAMILY), "{gone}");
        let plain = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Fine", "font": "Source Sans 3", "style": "Semibold"})).unwrap();
        assert_eq!(warning(&plain), None, "{plain}");
        let id = plain["id"].as_u64().unwrap();
        let set = s.execute("text.setStyle", &json!({"ids": [id], "style": "Black Wide"})).unwrap();
        assert!(warning(&set).is_some_and(|w| w.contains("Source Sans 3 Black Wide is drawn in Source Sans 3")), "{set}");
        let back = s.execute("text.setStyle", &json!({"ids": [id], "style": "Bold"})).unwrap();
        assert_eq!(warning(&back), None, "{back}");
        // Only the font the command set: the other objects' substitutes aren't its to report.
        let size = s.execute("text.setStyle", &json!({"ids": [id], "size": 30})).unwrap();
        assert_eq!(warning(&size), None, "{size}");
        // Only the characters the command styles: with "Fi" in Black Wide, styling "ne" doesn't warn.
        let first = s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 2, "style": "Black Wide"})).unwrap();
        assert!(warning(&first).is_some_and(|w| w.contains("Source Sans 3 Black Wide is drawn in Source Sans 3")), "{first}");
        let rest = s.execute("text.setRangeStyle", &json!({"id": id, "start": 2, "end": 4, "font": "Source Sans 3"})).unwrap();
        assert_eq!(warning(&rest), None, "{rest}");
        let range = s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 2, "font": "No Such Font Family"})).unwrap();
        assert!(warning(&range).is_some_and(|w| w.contains("No Such Font Family")), "{range}");
        let replaced = s
            .execute(
                "text.replaceFont",
                &json!({"from": {"family": "No Such Font Family"}, "to": {"family": "Source Sans 3", "style": "Black Wide"}}),
            )
            .unwrap();
        assert!(warning(&replaced).is_some_and(|w| w.contains("Source Sans 3 Black Wide is drawn in Source Sans 3")), "{replaced}");
        // Empty type: the font set is the one the next characters typed get.
        let empty = s.execute("text.create", &json!({"x": 10, "y": 140, "text": ""})).unwrap()["id"].as_u64().unwrap();
        let set = s.execute("text.setStyle", &json!({"ids": [empty], "style": "Black Wide"})).unwrap();
        assert!(warning(&set).is_some_and(|w| w.contains("Black Wide")), "{set}");
        let range = s.execute("text.setRangeStyle", &json!({"id": empty, "font": "No Such Font Family"})).unwrap();
        assert!(warning(&range).is_some_and(|w| w.contains("No Such Font Family")), "{range}");
    }

    #[test]
    fn opened_documents_have_exact_text_bounds() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "WIDE TRACKED", "size": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.setStyle", &json!({"tracking": 400})).unwrap();
        let want = s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
        // Save and reopen: the cache isn't in the file, yet the bounds must match.
        let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
        let reopened = vectorcraft_format::load(&bytes).unwrap();
        let mut t = Session::new();
        t.add_document(reopened, None);
        let got = t.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
        assert!((got.width() - want.width()).abs() < 1e-6, "{got:?} vs {want:?}");
    }
}

mod tests {
    use super::*;

    /// Type › Options › Additional Fonts Folder (#683) adds its folder to the system font scan,
    /// trimmed; clearing it takes the folder out again.
    #[test]
    fn the_additional_fonts_folder_joins_the_font_scan() {
        if !crate::tests::in_own_process("cmd::fonts::tests::the_additional_fonts_folder_joins_the_font_scan") {
            return;
        }
        let mut s = Session::new();
        let dir = std::env::temp_dir().join("vectorcraft-fonts-folder-pref");
        s.execute("prefs.set", &json!({"key": "fontsFolder", "value": format!("  {}  ", dir.display())})).unwrap();
        assert_eq!(vectorcraft_text::user_font_dirs(), std::slice::from_ref(&dir));
        if !cfg!(target_arch = "wasm32") {
            assert!(vectorcraft_text::system_font_dirs().contains(&dir));
        }
        s.execute("prefs.set", &json!({"key": "fontsFolder", "value": ""})).unwrap();
        assert!(vectorcraft_text::user_font_dirs().is_empty() && !vectorcraft_text::system_font_dirs().contains(&dir));
    }

    #[test]
    fn list_flag_missing_replace_and_select() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let a = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Gone", "font": "No Such Font Family"})).unwrap()["id"].as_u64().unwrap();
        let list = s.execute("text.fonts", &json!({})).unwrap();
        let missing: Vec<&str> = list.as_array().unwrap().iter().filter(|f| f["missing"] == true).map(|f| f["family"].as_str().unwrap()).collect();
        assert_eq!(missing, ["No Such Font Family"]);
        assert_eq!(s.execute("select.font", &json!({"family": "No Such Font Family"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(b)]);
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "No Such Font Family"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(r["runs"], 1);
        let fams: Vec<String> =
            s.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().map(|f| f["family"].as_str().unwrap().to_string()).collect();
        assert_eq!(fams, ["Source Sans 3", "Source Serif 4"]);
        assert!(s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Nope"}})).is_err());
        let _ = a;
    }

    /// Select Text by Font leaves out hidden and locked text, and text inside a hidden or locked
    /// group or layer. Text on a visible, unlocked template layer is selected.
    #[test]
    fn select_font_skips_hidden_and_locked_text() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let text = |s: &mut Session, y: i32, font: &str| {
            s.execute("text.create", &json!({"x": 10, "y": y, "text": "Serif", "font": font})).unwrap()["id"].as_u64().unwrap()
        };
        let mut ids = vec![];
        for y in [20, 40, 60, 80, 100] {
            ids.push(text(&mut s, y, "Source Serif 4"));
        }
        // Inter is used only by hidden or locked text.
        let only_hidden = text(&mut s, 120, "Inter");
        for (id, group, cmd) in [
            (ids[1], false, "object.hide"),
            (ids[2], false, "object.lock"),
            (ids[3], true, "object.hide"),
            (ids[4], true, "object.lock"),
            (only_hidden, false, "object.hide"),
        ] {
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            if group {
                s.execute("object.group", &json!({})).unwrap();
            }
            s.execute(cmd, &json!({})).unwrap();
        }
        let mut layer_text = |props: &[Value]| {
            let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
            let id = text(&mut s, 140, "Source Serif 4");
            for p in props {
                let mut p = p.clone();
                p["id"] = json!(layer);
                s.execute("layer.setProps", &p).unwrap();
            }
            id
        };
        layer_text(&[json!({"visible": false})]);
        layer_text(&[json!({"locked": true})]);
        // Template on locks the layer; unlocking it makes its text selectable again.
        let template = layer_text(&[json!({"template": true}), json!({"locked": false})]);
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 2);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(ids[0]), NodeId(template)]);
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 0);
        assert!(s.doc().unwrap().selection.objects.is_empty());
    }

    /// Select Text by Font with an artboard scope takes the text on the artboards, as All on
    /// Active Artboard does: overlapping one, or centered on it, a straddling one included.
    #[test]
    fn select_font_in_artboards() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 200, "height": 200})).unwrap();
        s.execute("artboard.new", &json!({"x": 600, "y": 0, "width": 200, "height": 200})).unwrap();
        let text = |s: &mut Session, x: i32| {
            NodeId(s.execute("text.create", &json!({"x": x, "y": 50, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap())
        };
        let first = text(&mut s, 10);
        let straddling = text(&mut s, 180);
        let second = text(&mut s, 350);
        let third = text(&mut s, 650);
        let _off = text(&mut s, 1000);
        let select = |s: &mut Session, scope: Value| {
            s.execute("select.font", &json!({"family": "Source Serif 4", "scope": scope})).unwrap();
            s.doc().unwrap().selection.objects.clone()
        };
        assert_eq!(select(&mut s, json!({"artboards": [0]})), [first, straddling]);
        assert_eq!(select(&mut s, json!({"artboards": [1, 2]})), [second, third]);
        assert_eq!(select(&mut s, json!("document")).len(), 5);
        // The same objects All on Active Artboard takes.
        s.execute("select.allOnArtboard", &json!({"artboard": 0})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [first, straddling]);
        // Hidden text stays out.
        s.execute("select.set", &json!({"ids": [third.0]})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
        assert_eq!(select(&mut s, json!({"artboards": [1, 2]})), [second]);
        for bad in [json!({"artboards": [3]}), json!({"artboards": []}), json!({"artboards": ["x"]}), json!({"pages": [0]}), json!("all"), json!(7)] {
            assert!(s.execute("select.font", &json!({"family": "Source Serif 4", "scope": bad})).is_err(), "{bad}");
        }
    }

    /// Select Text by Font refuses a `scope.artboards` entry that is not a whole number, naming the
    /// parameter, before it looks at the artboards, and leaves the selection as it was; a whole
    /// number past the last artboard is `no such artboard`.
    #[test]
    fn select_font_refuses_artboards_that_are_not_whole_numbers() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 200, "height": 200})).unwrap();
        let text = |s: &mut Session, x: i32| {
            NodeId(s.execute("text.create", &json!({"x": x, "y": 50, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap())
        };
        let first = text(&mut s, 10);
        let second = text(&mut s, 350);
        let run =
            |s: &mut Session, artboards: Value| s.execute("select.font", &json!({"family": "Source Serif 4", "scope": {"artboards": artboards}}));
        let malformed = "invalid parameters for `select.font`: `scope.artboards` must contain whole numbers";
        for (artboards, want) in [
            (json!(["1"]), malformed),
            (json!([-1]), malformed),
            (json!([1.5]), malformed),
            (json!([true]), malformed),
            (json!([null]), malformed),
            (json!([9, "1"]), malformed),
            (json!([9]), "no such artboard"),
            (json!([1, 9]), "no such artboard"),
        ] {
            s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
            assert_eq!(run(&mut s, artboards.clone()).unwrap_err().to_string(), want, "{artboards}");
            assert_eq!(s.doc().unwrap().selection.objects, [first], "{artboards}");
        }
        run(&mut s, json!([1, 1])).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, [second]);
    }

    /// Select Text by Font with a layer scope takes the text in the layers, their sublayers
    /// included, and still leaves out hidden and locked text.
    #[test]
    fn select_font_in_layers() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let text = |s: &mut Session, y: i32| {
            NodeId(s.execute("text.create", &json!({"x": 10, "y": y, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap())
        };
        let first_layer = s.doc().unwrap().doc.layers[0].id;
        let a = text(&mut s, 20);
        let second_layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let b = text(&mut s, 40);
        let sub = s.execute("layer.newSublayer", &json!({"parent": second_layer})).unwrap()["id"].as_u64().unwrap();
        s.execute("layer.setCurrent", &json!({"id": sub})).unwrap();
        let in_sub = text(&mut s, 60);
        let locked = text(&mut s, 80);
        s.execute("select.set", &json!({"ids": [locked.0]})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        let select = |s: &mut Session, layers: Value| {
            s.execute("select.font", &json!({"family": "Source Serif 4", "scope": {"layers": layers}})).unwrap();
            let mut v = s.doc().unwrap().selection.objects.clone();
            v.sort();
            v
        };
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.ancestry(in_sub).unwrap()[1], NodeId(sub), "the text is in the sublayer");
        assert_eq!(select(&mut s, json!([first_layer.0])), [a]);
        assert_eq!(select(&mut s, json!([second_layer])), [b, in_sub]);
        assert_eq!(select(&mut s, json!([sub])), [in_sub]);
        assert_eq!(select(&mut s, json!([first_layer.0, sub])), [a, in_sub]);
        // Not a layer: an error, the selection as it was.
        assert!(s.execute("select.font", &json!({"family": "Source Serif 4", "scope": {"layers": [a.0]}})).is_err());
        assert!(s.execute("select.font", &json!({"family": "Source Serif 4", "scope": {"layers": [u64::MAX]}})).is_err());
        assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
    }

    /// A symbol instance whose art uses the font is selected when the instance is in scope.
    #[test]
    fn select_font_scope_takes_symbol_instances_in_it() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 200, "height": 200})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [id]})).unwrap();
        let instance = s.doc().unwrap().selection.objects[0];
        let select = |s: &mut Session, i: u64| {
            s.execute("select.font", &json!({"family": "Source Serif 4", "scope": {"artboards": [i]}})).unwrap()["count"].clone()
        };
        assert_eq!(select(&mut s, 0), 1);
        assert_eq!(s.doc().unwrap().selection.objects, [instance]);
        assert_eq!(select(&mut s, 1), 0);
    }
}
