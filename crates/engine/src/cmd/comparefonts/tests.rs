use super::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn new_id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

/// Selected point type in Source Sans 3 Regular.
fn point_type(s: &mut Session, text: &str) -> u64 {
    let id = new_id(&s.execute("text.create", &json!({"x": 20, "y": 60, "text": text, "font": "Source Sans 3", "size": 24})).unwrap());
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    id
}

/// Area type threaded into a second frame, with both selected.
fn threaded(s: &mut Session) -> [u64; 2] {
    threaded_with_text(s, "Several words that do not fit the first frame and so continue in the second one.")
}

fn threaded_with_text(s: &mut Session, text: &str) -> [u64; 2] {
    let area = json!({"x": 10, "y": 10, "text": text, "font": "Source Sans 3", "area": {"width": 120, "height": 40}});
    let first = new_id(&s.execute("text.create", &area).unwrap());
    let second = new_id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 200, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    [first, second]
}

/// Type on a path.
fn path_type(s: &mut Session) -> u64 {
    let path = new_id(&s.execute("path.create", &json!({"d": "M 20 200 L 320 200"})).unwrap());
    let on_path = json!({"path": path, "mode": "onPath", "text": "Along the line", "size": 18, "at": [20, 200]});
    let id = new_id(&s.execute("text.createInPath", &on_path).unwrap());
    s.execute("text.setStyle", &json!({"ids": [id], "font": "Source Sans 3"})).unwrap();
    id
}

fn text(s: &Session, id: u64) -> TextObject {
    text_of(&s.doc().unwrap().doc, NodeId(id)).unwrap().clone()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The font and style of each run of text `id`.
fn faces(s: &Session, id: u64) -> Vec<(String, String)> {
    text(s, id).runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_style.clone())).collect()
}

fn face(family: &str, style: &str) -> (String, String) {
    (family.into(), style.into())
}

fn compare_error(s: &mut Session, p: Value) -> String {
    s.execute("text.compareFonts", &p).unwrap_err().to_string()
}

/// Adds a font named `family` with a glyph for each of `chars` only.
fn add_font(family: &str, chars: &[char]) {
    let outline = craft_geom::Shape::to_path(&Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    let info = vectorcraft_text::FileFontInfo { family: family.into(), style: "Regular".into(), ..Default::default() };
    let glyphs: Vec<_> = chars.iter().map(|&ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 }).collect();
    FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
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

#[test]
fn comparison_bounds_include_brushed_object_stroke() {
    let mut s = session();
    let id = NodeId(point_type(&mut s, "Compare"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let paint = Paint::solid(vectorcraft_color::Color::BLACK);
    crate::cmd::brushsym::apply_brush(doc, &[id], "Charcoal", &paint);

    let font = FontChoice { font: "JetBrains Mono".into(), style: None };
    let shown = text_in_font(doc, id, &font, false).unwrap();
    let painted = vectorcraft_render::painted_bounds(doc, &shown.node).unwrap();
    assert_eq!(shown.bounds, Some(painted));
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

/// Keeping a font is one undo step that changes the families and styles only; keeping it again is
/// none.
#[test]
fn keeping_a_font_changes_the_font_alone_in_one_undo_step() {
    let mut s = session();
    let id = point_type(&mut s, "Compare");
    s.execute("text.setStyle", &json!({"tracking": 50, "fill": "#ff0000"})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "size": 40})).unwrap();
    let (before, undo) = (text(&s, id), steps(&s));
    let r = s.execute("text.keepFont", &json!({"font": "JetBrains Mono"})).unwrap();
    assert_eq!(r["ids"], json!([id]));
    assert_eq!(steps(&s), undo + 1);
    let mut kept = text(&s, id);
    assert_ne!(kept.runs, before.runs);
    for (run, old) in kept.runs.iter_mut().zip(&before.runs) {
        assert_eq!(run.style.font_family, "JetBrains Mono");
        run.style.font_family.clone_from(&old.style.font_family);
        run.style.font_style.clone_from(&old.style.font_style);
    }
    assert_eq!(kept.runs, before.runs, "size, tracking and color stay");
    s.execute("text.keepFont", &json!({"font": "JetBrains Mono"})).unwrap();
    assert_eq!(steps(&s), undo + 1, "the font it has is no change");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id).runs, before.runs);
}

#[test]
fn keeping_the_current_face_preserves_its_settings_without_undo() {
    let mut s = session();
    let id = NodeId(point_type(&mut s, "Compare"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    t.runs[0].style.font_axes.insert("wght".into(), 550.0);
    refresh_bounds(t);

    let before = text(&s, id.0);
    let undo = steps(&s);
    for style in [None, Some(before.runs[0].style.font_style.clone())] {
        let same = FontChoice { font: before.runs[0].style.font_family.clone(), style };
        let copy = text_in_font(&s.doc().unwrap().doc, id, &same, true).unwrap();
        let NodeKind::Text(shown) = &copy.node.kind else { panic!("not text") };
        assert_eq!(shown.runs, before.runs);
        s.execute("text.keepFont", &same.keep_params(id)).unwrap();
        assert_eq!(text(&s, id.0).runs, before.runs);
        assert_eq!(steps(&s), undo);
    }

    let different = FontChoice { font: "JetBrains Mono".into(), style: None };
    let copy = text_in_font(&s.doc().unwrap().doc, id, &different, true).unwrap();
    let NodeKind::Text(shown) = &copy.node.kind else { panic!("not text") };
    s.execute("text.keepFont", &different.keep_params(id)).unwrap();
    let kept = text(&s, id.0);
    assert_eq!(shown.runs, kept.runs);
    assert_eq!(kept.runs[0].style.font_family, different.font);
    assert!(kept.runs[0].style.font_axes.is_empty());
    assert_eq!(steps(&s), undo + 1);
}

/// Auto Size fits the compared copy past a standard canvas's limit too, as keeping the font does.
#[test]
fn a_comparison_far_out_on_an_infinite_canvas_fits_auto_size() {
    let mut s = session();
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    let area = json!({"x": 0, "y": 0, "text": "Some words on a few lines of type.", "font": "Source Sans 3", "area": {"width": 60, "height": 40}});
    let id = NodeId(new_id(&s.execute("text.create", &area).unwrap()));
    s.execute("text.areaOptions", &json!({"ids": [id.0], "fit": "autoHeight"})).unwrap();
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 5e6})).unwrap();
    let font = FontChoice { font: "JetBrains Mono".into(), style: None };
    let shown = text_in_font(&s.doc().unwrap().doc, id, &font, false).unwrap();
    let NodeKind::Text(shown) = &shown.node.kind else { panic!("not text") };
    let before = text(&s, id.0);
    s.execute("text.keepFont", &font.keep_params(id)).unwrap();
    assert_ne!(before.area_frame(), text(&s, id.0).area_frame());
    assert_eq!(shown.area_frame(), text(&s, id.0).area_frame());
}

#[test]
fn keeping_a_localized_family_preserves_the_run_and_its_face_settings() {
    const FAMILY: &str = "Compare Fonts Localized 21433";
    const ALIAS: &str = "比較フォント21433";
    const POSTSCRIPT: &str = "CompareFontsLocalized21433-Regular";
    let db = FontDb::global();
    let bytes = vectorcraft_text::test_fonts::localized_font(FAMILY, ALIAS, "Regular", POSTSCRIPT).unwrap();
    assert_eq!(db.add_font(bytes), 1);
    let _steady = vectorcraft_text::test_fonts::steady_fonts(db);
    assert_eq!(db.stored_family(ALIAS, "Regular").as_deref(), Some(FAMILY));

    let mut s = session();
    let id = NodeId(point_type(&mut s, "Compare"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    t.runs[0].style.font_family = ALIAS.into();
    t.runs[0].style.font_style = "Regular".into();
    t.runs[0].style.font_axes.insert("wght".into(), 550.0);
    refresh_bounds(t);

    let (before, undo) = (text(&s, id.0), steps(&s));
    for style in [None, Some("Regular".to_owned())] {
        let font = FontChoice { font: FAMILY.into(), style };
        let shown = text_in_font(&s.doc().unwrap().doc, id, &font, true).unwrap();
        let NodeKind::Text(shown) = &shown.node.kind else { panic!("not text") };
        assert_eq!(shown.runs, before.runs);
        s.execute("text.keepFont", &font.keep_params(id)).unwrap();
        assert_eq!(text(&s, id.0).runs, before.runs);
        assert_eq!(steps(&s), undo);
    }
}

#[test]
fn keeping_the_substitute_replaces_an_unavailable_family() {
    let mut s = session();
    let id = NodeId(point_type(&mut s, "Compare"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    let st = &mut t.runs[0].style;
    st.font_family = "No Such Compare Fonts Family 21433".into();
    let (substitute, matched) = FontDb::global().resolve(&st.font_family, &st.font_style).unwrap();
    assert_eq!(matched, FontMatch::Missing);
    let choice = FontChoice { font: substitute.family.clone(), style: Some(substitute.style.clone()) };
    let undo = steps(&s);
    s.execute("text.keepFont", &choice.keep_params(id)).unwrap();
    assert_eq!(faces(&s, id.0), vec![face(&choice.font, &substitute.style)]);
    assert_eq!(steps(&s), undo + 1);
}

#[test]
fn keeping_regular_changes_a_run_named_by_its_bold_postscript_face() {
    const FAMILY: &str = "Compare Fonts PostScript 21433";
    const BOLD: &str = "CompareFontsPostScript21433-Bold";
    let db = FontDb::global();
    for (style, postscript) in [("Regular", "CompareFontsPostScript21433-Regular"), ("Bold", BOLD)] {
        let bytes = vectorcraft_text::test_fonts::localized_font(FAMILY, "比較書体21433", style, postscript).unwrap();
        assert_eq!(db.add_font(bytes), 1);
    }
    let _steady = vectorcraft_text::test_fonts::steady_fonts(db);
    assert_eq!(db.face(BOLD, "Regular").unwrap().style, "Bold");

    let mut s = session();
    let id = NodeId(point_type(&mut s, "Compare"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    t.runs[0].style.font_family = BOLD.into();
    t.runs[0].style.font_style = "Regular".into();
    refresh_bounds(t);

    let (before, undo) = (text(&s, id.0), steps(&s));
    s.execute("text.keepFont", &json!({"id": id.0, "font": FAMILY})).unwrap();
    s.execute("text.keepFont", &json!({"id": id.0, "font": FAMILY, "style": "Bold"})).unwrap();
    assert_eq!(text(&s, id.0).runs, before.runs);
    assert_eq!(steps(&s), undo);

    s.execute("text.keepFont", &json!({"id": id.0, "font": FAMILY, "style": "Regular"})).unwrap();
    assert_eq!(faces(&s, id.0), vec![face(FAMILY, "Regular")]);
    assert_eq!(steps(&s), undo + 1);
}

#[test]
fn keeping_regular_distinguishes_a_carried_face_from_the_installed_face() {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font, layout};

    const FAMILY: &str = "Compare Fonts Carried 21433";
    const STORED_STYLE: &str = "Unlisted Weight";
    add_font(FAMILY, &['x']);
    let db = FontDb::global();
    let _steady = vectorcraft_text::test_fonts::steady_fonts(db);
    let regular = db.face(FAMILY, "Regular").unwrap();
    assert_eq!(db.resolve(FAMILY, STORED_STYLE).map(|(face, matched)| (face.id(), matched)), Some((regular.id(), FontMatch::Style)));
    let info = FileFontInfo { family: FAMILY.into(), style: "Bold".into(), ..Default::default() };
    let outline = craft_geom::Shape::to_path(&Rect::new(0.0, 0.0, 800.0, 700.0), 0.1);
    let glyphs = ['x', 'y'].map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 900.0 });
    let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &glyphs).unwrap());

    let mut s = session();
    let id = NodeId(point_type(&mut s, "xy"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    t.runs[0].style.font_family = FAMILY.into();
    t.runs[0].style.font_style = STORED_STYLE.into();
    let mut plain = t.as_ref().clone();
    let reference = FileFont { family: FAMILY.into(), style: STORED_STYLE.into(), key: "carried".into() };
    t.file_fonts = Some(Box::new(FileFonts::new(vec![reference.clone()], "xy")));
    assert!(db.bind_file_fonts(t, |_| Some(&blob)));
    let carried = layout(db, t).glyphs[0].font_id;
    assert_ne!(carried, regular.id());

    let family_only = FontChoice { font: FAMILY.into(), style: None };
    let mut changes = FontChanges::new();
    let before = plain.runs.clone();
    assert!(!set_frame_font(&mut plain, &family_only, false, &mut changes, |_| {}).0);
    assert_eq!(plain.runs, before);
    let mut embedded = t.as_ref().clone();
    assert!(set_frame_font(&mut embedded, &family_only, false, &mut changes, |_| {}).0);
    assert_eq!(layout(db, &embedded).glyphs[0].font_id, regular.id());

    let choice = FontChoice { font: FAMILY.into(), style: Some("Regular".into()) };
    let mut changes = FontChanges::new();
    assert!(set_frame_font(&mut plain, &choice, false, &mut changes, |_| {}).0);
    assert_eq!(plain.runs[0].style.font_style, "Regular");
    let mut embedded = t.as_ref().clone();
    assert!(set_frame_font(&mut embedded, &choice, false, &mut changes, |_| {}).0);
    assert_eq!(layout(db, &embedded).glyphs[0].font_id, regular.id());

    doc.images.insert("carried".into(), blob);
    let check_protected = |t: &TextObject| {
        let drawn = layout(db, t);
        assert_eq!(drawn.glyphs.iter().map(|g| g.font_id).collect::<Vec<_>>(), [regular.id(), carried]);
        assert_eq!(t.file_fonts_in_use(), std::slice::from_ref(&reference));
        assert!(!t.runs.is_empty());
        assert!(t.runs.iter().all(|r| r.style.file_font_id.is_none()));
    };
    s.execute("prefs.set", &json!({"key": "missingGlyphProtection", "value": true})).unwrap();
    let compared = text_in_font(&s.doc().unwrap().doc, id, &choice, true).unwrap();
    let NodeKind::Text(shown) = &compared.node.kind else { panic!("not text") };
    assert_eq!(compared.missing, ['y']);
    check_protected(shown);
    s.execute("text.keepFont", &choice.keep_params(id)).unwrap();
    check_protected(&text(&s, id.0));

    s.execute("prefs.set", &json!({"key": "missingGlyphProtection", "value": false})).unwrap();
    let compared = text_in_font(&s.doc().unwrap().doc, id, &choice, false).unwrap();
    let NodeKind::Text(shown) = &compared.node.kind else { panic!("not text") };
    assert_eq!(layout(db, shown).glyphs[0].font_id, regular.id());
    s.execute("text.keepFont", &choice.keep_params(id)).unwrap();
    assert_eq!(layout(db, &text(&s, id.0)).glyphs[0].font_id, regular.id());
}

/// Text that mixes fonts and styles ends in the one family: every character keeps the closest style
/// the family has, or takes the style given.
#[test]
fn mixed_text_ends_in_one_family_with_its_own_or_the_given_style() {
    let mut s = session();
    let id = point_type(&mut s, "one two");
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "font": "JetBrains Mono"})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "style": "Bold"})).unwrap();
    s.execute("text.keepFont", &json!({"font": "Source Sans 3"})).unwrap();
    let kept = faces(&s, id);
    assert_eq!(kept.first(), Some(&face("Source Sans 3", "Regular")));
    assert_eq!(kept.last(), Some(&face("Source Sans 3", "Bold")), "the bold word stays bold");
    s.execute("text.keepFont", &json!({"font": "Source Sans 3", "style": "semibold"})).unwrap();
    let kept = faces(&s, id);
    let expected = face("Source Sans 3", "Semibold");
    assert!(!kept.is_empty());
    assert!(kept.iter().all(|f| f == &expected), "{kept:?}");
}

/// Lists missing glyphs once each and skips format controls with protection on or off.
#[test]
fn missing_characters_are_listed_with_protection_on_or_off() {
    const FULL: &str = "Compare Fonts Full 21433";
    const SHORT: &str = "Compare Fonts Short 21433";
    const MARK: char = '\u{0301}';
    add_font(FULL, &['a', 'b', 'c', 'd', '漢', MARK]);
    add_font(SHORT, &['a']);
    let mut s = session();
    let base = "a\u{180B}\u{200D}bca\u{0301}ba";
    let id = NodeId(point_type(&mut s, base));
    s.execute("text.setStyle", &json!({"font": FULL})).unwrap();
    s.execute("type.ruby", &json!({"text": "d", "start": base.len() - 1, "end": base.len()})).unwrap();
    const MIX: &str = "Compare Fonts Coverage Mix";
    const MARK_MIX: &str = "Compare Fonts Mark Mix";
    let composite = json!({"name": MIX, "parts": {"kanji": {"font": FULL}, "roman": {"font": SHORT}}});
    let mark_mix = json!({"name": MARK_MIX, "parts": {"kanji": {"font": SHORT}, "roman": {"font": FULL}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [composite, mark_mix]})).unwrap();
    for family in [SHORT, MIX] {
        let short = FontChoice { font: family.into(), style: None };
        for (protect, family_of_b) in [(true, FULL), (false, family)] {
            s.execute("prefs.set", &json!({"key": "missingGlyphProtection", "value": protect})).unwrap();
            let r = s.execute("text.compareFonts", &json!({"fonts": [{"font": FULL}, {"font": family}]})).unwrap();
            assert_eq!(r["fonts"][0]["missing"], json!([]));
            assert_eq!(r["fonts"][1]["missing"], json!(["b", "c", MARK, "d"]), "{family}, protection {protect}");
            let shown = text_in_font(&s.doc().unwrap().doc, id, &short, protect).unwrap();
            let NodeKind::Text(t) = &shown.node.kind else { panic!("not text") };
            let b = t.runs.iter().find(|r| r.text.contains('b')).unwrap();
            assert_eq!(b.style.font_family, family_of_b, "{family}, protection {protect}");
            let marked = t.runs.iter().find(|r| r.text.contains("a\u{0301}")).unwrap();
            assert_eq!(marked.style.font_family, family_of_b, "{family}, protection {protect}");
        }
    }

    {
        let db = FontDb::global();
        let _lent = db.lend_document_composite_fonts(&s.doc().unwrap().doc.composite_fonts);
        // The Kanji part has the mark. The Roman part lacks it, so the mark keeps its old font.
        for (base, part) in [('漢', FULL), ('a', SHORT)] {
            let marked = format!("{base}{MARK}");
            let style = |family: &str| CharStyle { font_family: family.into(), ..Default::default() };
            let mut before = TextObject::point(craft_geom::Point::ZERO, &marked, style(SHORT));
            vectorcraft_text::edit::style_range(&mut before.runs, base.len_utf8(), marked.len(), |st| st.font_family = FULL.into());
            let mut after = TextObject::point(craft_geom::Point::ZERO, &marked, style(MIX));
            let kept = super::super::textedit::protect_missing_glyphs(&before, &mut after);
            if base == 'a' {
                assert_eq!(kept, [(base.len_utf8(), marked.len())]);
                assert_eq!(after.runs[1].style.font_family, FULL);
            } else {
                assert!(kept.is_empty());
            }
            let (split, _) = db.composite_split(&after).unwrap();
            assert_eq!(split.runs[0].style.font_family, part);
            if base == '漢' {
                assert_eq!(split.runs.len(), 1);
                // A separate run puts the mark in the Roman part even after a Kanji character.
                let full = TextObject::point(Point::ZERO, &marked, style(FULL));
                vectorcraft_text::edit::style_range(&mut after.runs, base.len_utf8(), marked.len(), |st| st.underline = true);
                let kept = super::super::textedit::protect_missing_glyphs(&full, &mut after);
                assert_eq!(kept, [(base.len_utf8(), marked.len())]);
                assert_eq!(after.runs[0].style.font_family, MIX);
                assert_eq!(after.runs[1].style.font_family, FULL);

                // Restoring a mark to the old composite font could select a different part.
                before.runs[1].style.font_family = MIX.into();
                let mut after = TextObject::point(craft_geom::Point::ZERO, &marked, style(SHORT));
                assert!(super::super::textedit::protect_missing_glyphs(&before, &mut after).is_empty());

                // A mark that started its own run keeps the Roman part when restored.
                before.runs[1].style.font_family = MARK_MIX.into();
                let kept = super::super::textedit::protect_missing_glyphs(&before, &mut after);
                assert_eq!(kept, [(base.len_utf8(), marked.len())]);
                assert_eq!(after.runs[1].style.font_family, MARK_MIX);

                // A mark changed on its own joins its letter again, and takes the letter's part.
                let old = TextObject::point(Point::ZERO, &marked, style(MIX));
                let mut after = old.clone();
                vectorcraft_text::edit::style_range(&mut after.runs, base.len_utf8(), marked.len(), |st| st.font_family = SHORT.into());
                assert_eq!(after.runs.len(), 2);
                let kept = super::super::textedit::protect_missing_glyphs(&old, &mut after);
                assert_eq!(kept, [(base.len_utf8(), marked.len())]);
                assert_eq!(after.runs, old.runs);

                // With another size it stays a run of its own, and the old font would draw it with the Roman part.
                let mut after = old.clone();
                vectorcraft_text::edit::style_range(&mut after.runs, base.len_utf8(), marked.len(), |st| {
                    st.font_family = SHORT.into();
                    st.size += 1.0;
                });
                assert!(super::super::textedit::protect_missing_glyphs(&old, &mut after).is_empty());
            }
        }
    }

    s.execute("text.setText", &json!({"id": id.0, "text": "bb"})).unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    t.runs[0].text.truncate(1);
    let second = t.runs[0].clone();
    t.runs.push(second);
    refresh_bounds(t);
    let (before, undo) = (text(&s, id.0), steps(&s));
    s.execute("prefs.set", &json!({"key": "missingGlyphProtection", "value": true})).unwrap();
    s.execute("text.keepFont", &json!({"id": id.0, "font": SHORT})).unwrap();
    assert_eq!(text(&s, id.0).runs, before.runs);
    assert_eq!(steps(&s), undo);

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.setup.highlight_substituted_glyphs = true;
    let node = doc.node_mut(id).unwrap();
    node.appearance.items.clear();
    let NodeKind::Text(t) = &mut node.kind else { panic!("not text") };
    for run in &mut t.runs {
        run.style.fill = Paint::None;
        run.style.stroke = Paint::None;
    }
    let short = FontChoice { font: SHORT.into(), style: None };
    let shown = text_in_font(doc, id, &short, false).unwrap();
    assert_eq!(shown.missing, ['b']);
    assert!(shown.bounds.is_none());
}

#[test]
fn missing_glyph_protection_checks_a_change_of_version_alone() {
    use vectorcraft_text::test_fonts::{TWIN_FAMILY, TWIN_VERSIONS, steady_fonts, twin_font};

    let db = FontDb::global();
    for newer in [false, true] {
        db.add_font(twin_font(newer).unwrap());
    }
    let _steady = steady_fonts(db);
    let [old, new] = TWIN_VERSIONS.map(|version| db.face_version(TWIN_FAMILY, "Regular", Some(version)).unwrap());
    assert_eq!([old.version.as_str(), new.version.as_str()], TWIN_VERSIONS);
    let ch = old.mapped_chars().iter().map(|&(ch, _)| ch).find(|&ch| !ch.is_whitespace() && !ch.is_control() && !new.covers(ch)).unwrap();
    let style = CharStyle { font_family: TWIN_FAMILY.into(), font_version: Some(TWIN_VERSIONS[0].into()), ..Default::default() };
    let before = TextObject::point(craft_geom::Point::ZERO, &ch.to_string(), style);
    let mut after = before.clone();
    after.runs[0].style.font_version = Some(TWIN_VERSIONS[1].into());

    assert_eq!(super::super::textedit::protect_missing_glyphs(&before, &mut after), [(0, ch.len_utf8())]);
    assert_eq!(after.runs, before.runs);
}

/// The copy the canvas shows is what keeping its font makes: point type, area type through its
/// thread, and type on a path.
#[test]
fn the_copy_shown_is_what_keeping_the_font_makes() {
    let font = FontChoice { font: "JetBrains Mono".into(), style: None };
    let mut s = session();
    let point = point_type(&mut s, "Compare");
    let [first, second] = threaded(&mut s);
    let path = path_type(&mut s);
    for id in [point, first, second, path] {
        let before = text(&s, id);
        let shown = text_in_font(&s.doc().unwrap().doc, NodeId(id), &font, true).unwrap();
        assert!(shown.bounds.is_some());
        s.execute("text.keepFont", &font.keep_params(NodeId(id))).unwrap();
        let NodeKind::Text(t) = &shown.node.kind else { panic!("not text") };
        let kept = text(&s, id);
        assert_ne!(kept.runs, before.runs, "object {id} changed");
        assert_eq!((&t.runs, &t.kind, t.cached_bounds), (&kept.runs, &kept.kind, kept.cached_bounds), "object {id}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Keeping a font for one frame of a thread sets the whole story in it, in one undo step.
#[test]
fn a_thread_takes_the_font_in_every_frame() {
    let mut s = session();
    let [first, second] = threaded(&mut s);
    let (undo, story) = (steps(&s), text(&s, first).plain_text() + &text(&s, second).plain_text());
    let r = s.execute("text.keepFont", &json!({"id": second, "font": "JetBrains Mono"})).unwrap();
    assert_eq!(r["ids"], json!([first, second]));
    assert_eq!(steps(&s), undo + 1);
    for id in [first, second] {
        let kept = faces(&s, id);
        assert!(!kept.is_empty(), "frame {id} should have text runs");
        assert!(kept.iter().all(|(family, _)| family == "JetBrains Mono"));
    }
    assert_eq!(text(&s, first).plain_text() + &text(&s, second).plain_text(), story, "no text is lost");
}

#[test]
fn an_empty_frame_of_a_nonempty_thread_can_compare_and_keep_fonts() {
    let mut s = session();
    let [first, second] = threaded_with_text(&mut s, "Hi");
    assert_eq!(text(&s, first).plain_text(), "Hi");
    assert!(text(&s, second).plain_text().is_empty());

    let fonts = json!([{"font": "Inter"}, {"font": "JetBrains Mono"}]);
    let compared = s.execute("text.compareFonts", &json!({"id": second, "fonts": fonts})).unwrap();
    assert_eq!(compared["id"], second);
    let fonts = compared["fonts"].as_array().unwrap();
    assert_eq!(fonts.len(), 2);
    assert!(fonts.iter().all(|font| font.get("bounds").is_some_and(Value::is_null)));
    let kept = s.execute("text.keepFont", &json!({"id": second, "font": "JetBrains Mono"})).unwrap();
    assert_eq!(kept["ids"], json!([first, second]));
    let kept = faces(&s, first);
    assert!(!kept.is_empty());
    assert!(kept.iter().all(|(family, _)| family == "JetBrains Mono"));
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

/// A composite font of the document is compared by its name and takes no style.
#[test]
fn a_composite_font_is_compared_without_a_style() {
    let mut s = session();
    let id = point_type(&mut s, "Compare");
    let composite = json!({"name": "Compare Mix", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "JetBrains Mono"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [composite]})).unwrap();
    let r = s.execute("text.compareFonts", &json!({"fonts": [{"font": "compare mix"}, {"font": "Inter"}]})).unwrap();
    assert_eq!((&r["fonts"][0]["font"], &r["fonts"][0]["missing"]), (&json!("Compare Mix"), &json!([])));
    let styled = json!({"id": id, "font": "Compare Mix", "style": "Bold"});
    let error = s.execute("text.keepFont", &styled).unwrap_err().to_string();
    assert!(error.contains("is a composite font, which has no styles"), "{error}");
    s.execute("text.keepFont", &json!({"font": "Compare Mix"})).unwrap();
    let kept = faces(&s, id);
    assert!(!kept.is_empty());
    assert!(kept.iter().all(|(family, _)| family == "Compare Mix"));
}
