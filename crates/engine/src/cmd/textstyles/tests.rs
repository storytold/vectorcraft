use super::*;

mod follow_normal;
mod paragraph_characters;

include!("../../tests/support/cmd/textstyles/tests.rs");

#[test]
fn a_style_can_replace_or_clear_the_fonts_optional_selectors() {
    let before = CharStyle {
        font_family: "Old".into(),
        font_version: Some("Old version".into()),
        font_postscript: Some("Old-Regular".into()),
        font_axes: [("wght".into(), 600.0)].into(),
        ..CharStyle::default()
    };
    let attrs = json!({"font_family": "Old", "font_version": null, "font_postscript": null, "fontAxes": {}});
    let apply = |attrs: &Value| {
        let attrs = attrs.as_object().unwrap();
        let styled = with_attrs(&before, attrs, "charStyle.apply").unwrap();
        font_change(&before, styled, attrs)
    };
    let cleared = apply(&attrs);
    assert_eq!(cleared.font_version, None);
    assert_eq!(cleared.font_postscript, None);
    assert!(cleared.font_axes.is_empty());
    let replaced = apply(&json!({"font_family": "New", "font_postscript": "New-Custom"}));
    assert_eq!(replaced.font_postscript.as_deref(), Some("New-Custom"));
}

/// `charStyle.edit` and `paraStyle.edit` give a Normal style that was never redefined its first definition, in one
/// undo step: the type set in it takes the new attributes and keeps its overrides. The Normal style keeps its name,
/// and an edit that changes nothing records no undo step.
#[test]
fn style_options_edit_defines_a_normal_style_in_one_undo_step() {
    let (mut s, id) = session_with_text("One\nTwo");
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "size": 30.0})).unwrap();
    s.execute("text.setFormat", &json!({"id": id, "start": 4, "end": 4, "leftIndent": 20.0})).unwrap();
    for (command, normal, attrs) in [
        ("charStyle.edit", NORMAL_CHAR, json!({"size": 18.0, "tracking": 40.0})),
        ("paraStyle.edit", NORMAL_PARA, json!({"left_indent": 12.0, "space_before": 6.0})),
    ] {
        assert!(Kind::Char.defs(&s.doc().unwrap().doc).iter().chain(Kind::Para.defs(&s.doc().unwrap().doc)).all(|d| d.name != normal));
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        s.execute(command, &json!({"name": normal, "to": normal, "attrs": attrs})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{command}: one undo step");
        let d = &s.doc().unwrap().doc;
        let defs = if command == "charStyle.edit" { &d.char_styles } else { &d.para_styles };
        assert_eq!(defs.iter().find(|def| def.name == normal).map(|def| json!(def.attrs)), Some(attrs.clone()), "{command}: the definition");
        let changed = s.doc().unwrap().doc.clone();
        s.execute(command, &json!({"name": normal, "to": normal, "attrs": attrs})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{command}: the same attributes record nothing");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "{command}: undo");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, changed, "{command}: redo");
    }
    let r = runs(&s, id);
    assert_eq!(
        r.iter().map(|r| (r.style.style_name.as_deref(), r.style.size, r.style.tracking)).collect::<Vec<_>>(),
        [(None, 18.0, 40.0), (None, 30.0, 40.0)],
        "the type in Normal takes the new size and tracking and keeps its own size"
    );
    let p = paras(&s, id);
    assert_eq!(
        p.iter().map(|p| (p.style_name.as_deref(), p.left_indent, p.space_before)).collect::<Vec<_>>(),
        [(None, 12.0, 6.0), (None, 20.0, 6.0)],
        "the paragraphs in Normal take the new indent and space and keep their own indent"
    );
}

/// New Character Style and New Paragraph Style trim the name they are given, as a rename
/// trims `to`; the trimmed name is the one compared with the styles there are.
#[test]
fn new_styles_trim_their_names_as_a_rename_does() {
    let (mut s, _) = session_with_text("Body text");
    for p in ["charStyle", "paraStyle"] {
        assert_eq!(s.execute(&format!("{p}.new"), &json!({"name": "  Body \t"})).unwrap()["name"], "Body", "{p}");
        let list = s.execute(&format!("{p}.list"), &json!({})).unwrap();
        let names: Vec<&str> = list["styles"].as_array().unwrap().iter().filter_map(|x| x["name"].as_str()).collect();
        assert_eq!(names[1..], ["Body"], "{p}");
        let e = s.execute(&format!("{p}.new"), &json!({"name": " Body"})).unwrap_err().to_string();
        assert!(e.contains("a style named `Body` already exists"), "{p}: {e}");
        let e = s.execute(&format!("{p}.new"), &json!({"name": " \t "})).unwrap_err().to_string();
        assert!(e.contains("give the style a name"), "{p}: {e}");
        assert_eq!(s.execute(&format!("{p}.duplicate"), &json!({"name": "Body"})).unwrap()["name"], "Body copy", "{p}");
    }
    // A style whose name has spaces around it, as a saved file can hold, is copied under the
    // trimmed name, numbered past the copies there are.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).char_styles.push(TextStyleDef::new(" Old ", Map::new()));
    s.execute("charStyle.new", &json!({"name": "Old copy"})).unwrap();
    assert_eq!(s.execute("charStyle.duplicate", &json!({"name": " Old "})).unwrap()["name"], "Old copy 2");
}

/// A saved document whose character and paragraph styles are `char` and `para` (name, attrs),
/// stored as they are, as `charStyle.load`'s `dataBase64`.
fn styles_file(char: &[(&str, Value)], para: &[(&str, Value)]) -> String {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let defs = |v: &[(&str, Value)]| v.iter().map(|(n, a)| TextStyleDef::new(*n, a.as_object().cloned().unwrap_or_default())).collect::<Vec<_>>();
    d.char_styles = defs(char).into();
    d.para_styles = defs(para).into();
    vectorcraft_format::base64_encode(&vectorcraft_format::save(&d, false))
}

/// The attributes of the style `Body` of each kind, as a file that writes its numbers whole stores
/// them.
fn whole_number_styles() -> (Value, Value) {
    (json!({"size": 20, "stroke_width": 2}), json!({"left_indent": 12, "tabs": [{"position": 36, "align": "left", "alignOn": "."}]}))
}

/// An opened file with type in the character and paragraph styles `Body` ([`whole_number_styles`]).
fn opened_with_whole_numbers() -> (Session, u64) {
    let (char, para) = whole_number_styles();
    let (mut s, id) = session_with_text("Title");
    for (p, attrs) in [("charStyle", &char), ("paraStyle", &para)] {
        s.execute(&format!("{p}.new"), &json!({"name": "Body", "attrs": attrs})).unwrap();
        s.execute(&format!("{p}.apply"), &json!({"name": "Body", "id": id})).unwrap();
    }
    let mut d = (*s.doc().unwrap().doc).clone();
    d.char_styles[0].attrs = char.as_object().unwrap().clone();
    d.para_styles[0].attrs = para.as_object().unwrap().clone();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&d, false));
    s.execute("document.open", &json!({"name": "whole.vectorcraft", "dataBase64": data})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!((json!(d.char_styles[0].attrs), json!(d.para_styles[0].attrs)), (char, para), "the file's styles open as saved");
    (s, id)
}

/// A style of an opened file that stores its numbers whole (`2`, not `2.0`) is the style its type
/// has: the type follows a changed and a removed attribute, giving the style the values it has
/// records no undo step, and loading the same style again adds none.
#[test]
fn a_files_whole_numbers_match_the_type_in_its_styles() {
    let (mut s, id) = opened_with_whole_numbers();
    let undo = s.doc().unwrap().history.undo.len();
    let (char, para) = whole_number_styles();
    for (p, attrs) in [("charStyle", &char), ("paraStyle", &para)] {
        s.execute(&format!("{p}.setAttrs"), &json!({"name": "Body", "attrs": attrs})).unwrap();
        s.execute(&format!("{p}.edit"), &json!({"name": "Body", "to": "Body", "attrs": attrs})).unwrap();
        let file = [("Body", attrs.clone())];
        let r = s.execute(&format!("{p}.load"), &json!({"dataBase64": styles_file(&file, &file), "name": "Other.vectorcraft"}));
        assert_eq!(r.unwrap(), json!({"added": [], "existing": ["Body"], "skipped": []}), "{p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{p}: the style has these values");
    }
    s.execute("charStyle.setAttrs", &json!({"name": "Body", "attrs": {"size": 20, "stroke_width": 5}})).unwrap();
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "attrs": {"left_indent": 30, "tabs": []}})).unwrap();
    let style = &runs(&s, id)[0].style;
    assert_eq!((style.size, style.stroke_width), (20.0, 5.0));
    let para = &paras(&s, id)[0];
    assert_eq!((para.left_indent, para.tabs.len()), (30.0, 0));

    let (mut s, id) = opened_with_whole_numbers();
    s.execute("charStyle.setAttrs", &json!({"name": "Body", "attrs": {"size": 20}})).unwrap();
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "attrs": {}})).unwrap();
    let style = &runs(&s, id)[0].style;
    assert_eq!((style.size, style.stroke_width), (20.0, CharStyle::default().stroke_width));
    let para = &paras(&s, id)[0];
    assert_eq!((para.left_indent, para.tabs.len()), (0.0, 0));
}

/// A paragraph style whose file stores a count as `6.0` does not read; giving it the same count, or
/// loading a good style of its name, does not take it for the good style.
#[test]
fn a_style_that_does_not_read_is_not_the_same_style() {
    let good = json!({"hyphenation": {"words_longer_than": 6}});
    let (mut s, id) = session_with_text("Title");
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": good})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).para_styles[0].attrs["hyphenation"]["words_longer_than"] = json!(6.0);
    let apply = json!({"name": "Body", "id": id});
    assert!(s.execute("paraStyle.apply", &apply).is_err(), "the count does not read");
    let data = styles_file(&[], &[("Body", good.clone())]);
    let r = s.execute("paraStyle.load", &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
    assert_eq!(r["added"], json!(["Body 2"]));
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "attrs": good})).unwrap();
    s.execute("paraStyle.apply", &apply).unwrap();
    assert_eq!(paras(&s, id)[0].hyphenation.words_longer_than, 6);
}

/// A style that sets a font and its Variable Font settings keeps them for its type when a file
/// stores a setting as a whole number.
#[test]
fn a_font_change_keeps_whole_number_variable_font_settings() {
    let before = CharStyle::default();
    let st = CharStyle { font_family: "Two".into(), font_axes: [("wght".to_string(), 600.0)].into(), ..before.clone() };
    let kept = |attrs: Value| font_change(&before, st.clone(), attrs.as_object().unwrap()).font_axes.get("wght").copied();
    assert_eq!(kept(json!({"font_family": "Two", "fontAxes": {"wght": 600}})), Some(600.0));
    assert_eq!(kept(json!({"font_family": "Two", "fontAxes": {"wght": 700}})), None);
}

/// Load Character Styles and Load Paragraph Styles copy the other document's styles of their kind
/// after the document's own, in one undo step. A style with the same attributes as the style here
/// of its name, or of its name with a number, is not added again; any other gets the first free of
/// those names, and the style here and the type using it keep their attributes. The file's Normal
/// style is not loaded, and a style whose attributes do not read, or whose name is empty, is
/// skipped.
#[test]
fn styles_load_from_another_document_in_one_step() {
    for p in ["charStyle", "paraStyle"] {
        let (mut s, id) = session_with_text("Title");
        let normal = if p == "charStyle" { NORMAL_CHAR } else { NORMAL_PARA };
        let key = if p == "charStyle" { "size" } else { "space_after" };
        let size = |v: f64| Value::Object(Map::from_iter([(key.to_string(), json!(v))]));
        for (n, v) in [("Body", 12.0), ("Accent", 9.0), ("Accent 2", 1.0)] {
            s.execute(&format!("{p}.new"), &json!({"name": n, "attrs": size(v)})).unwrap();
        }
        s.execute(&format!("{p}.apply"), &json!({"name": "Accent", "id": id})).unwrap();
        let file =
            [("Body", size(12.0)), ("Accent", size(20.0)), ("Fresh", size(5.0)), (normal, size(30.0)), ("Bad", json!({"nope": 1})), (" ", size(2.0))];
        let data = styles_file(&file, &file);
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let r = s.execute(&format!("{p}.load"), &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
        assert_eq!(r, json!({"added": ["Accent 3", "Fresh"], "existing": ["Body"], "skipped": ["Bad", " "]}), "{p}");
        assert_eq!(listed(&mut s, p), [normal, "Body", "Accent", "Accent 2", "Accent 3", "Fresh"], "{p}");
        let d = s.doc().unwrap().doc.clone();
        let attrs = |name: &str| super::style_attrs(&d, p == "paraStyle", name).map(Value::Object);
        assert_eq!((attrs("Accent"), attrs("Accent 3"), attrs(normal)), (Some(size(9.0)), Some(size(20.0)), Some(json!({}))), "{p}");
        // The other kind and the type are as they were.
        let (other, mine) = if p == "charStyle" { (&d.para_styles, &d.char_styles) } else { (&d.char_styles, &d.para_styles) };
        let (other_before, mine_before) =
            if p == "charStyle" { (&before.para_styles, &before.char_styles) } else { (&before.char_styles, &before.para_styles) };
        assert_eq!((other, &mine[..mine_before.len()]), (other_before, &mine_before[..]), "{p}");
        assert_eq!(d.node(NodeId(id)), before.node(NodeId(id)), "{p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{p}");
        // Loading the same file again adds nothing and makes no undo step.
        let again = s.execute(&format!("{p}.load"), &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
        assert_eq!(again["added"], json!([]), "{p}");
        assert_eq!(again["existing"], json!(["Body", "Accent 3", "Fresh"]), "{p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{p}");
        let undone = s.execute("edit.undo", &json!({})).unwrap()["undone"].clone();
        assert_eq!(undone, if p == "charStyle" { "Load Character Styles" } else { "Load Paragraph Styles" });
        assert_eq!(s.doc().unwrap().doc, before, "{p}");
    }
}

/// Load All Styles loads both kinds in one undo step, from a path too; a file that does not open,
/// or no file, loads nothing.
#[test]
fn load_all_styles_loads_both_kinds_in_one_step() {
    let (mut s, _) = session_with_text("Title");
    let data = styles_file(&[("Lead", json!({"size": 30.0}))], &[("Centered", json!({"justify": "Center"}))]);
    let dir = std::env::temp_dir().join(format!("vc-load-styles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Other.vectorcraft");
    std::fs::write(&path, vectorcraft_format::base64_decode(&data).unwrap()).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for bad in [json!({}), json!({"data": "not a document", "name": "x.vectorcraft"}), json!({"dataBase64": "!"})] {
        assert!(s.execute("textStyle.loadAll", &bad).is_err(), "{bad}");
    }
    let r = s.execute("textStyle.loadAll", &json!({"path": path.to_string_lossy()})).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    let one = |name: &str| json!({"added": [name], "existing": [], "skipped": []});
    assert_eq!(r, json!({"charStyles": one("Lead"), "paraStyles": one("Centered")}));
    assert_eq!(listed(&mut s, "charStyle"), [NORMAL_CHAR, "Lead"]);
    assert_eq!(listed(&mut s, "paraStyle"), [NORMAL_PARA, "Centered"]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], "Load All Styles");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A loaded character style whose size, scale, leading, shift, warichu Line Gap, stroke width or
/// miter limit, tracking, kerning or rotation is out of the range `charStyle.new` takes is skipped.
#[test]
fn loaded_styles_out_of_range_are_skipped() {
    let (mut s, _) = session_with_text("Title");
    let file = [
        ("Huge", json!({"size": 2000.0})),
        ("Flat", json!({"h_scale": 0.5})),
        ("Shifted", json!({"baseline_shift": 5000.0})),
        ("Thick", json!({"stroke_width": -2.0})),
        ("Gapped", json!({"warichuGap": 500.0})),
        ("Spun", json!({"rotation": 720.0})),
        ("Tracked", json!({"tracking": 50000.0})),
        ("Kerned", json!({"kerning": -5000.0})),
        ("Before", json!({"kerningBefore": 50000.0})),
        ("Mitered", json!({"stroke_miter_limit": 0.5})),
        ("Fine", json!({"size": 12.0, "h_scale": 50.0})),
    ];
    let data = styles_file(&file, &[]);
    let r = s.execute("charStyle.load", &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
    let skipped = ["Huge", "Flat", "Shifted", "Thick", "Gapped", "Spun", "Tracked", "Kerned", "Before", "Mitered"];
    assert_eq!(r, json!({"added": ["Fine"], "existing": [], "skipped": skipped}));
    assert_eq!(listed(&mut s, "charStyle"), [NORMAL_CHAR, "Fine"]);
}

/// Saves out-of-range opacities in both kinds of named style.
fn file_with_invalid_style_opacities(d: &Document) -> String {
    let mut d = d.clone();
    let attrs = || json!({"fill_opacity": -0.2, "stroke_opacity": 1.2}).as_object().unwrap().clone();
    d.char_styles.push(TextStyleDef::new("Invalid Character", attrs()));
    d.para_styles.push(TextStyleDef { char_attrs: attrs(), ..TextStyleDef::new("Invalid Paragraph", Map::new()) });
    d.char_styles.push(TextStyleDef::new("Valid Character", Map::new()));
    d.para_styles.push(TextStyleDef::new("Valid Paragraph", Map::new()));
    vectorcraft_format::base64_encode(&vectorcraft_format::save(&d, false))
}

/// The style repair also applies to characters styled after the document opens.
#[test]
fn opened_named_styles_apply_clamped_character_opacities() {
    for (kind, name) in [("charStyle", "Invalid Character"), ("paraStyle", "Invalid Paragraph")] {
        let (mut s, id) = session_with_text("Title");
        let data = file_with_invalid_style_opacities(&s.doc().unwrap().doc);
        s.execute("document.open", &json!({"name": "Styles.vectorcraft", "dataBase64": data})).unwrap();
        let d = &s.doc().unwrap().doc;
        let attrs = if kind == "charStyle" {
            &d.char_styles.iter().find(|st| st.name == name).unwrap().attrs
        } else {
            &d.para_styles.iter().find(|st| st.name == name).unwrap().char_attrs
        };
        assert_eq!((attrs["fill_opacity"].as_f64(), attrs["stroke_opacity"].as_f64()), (Some(0.0), Some(1.0)));
        s.execute(&format!("{kind}.apply"), &json!({"name": name, "id": id, "clearOverrides": true})).unwrap();
        let st = &runs(&s, id)[0].style;
        assert_eq!((st.fill_opacity, st.stroke_opacity), (0.0, 1.0));
    }
}

/// Styles loaded from another file come in with their character opacities in range.
#[test]
fn loaded_named_styles_have_their_character_opacities_in_range() {
    let (mut s, _) = session_with_text("Title");
    let data = file_with_invalid_style_opacities(&s.doc().unwrap().doc);
    s.execute("textStyle.loadAll", &json!({"name": "Styles.vectorcraft", "dataBase64": data})).unwrap();
    let d = &s.doc().unwrap().doc;
    let ch = &d.char_styles.iter().find(|st| st.name == "Invalid Character").unwrap().attrs;
    let para = &d.para_styles.iter().find(|st| st.name == "Invalid Paragraph").unwrap().char_attrs;
    for attrs in [ch, para] {
        assert_eq!((attrs["fill_opacity"].as_f64(), attrs["stroke_opacity"].as_f64()), (Some(0.0), Some(1.0)));
    }
}

/// A loaded style brings the pattern it paints with, renamed when the document has another pattern
/// of that name, as Paste brings it; a global color whose name the document gives another color
/// is the document's.
#[test]
fn loaded_styles_bring_the_patterns_and_swatches_they_paint_with() {
    // A pattern "Dots" made from a `size` square, a global "Ink", and type painted with each.
    let painted = |size: f64, ink: &str| {
        let (mut s, id) = session_with_text("Dots");
        let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": size, "height": size})).unwrap()["id"].clone();
        s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [square]})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ink", "color": ink, "global": true})).unwrap();
        (s, id)
    };
    let (mut src, id) = painted(10.0, "#3366cc");
    src.execute("select.set", &json!({"ids": [id]})).unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [id]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Patterned", "id": id})).unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Ink", "ids": [id]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Inked", "id": id})).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&src.doc().unwrap().doc, false));
    let (mut s, id) = painted(30.0, "#ff0000");
    let r = s.execute("charStyle.load", &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
    assert_eq!(r["added"], json!(["Patterned", "Inked"]));
    let d = s.doc().unwrap().doc.clone();
    let fill = |name: &str| super::style_attrs(&d, false, name).unwrap()["fill"].to_string();
    assert!(d.pattern("Dots 2").is_some() && fill("Patterned").contains("\"Dots 2\""), "{}", fill("Patterned"));
    assert!(fill("Inked").contains("\"Ink\"") && d.swatch("Ink 2").is_none(), "{}", fill("Inked"));
    s.execute("charStyle.apply", &json!({"name": "Patterned", "id": id})).unwrap();
    assert!(matches!(&runs(&s, id)[0].style.fill, vectorcraft_color::Paint::Pattern { pattern, .. } if pattern == "Dots 2"));
}

/// A loaded style that paints with a pattern whose type is set in that same style still paints
/// with the pattern when the pattern comes in under a free name ("Dots 2"). The commands refuse to
/// make that loop, so the source is a document edited directly, as a file may hold it.
#[test]
fn a_style_and_the_pattern_that_uses_it_load_together() {
    let (mut src, id) = session_with_text("Tile");
    src.execute("charStyle.new", &json!({"name": "Accent", "attrs": {"kerning": 40}})).unwrap();
    src.execute("charStyle.apply", &json!({"name": "Accent", "id": id})).unwrap();
    src.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [id]})).unwrap();
    let other = src.execute("text.create", &json!({"x": 10, "y": 90, "text": "B"})).unwrap()["id"].as_u64().unwrap();
    src.execute("charStyle.apply", &json!({"name": "Accent", "id": other})).unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [other]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Painted", "id": other})).unwrap();
    let mut source = (*src.doc().unwrap().doc).clone();
    let painted = source.char_styles.iter().find(|s| s.name == "Painted").unwrap().attrs.clone();
    source.char_styles.retain(|s| s.name != "Painted");
    source.char_styles.iter_mut().find(|s| s.name == "Accent").unwrap().attrs = painted;
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    let fill = |s: &Session, name: &str| super::style_attrs(&s.doc().unwrap().doc, false, name).unwrap()["fill"].to_string();
    let source_fill = super::style_attrs(&source, false, "Accent").unwrap()["fill"].to_string();
    assert!(source_fill.contains("\"Dots\""), "{source_fill}");
    let (mut s, _) = session_with_text("X");
    let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [square]})).unwrap();
    let load = json!({"dataBase64": data, "name": "Other.vectorcraft"});
    s.execute("charStyle.load", &load).unwrap();
    assert!(s.doc().unwrap().doc.pattern("Dots 2").is_some());
    assert!(fill(&s, "Accent").contains("\"Dots 2\""), "{}", fill(&s, "Accent"));
    // Loaded again, the two are found under those names, and nothing is added.
    let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let r = s.execute("charStyle.load", &load).unwrap();
    assert_eq!(r["added"], json!([]), "{r}");
    assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), (doc, undo));
}

/// A style and the pattern it paints with, whose type is set in that style, are both added when
/// the document has a style of that name and attributes but another pattern of that name: the
/// copy of the style paints with the copy of the pattern, and a second load adds nothing. A loop the
/// document has is used under the names it has together.
#[test]
fn a_style_in_a_loop_is_not_matched_to_a_style_that_paints_with_another_pattern() {
    let (mut src, id) = session_with_text("Tile");
    src.execute("charStyle.new", &json!({"name": "Accent", "attrs": {"kerning": 40}})).unwrap();
    src.execute("charStyle.apply", &json!({"name": "Accent", "id": id})).unwrap();
    src.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [id]})).unwrap();
    let other = src.execute("text.create", &json!({"x": 10, "y": 90, "text": "B"})).unwrap()["id"].as_u64().unwrap();
    src.execute("charStyle.apply", &json!({"name": "Accent", "id": other})).unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [other]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Painted", "id": other})).unwrap();
    let mut source = (*src.doc().unwrap().doc).clone();
    let painted = source.char_styles.iter().find(|s| s.name == "Painted").unwrap().attrs.clone();
    source.char_styles.retain(|s| s.name != "Painted");
    source.char_styles.iter_mut().find(|s| s.name == "Accent").unwrap().attrs = painted.clone();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    let (mut s, _) = session_with_text("X");
    let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [square]})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.char_styles.push(TextStyleDef::new("Accent", painted));
    let load = json!({"dataBase64": data, "name": "Other.vectorcraft"});
    let r = s.execute("charStyle.load", &load).unwrap();
    assert_eq!(r["added"], json!(["Accent 2"]), "{r}");
    let d = s.doc().unwrap().doc.clone();
    let fill = |name: &str| super::style_attrs(&d, false, name).unwrap()["fill"].to_string();
    assert!(fill("Accent").contains("\"Dots\"") && fill("Accent 2").contains("\"Dots 2\""), "{} {}", fill("Accent"), fill("Accent 2"));
    let NodeKind::Text(text) = &d.pattern("Dots 2").unwrap().art[0].kind else { panic!("pattern art should be type") };
    assert_eq!(text.runs[0].style.style_name.as_deref(), Some("Accent 2"));
    let r = s.execute("charStyle.load", &load).unwrap();
    assert_eq!(r["added"], json!([]), "{r}");
    assert_eq!(s.doc().unwrap().doc, d);
    // With the loop's style renamed "Accent 3" and an "Accent 2" listed before it that also paints
    // with "Dots 2", the loop is still found as "Accent 3" and "Dots 2", the names it has together.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let at = doc.char_styles.iter().position(|c| c.name == "Accent 2").unwrap();
    doc.char_styles[at].name = "Accent 3".into();
    let copy = TextStyleDef::new("Accent 2", doc.char_styles[at].attrs.clone());
    doc.char_styles.insert(at, copy);
    let tile = doc.patterns.iter_mut().find(|p| p.name == "Dots 2").unwrap();
    let NodeKind::Text(text) = &mut std::sync::Arc::make_mut(&mut tile.art[0]).kind else { panic!("pattern art should be type") };
    text.runs[0].style.style_name = Some("Accent 3".into());
    let d = s.doc().unwrap().doc.clone();
    let r = s.execute("charStyle.load", &load).unwrap();
    assert_eq!(r, json!({"added": [], "existing": ["Accent 3"], "skipped": []}));
    assert_eq!(s.doc().unwrap().doc, d);
}

/// Load Character Styles brings the paragraph style that type in a loaded style's pattern is set
/// in, renamed when the document has another style of that name, without listing it in the reply.
#[test]
fn loaded_pattern_type_keeps_its_paragraph_style() {
    let (mut src, id) = session_with_text("Tile");
    src.execute("paraStyle.new", &json!({"name": "Centered", "attrs": {"justify": "Center"}})).unwrap();
    src.execute("paraStyle.apply", &json!({"name": "Centered", "id": id})).unwrap();
    src.execute("object.pattern.make", &json!({"name": "Tiles", "edit": false, "ids": [id]})).unwrap();
    let other = src.execute("text.create", &json!({"x": 10, "y": 90, "text": "B"})).unwrap()["id"].as_u64().unwrap();
    src.execute("paint.setFill", &json!({"swatch": "Tiles", "ids": [other]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Tiled", "id": other})).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&src.doc().unwrap().doc, false));
    let (mut s, _) = session_with_text("X");
    s.execute("paraStyle.new", &json!({"name": "Centered", "attrs": {"justify": "Right"}})).unwrap();
    let load = json!({"dataBase64": data, "name": "Other.vectorcraft"});
    let r = s.execute("charStyle.load", &load).unwrap();
    assert_eq!(r, json!({"added": ["Tiled"], "existing": [], "skipped": []}));
    let d = s.doc().unwrap().doc.clone();
    assert_eq!(listed(&mut s, "paraStyle"), [NORMAL_PARA, "Centered", "Centered 2"]);
    assert_eq!(super::style_attrs(&d, true, "Centered 2").map(Value::Object), Some(json!({"justify": "Center"})));
    let NodeKind::Text(text) = &d.pattern("Tiles").unwrap().art[0].kind else { panic!("pattern art should be type") };
    assert_eq!(text.para_styles().filter_map(|p| p.style_name.as_deref()).collect::<Vec<_>>(), ["Centered 2"]);
    // Loaded again, nothing is added.
    let r = s.execute("charStyle.load", &load).unwrap();
    assert_eq!(r["added"], json!([]), "{r}");
    assert_eq!(s.doc().unwrap().doc, d);
}

/// A pattern whose tile paints with itself is found under its renamed copy on a second load.
#[test]
fn self_referencing_pattern_is_not_added_again() {
    let (mut src, id) = session_with_text("Patterned");
    let square = src.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
    src.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [square]})).unwrap();
    let tile = src.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
    src.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [tile]})).unwrap();
    let art = src.doc().unwrap().doc.node(NodeId(tile.as_u64().unwrap())).unwrap().clone();
    assert!(art.appearance.items.iter().any(|item| matches!(item.paint(), vectorcraft_color::Paint::Pattern { pattern, .. } if pattern == "Dots")));
    let mut source = (*src.doc().unwrap().doc).clone();
    source.patterns.iter_mut().find(|p| p.name == "Dots").unwrap().art = vec![std::sync::Arc::new(art)];
    src.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [id]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Patterned", "id": id})).unwrap();
    source.char_styles = src.doc().unwrap().doc.char_styles.clone();
    assert!(super::style_attrs(&source, false, "Patterned").unwrap()["fill"].to_string().contains("\"Dots\""));
    let (mut dst, _) = session_with_text("X");
    let different = dst.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
    dst.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [different]})).unwrap();
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    assert!(dst.doc().unwrap().doc.pattern("Dots 2").is_some());
    assert!(
        dst.doc().unwrap().doc.pattern("Dots 2").unwrap().art[0]
            .appearance
            .items
            .iter()
            .any(|item| matches!(item.paint(), vectorcraft_color::Paint::Pattern { pattern, .. } if pattern == "Dots 2"))
    );
    let before = dst.doc().unwrap().doc.clone();
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    let (again, _) = super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    assert!(again.iter().all(|s| !s.added));
    assert_eq!(dst.doc().unwrap().doc, before);
}

/// Patterns whose tiles each paint with themselves are matched one loop at a time: nine of them,
/// each in the document under its name with other art and as the copy an earlier load added,
/// are found under those copies, and a second load adds nothing.
#[test]
fn separate_self_referencing_patterns_are_not_added_again() {
    let (mut src, id) = session_with_text("Patterned");
    let mut tiles = vec![];
    for k in 0..9 {
        let name = format!("Dots{k}");
        let square = src.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
        src.execute("object.pattern.make", &json!({"name": name, "edit": false, "ids": [square]})).unwrap();
        let tile = src.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
        src.execute("paint.setFill", &json!({"swatch": name, "ids": [tile]})).unwrap();
        tiles.push((name.clone(), src.doc().unwrap().doc.node(NodeId(tile.as_u64().unwrap())).unwrap().clone()));
        src.execute("paint.setFill", &json!({"swatch": name, "ids": [id]})).unwrap();
        src.execute("charStyle.new", &json!({"name": format!("Patterned{k}"), "id": id})).unwrap();
    }
    let mut source = (*src.doc().unwrap().doc).clone();
    for (name, art) in tiles {
        source.patterns.iter_mut().find(|p| p.name == name).unwrap().art = vec![std::sync::Arc::new(art)];
    }
    let (mut dst, _) = session_with_text("X");
    for k in 0..9 {
        let different = dst.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
        dst.execute("object.pattern.make", &json!({"name": format!("Dots{k}"), "edit": false, "ids": [different]})).unwrap();
    }
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    for k in 0..9 {
        assert!(dst.doc().unwrap().doc.pattern(&format!("Dots{k} 2")).is_some(), "{k}");
    }
    let before = dst.doc().unwrap().doc.clone();
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    let (again, _) = super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    assert!(again.iter().all(|s| !s.added));
    assert_eq!(dst.doc().unwrap().doc.patterns.len(), before.patterns.len());
    assert_eq!(dst.doc().unwrap().doc, before);
    // With one loop's pattern gone from the document, the others are still found.
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    target.patterns.retain(|p| !p.name.starts_with("Dots8"));
    let left = target.patterns.len();
    let (third, _) = super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    assert_eq!(dst.doc().unwrap().doc.patterns.len(), left + 1);
    assert!(third.iter().filter(|s| s.name != "Patterned8" && !s.name.starts_with("Patterned8 ")).all(|s| !s.added));
}

/// Nine patterns whose tiles each paint with the next one, the last with the first, in the
/// document under their names with other art and as the copies an earlier load added, are found
/// under those copies, and a second load adds nothing.
#[test]
fn a_long_loop_of_patterns_is_not_added_again() {
    let (mut src, id) = session_with_text("Patterned");
    for k in 0..9 {
        let square = src.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
        src.execute("object.pattern.make", &json!({"name": format!("Dots{k}"), "edit": false, "ids": [square]})).unwrap();
    }
    let mut tiles = vec![];
    for k in 0..9 {
        let tile = src.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
        src.execute("paint.setFill", &json!({"swatch": format!("Dots{}", (k + 1) % 9), "ids": [tile]})).unwrap();
        tiles.push(src.doc().unwrap().doc.node(NodeId(tile.as_u64().unwrap())).unwrap().clone());
    }
    src.execute("paint.setFill", &json!({"swatch": "Dots0", "ids": [id]})).unwrap();
    src.execute("charStyle.new", &json!({"name": "Patterned", "id": id})).unwrap();
    let mut source = (*src.doc().unwrap().doc).clone();
    for (k, art) in tiles.into_iter().enumerate() {
        source.patterns.iter_mut().find(|p| p.name == format!("Dots{k}")).unwrap().art = vec![std::sync::Arc::new(art)];
    }
    let (mut dst, _) = session_with_text("X");
    for k in 0..9 {
        let different = dst.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
        dst.execute("object.pattern.make", &json!({"name": format!("Dots{k}"), "edit": false, "ids": [different]})).unwrap();
    }
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    for k in 0..9 {
        assert!(dst.doc().unwrap().doc.pattern(&format!("Dots{k} 2")).is_some(), "{k}");
    }
    let before = dst.doc().unwrap().doc.clone();
    let target = std::sync::Arc::make_mut(&mut dst.doc_mut().unwrap().doc);
    let (again, _) = super::super::clipboard::resources::import_text_styles(&source, target, true, true).unwrap();
    assert!(again.iter().all(|s| !s.added));
    assert_eq!(dst.doc().unwrap().doc.patterns.len(), before.patterns.len());
    assert_eq!(dst.doc().unwrap().doc, before);
}

/// The attribute names a style of type `T` can set, without the style name.
fn settable<T: DeserializeOwned>() -> std::collections::BTreeSet<String> {
    attr_names::<T>().into_iter().filter(|&n| n != "style_name").map(String::from).collect()
}

/// New and Redefine capture every paragraph attribute. A paragraph style redefined from a
/// paragraph at the defaults gives its paragraphs the defaults back where they had the old
/// definition's values, and `setAttrs` with a default value does too; local overrides, and
/// attributes `setAttrs` leaves out return to the base value.
#[test]
fn para_style_redefined_to_the_defaults_updates_its_paragraphs() {
    use vectorcraft_doc::{Composer, HyphenationOptions};
    let (mut s, source) = session_with_text("Source");
    let [linked, local] =
        ["Linked", "Local"].map(|text| s.execute("text.create", &json!({"x": 10, "y": 90, "text": text})).unwrap()["id"].as_u64().unwrap());
    let ids = [source, linked, local];
    let para = |s: &Session, id: u64| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.para_at(0).clone(),
        _ => panic!("not text"),
    };
    let limits = |s: &Session| ids.map(|id| para(s, id).hyphenation.hyphen_limit);
    let composers = |s: &Session| ids.map(|id| para(s, id).composer);
    let defined = |s: &Session, i: usize| s.doc().unwrap().doc.para_styles[i].attrs.keys().cloned().collect::<std::collections::BTreeSet<_>>();
    s.execute("text.setFormat", &json!({"ids": ids, "hyphenLimit": 2, "composer": "singleLine"})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Body", "id": source})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "ids": ids})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [local], "hyphenLimit": 4})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [source], "hyphenLimit": 0, "composer": "everyLine"})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": "Body", "id": source})).unwrap();
    assert_eq!((limits(&s), composers(&s)), ([0, 0, 4], [Composer::EveryLine; 3]));
    assert_eq!(para(&s, linked).hyphenation, HyphenationOptions::default());
    assert!(ids.iter().all(|&id| para(&s, id).style_name.as_deref() == Some("Body")));
    assert_eq!(defined(&s, 0), settable::<ParaStyle>(), "Redefine captures every attribute");
    s.execute("paraStyle.new", &json!({"name": "Copy", "id": local})).unwrap();
    assert_eq!(defined(&s, 1), settable::<ParaStyle>(), "New captures every attribute");
    // Style options: a default value reaches users, and an attribute left out returns to base.
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "attrs": {"hyphenation": {"hyphen_limit": 3}, "composer": "singleLine"}})).unwrap();
    assert_eq!((limits(&s), composers(&s)), ([3, 3, 4], [Composer::SingleLine; 3]));
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "attrs": {"composer": "everyLine"}})).unwrap();
    assert_eq!((limits(&s), composers(&s)), ([0, 0, 4], [Composer::EveryLine; 3]));
    assert_eq!(Value::Object(s.doc().unwrap().doc.para_styles[0].attrs.clone()), json!({"composer": "everyLine"}));
}

/// The same for character styles: Auto kerning and the Roman baseline alignment, which the
/// run's JSON leaves out, are captured and reach the style's users. A glyph choice belongs to
/// one character, and the space before a line's first character to where it stands (#5111), so
/// neither is a reusable style attribute.
#[test]
fn char_style_redefined_to_the_defaults_updates_its_text() {
    use vectorcraft_doc::CharAlign;
    let (mut s, source) = session_with_text("Source");
    let [linked, local] =
        ["Linked", "Local"].map(|text| s.execute("text.create", &json!({"x": 10, "y": 90, "text": text})).unwrap()["id"].as_u64().unwrap());
    let ids = [source, linked, local];
    let kerning = |s: &Session| ids.map(|id| runs(s, id)[0].style.kerning);
    let aligns = |s: &Session| ids.map(|id| runs(s, id)[0].style.char_align);
    let defined = |s: &Session, i: usize| s.doc().unwrap().doc.char_styles[i].attrs.keys().cloned().collect::<std::collections::BTreeSet<_>>();
    s.execute("text.setFormat", &json!({"ids": ids, "kerning": 40, "charAlign": "emBoxCenter"})).unwrap();
    s.execute("charStyle.new", &json!({"name": "Body", "id": source})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Body", "ids": ids})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [local], "kerning": 60})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [source], "kerning": "auto", "charAlign": "romanBaseline"})).unwrap();
    s.execute("charStyle.redefine", &json!({"name": "Body", "id": source})).unwrap();
    assert_eq!((kerning(&s), aligns(&s)), ([None, None, Some(60.0)], [CharAlign::RomanBaseline; 3]));
    let mut reusable = settable::<CharStyle>();
    reusable.remove("font_postscript");
    reusable.remove("glyphAlternate");
    reusable.remove("kerningBefore");
    assert_eq!(defined(&s, 0), reusable, "Redefine captures every reusable attribute");
    s.execute("charStyle.new", &json!({"name": "Copy", "id": local})).unwrap();
    assert_eq!(defined(&s, 1), reusable, "New captures every reusable attribute");
    s.execute("charStyle.setAttrs", &json!({"name": "Body", "attrs": {"kerning": 10, "charAlign": "emBoxTop"}})).unwrap();
    assert_eq!((kerning(&s), aligns(&s)), ([Some(10.0), Some(10.0), Some(60.0)], [CharAlign::EmBoxTop; 3]));
    s.execute("charStyle.setAttrs", &json!({"name": "Body", "attrs": {"charAlign": "romanBaseline"}})).unwrap();
    assert_eq!((kerning(&s), aligns(&s)), ([None, None, Some(60.0)], [CharAlign::RomanBaseline; 3]));
    assert_eq!(Value::Object(s.doc().unwrap().doc.char_styles[0].attrs.clone()), json!({"charAlign": "romanBaseline"}));
}

/// A character style takes the paint opacity of its text, gives it to other text, saves it, and refuses one
/// outside 0 to 1.
#[test]
fn character_style_paint_opacities_capture_apply_and_redefine() {
    let (mut s, source) = session_with_text("Source");
    let [linked, local] =
        ["Linked", "Local"].map(|text| s.execute("text.create", &json!({"x": 10, "y": 90, "text": text})).unwrap()["id"].as_u64().unwrap());
    let set = |s: &mut Session, id, fill, stroke| {
        s.edit("Set character paint opacities", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("expected text") };
            for r in &mut t.runs {
                (r.style.fill_opacity, r.style.stroke_opacity) = (fill, stroke);
            }
            Ok(())
        })
        .unwrap();
    };
    let ids = [source, linked, local];
    let opacities = |s: &Session| {
        ids.map(|id| {
            let st = &runs(s, id)[0].style;
            (st.fill_opacity, st.stroke_opacity)
        })
    };
    let def = |s: &Session| s.doc().unwrap().doc.char_styles.iter().find(|d| d.name == "Halo").unwrap().attrs.clone();
    set(&mut s, source, 0.25, 0.5);
    s.execute("charStyle.new", &json!({"name": "Halo", "id": source})).unwrap();
    let translucent = def(&s);
    assert_eq!((&translucent["fill_opacity"], &translucent["stroke_opacity"]), (&json!(0.25), &json!(0.5)));
    s.execute("charStyle.apply", &json!({"name": "Halo", "ids": ids})).unwrap();
    assert_eq!(opacities(&s), [(0.25, 0.5); 3]);

    let saved = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(saved.char_styles.iter().find(|d| d.name == "Halo").unwrap().attrs, translucent);

    set(&mut s, local, 0.75, 0.5);
    set(&mut s, source, 1.0, 1.0);
    s.execute("charStyle.redefine", &json!({"name": "Halo", "id": source})).unwrap();
    let opaque = def(&s);
    assert_eq!((&opaque["fill_opacity"], &opaque["stroke_opacity"]), (&json!(1.0), &json!(1.0)));
    let restored = [(1.0, 1.0), (1.0, 1.0), (0.75, 1.0)];
    assert_eq!(opacities(&s), restored);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(def(&s), translucent);
    assert_eq!(opacities(&s), [(1.0, 1.0), (0.25, 0.5), (0.75, 0.5)]);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(def(&s), opaque);
    assert_eq!(opacities(&s), restored);

    for attrs in [json!({"fill_opacity": -0.1}), json!({"stroke_opacity": 1.1})] {
        assert!(s.execute("charStyle.setAttrs", &json!({"name": "Halo", "attrs": attrs})).is_err());
    }
    assert_eq!(def(&s), opaque);
    assert_eq!(opacities(&s), restored);
}

/// A style that changes the font, applied or redefined, leaves none of the old font's
/// version and Variable Font settings, unless the style sets them.
#[test]
fn another_font_from_a_style_clears_the_old_fonts_version_and_settings() {
    let _fonts = crate::adding_fonts();
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    let (mut s, id) = session_with_text("Source");
    let set_variable = |s: &mut Session| {
        s.execute("text.setStyle", &json!({"ids": [id], "font": TWO_AXIS_FAMILY})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id], "fontAxes": {"wght": 650}})).unwrap();
        s.edit("version", |d, _| {
            if let Some(t) = text_mut(d, NodeId(id)) {
                t.runs.iter_mut().for_each(|r| r.style.font_version = Some("Version 2.000".into()));
            }
            Ok(())
        })
        .unwrap();
    };
    let font = |s: &Session| {
        let st = runs(s, id)[0].style.clone();
        (st.font_family, st.font_version, st.font_axes.get("wght").copied())
    };
    set_variable(&mut s);
    s.execute("charStyle.new", &json!({"name": "Plain", "attrs": {"font_family": "Inter"}})).unwrap();
    s.execute("charStyle.new", &json!({"name": "Same", "attrs": {"size": 20}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Same", "id": id})).unwrap();
    assert_eq!(font(&s), (TWO_AXIS_FAMILY.to_string(), Some("Version 2.000".to_string()), Some(650.0)), "the same font keeps them");
    s.execute("charStyle.apply", &json!({"name": "Plain", "id": id})).unwrap();
    assert_eq!(font(&s), ("Inter".to_string(), None, None));
    // A style that sets the settings keeps its own.
    s.execute("charStyle.new", &json!({"name": "Heavy", "attrs": {"font_family": TWO_AXIS_FAMILY, "fontAxes": {"wght": 600}}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Heavy", "id": id})).unwrap();
    assert_eq!(font(&s), (TWO_AXIS_FAMILY.to_string(), None, Some(600.0)));
    // Redefined to another font: its users' settings and versions go too.
    s.execute("charStyle.new", &json!({"name": "Sans", "attrs": {"font_family": TWO_AXIS_FAMILY}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Sans", "id": id})).unwrap();
    set_variable(&mut s);
    assert_eq!(runs(&s, id)[0].style.style_name.as_deref(), Some("Sans"));
    s.execute("charStyle.setAttrs", &json!({"name": "Sans", "attrs": {"font_family": "Inter"}})).unwrap();
    assert_eq!(font(&s), ("Inter".to_string(), None, None));
}

#[test]
fn para_style_range_capture_samples_start_paragraph() {
    for redefine in [false, true] {
        // 5 to 0: the caret is after the "T", whose size it takes.
        for (start, end, justify, size) in [(0, 7, "Left", 10.0), (4, 7, "Right", 24.0), (4, 0, "Right", 24.0), (5, 0, "Right", 24.0)] {
            let (mut s, id) = session_with_text("One\nTwo");
            s.execute("text.setStyle", &json!({"id": id, "justify": "left"})).unwrap();
            s.execute("text.setStyle", &json!({"id": id, "start": 4, "end": 7, "justify": "right"})).unwrap();
            s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 4, "size": 10.0})).unwrap();
            s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "size": 24.0})).unwrap();
            if redefine {
                s.execute("paraStyle.new", &json!({"name": "Captured", "attrs": {"justify": "Center"}})).unwrap();
            }
            let before = s.doc().unwrap().doc.clone();
            let selection = s.doc().unwrap().selection.clone();
            let undo = s.doc().unwrap().history.undo.len();
            let command = if redefine { "paraStyle.redefine" } else { "paraStyle.new" };
            s.execute(command, &json!({"name": "Captured", "id": id, "start": start, "end": end})).unwrap();
            let st = s.doc().unwrap();
            let def = st.doc.para_styles.iter().find(|d| d.name == "Captured").unwrap();
            assert_eq!(def.attrs["justify"], json!(justify), "paragraph capture still samples start, not the end or a normalized range");
            assert_eq!(def.char_attrs["size"], json!(size), "{start} to {end}: the characters are those at start too");
            assert_eq!(st.doc.node(NodeId(id)), before.node(NodeId(id)));
            assert_eq!(st.selection, selection);
            assert_eq!(st.history.undo.len(), undo + 1);
            let after = st.doc.clone();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, after);
        }
    }
}

/// Load Paragraph Styles and Load All Styles skip a paragraph style whose indents, spacing,
/// Hyphenation or Justification options or tab stops are out of the range `paraStyle.new` takes,
/// and load the others with their stops.
#[test]
fn loading_skips_paragraph_styles_out_of_range() {
    let file = [
        ("Good", json!({"left_indent": 6.0, "tabs": [{"position": 36.0, "align": "decimal", "alignOn": ","}]})),
        ("Indent", json!({"left_indent": 2000.0})),
        ("Space", json!({"space_after": -1300.0})),
        ("Hyphens", json!({"hyphenation": {"words_longer_than": 40}})),
        ("Spacing", json!({"justification": {"word_spacing": [120.0, 100.0, 133.0]}})),
        ("Leader", json!({"tabs": [{"position": 10.0, "leader": "123456789"}]})),
    ];
    let data = styles_file(&[], &file);
    for cmd in ["paraStyle.load", "textStyle.loadAll"] {
        let (mut s, _) = session_with_text("Title");
        let r = s.execute(cmd, &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
        let r = if cmd == "textStyle.loadAll" { r["paraStyles"].clone() } else { r };
        assert_eq!(r, json!({"added": ["Good"], "existing": [], "skipped": ["Indent", "Space", "Hyphens", "Spacing", "Leader"]}), "{cmd}");
        let good = super::style_attrs(&s.doc().unwrap().doc, true, "Good").unwrap();
        assert_eq!(good["tabs"], json!([{"position": 36.0, "align": "decimal", "alignOn": ","}]), "{cmd}");
    }
}
