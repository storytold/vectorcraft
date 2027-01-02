use super::*;

/// `v` as the attributes of a style.
fn attrs(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// A paragraph style saves the character attributes it gives only when it has any, and a style
/// saved without them reads as one that gives none.
#[test]
fn a_paragraph_styles_character_attributes_are_saved_only_when_set() {
    use serde_json::json;
    let mut style = TextStyleDef::new("Body", attrs(json!({"space_after": 6.0})));
    let bare = json!({"name": "Body", "attrs": {"space_after": 6.0}});
    assert_eq!(serde_json::to_value(&style).unwrap(), bare);
    assert_eq!(serde_json::from_value::<TextStyleDef>(bare).unwrap(), style);
    style.char_attrs = attrs(json!({"size": 24.0}));
    let saved = serde_json::to_value(&style).unwrap();
    assert_eq!(saved["char_attrs"], json!({"size": 24.0}));
    assert_eq!(serde_json::from_value::<TextStyleDef>(saved).unwrap(), style);
}

/// The character attributes a file gives a paragraph style are kept in range as a character
/// style's are, count towards the document's memory, and hold swatch links that follow the swatch.
#[test]
fn a_paragraph_styles_character_attributes_are_treated_as_a_character_styles() {
    use serde_json::json;
    let red = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Brand".into()), tint: 1.0 };
    let mut d = crate::Document::new(100.0, 100.0);
    d.para_styles.push(TextStyleDef::new("Body", Default::default()));
    let other = crate::Document::new(100.0, 100.0);
    let bare = d.retained_bytes(&other);
    let given = json!({"akiLeft": 5000, "small_caps": 500.0, "size": 1.0e12, "fill": red});
    let as_char = {
        let mut d = d.clone();
        d.char_styles.push(TextStyleDef::new("Same", attrs(given.clone())));
        d.keep_values_in_range();
        d.char_styles[0].attrs.clone()
    };
    d.para_styles[0].char_attrs = attrs(given);
    d.keep_values_in_range();
    assert_eq!(d.para_styles[0].char_attrs, as_char);
    assert_eq!(as_char["akiLeft"].as_f64(), Some(MAX_AKI));
    assert!(d.retained_bytes(&other) > bare);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut to_blue = |c: &mut Color, link: &mut Option<String>, _: &mut f32| link.as_deref() == Some("Brand") && std::mem::replace(c, blue) != blue;
    assert_eq!(d.map_solid_paints(&mut to_blue), 1);
    let fill: Paint = serde_json::from_value(d.para_styles[0].char_attrs["fill"].clone()).unwrap();
    assert_eq!(fill, Paint::Solid { color: blue, swatch: Some("Brand".into()), tint: 1.0 });
}

/// The layers under a character's own overrides: `[Normal Character Style]`, then the paragraph
/// style's character attributes over `[Normal Paragraph Style]`'s, then its character style. A
/// change of paragraph style moves only the attributes the character takes from the paragraph
/// style, and leaves a character without any alone.
#[test]
fn a_character_takes_what_its_paragraph_style_gives_under_its_own_style() {
    use serde_json::json;
    let mut d = crate::Document::new(100.0, 100.0);
    d.char_styles.push(TextStyleDef::new(NORMAL_CHAR, attrs(json!({"size": 10.0, "h_scale": 90.0}))));
    d.char_styles.push(TextStyleDef::new("Emphasis", attrs(json!({"tracking": 50.0}))));
    for (name, chars) in [(NORMAL_PARA, json!({"size": 11.0, "tracking": 5.0})), ("Body", json!({"size": 24.0})), ("Bare", json!({}))] {
        d.para_styles.push(TextStyleDef { char_attrs: attrs(chars), ..TextStyleDef::new(name, Default::default()) });
    }
    let styles = TypeStyles::of(&d);
    assert!(styles.holds_chars());
    let look = |st: &CharStyle| (st.size, st.tracking, st.h_scale);
    assert_eq!(look(&styles.base(None)), (11.0, 5.0, 90.0));
    assert_eq!(look(&styles.base(Some("Body"))), (24.0, 5.0, 90.0));
    assert_eq!(look(&styles.base(Some("Bare"))), look(&styles.base(None)));
    let mut changes = TypeChanges::new(styles.clone(), styles.clone());
    let base = styles.base(None);
    let emphasis = CharStyle { style_name: Some("Emphasis".into()), tracking: 50.0, ..base.clone() };
    let own_size = CharStyle { size: 30.0, ..base.clone() };
    let mut moved = |cur: &CharStyle| changes.follow(None, Some("Body"), cur).as_ref().map(look);
    assert_eq!(moved(&base), Some((24.0, 5.0, 90.0)));
    assert_eq!(moved(&emphasis), Some((24.0, 50.0, 90.0)));
    assert_eq!(moved(&own_size), None, "its own size stays");
    // Clearing overrides keeps the character style's tracking.
    let loose = CharStyle { size: 30.0, tracking: 70.0, h_scale: 200.0, ..emphasis };
    assert_eq!(changes.clear(None, Some("Body"), &loose).as_ref().map(look), Some((24.0, 50.0, 200.0)));
    // Without character attributes nothing changes.
    let none = TypeStyles::of(&crate::Document::new(100.0, 100.0));
    assert!(!none.holds_chars());
    assert_eq!(TypeChanges::new(none.clone(), none).follow(None, Some("Body"), &base), None);
}

/// What new type was given by neither a style nor a person is saved only when there is such a value.
/// A character saved without it reads as one that has none, and an unknown language as no value.
#[test]
fn the_values_new_type_was_made_with_are_saved_only_when_set() {
    use serde_json::json;
    let plain = CharStyle { language: Some("de".into()), char_align: CharAlign::EmBoxCenter, ..CharStyle::default() };
    let mut saved = serde_json::to_value(&plain).unwrap();
    assert_eq!(saved.get("newType"), None);
    assert_eq!(serde_json::from_value::<CharStyle>(saved.clone()).unwrap().new_type, NewTypeDefaults::default());
    let made = NewTypeDefaults { language: Some("de"), char_align: Some(CharAlign::EmBoxCenter) };
    assert_eq!(
        serde_json::to_value(CharStyle { new_type: made, ..plain.clone() }).unwrap()["newType"],
        json!({"language": "de", "charAlign": "emBoxCenter"})
    );
    for (file, read) in [
        (json!({"language": "de", "charAlign": "emBoxCenter"}), made),
        (json!({"language": "de"}), NewTypeDefaults { language: Some("de"), char_align: None }),
        (json!({"language": "no such language"}), NewTypeDefaults::default()),
    ] {
        saved["newType"] = file;
        assert_eq!(serde_json::from_value::<CharStyle>(saved.clone()).unwrap(), CharStyle { new_type: read, ..plain.clone() });
    }
}

/// Type that still has the language and the Character Alignment it was made with takes a paragraph
/// style's, and gets its own back from a style that sets none. Without a record of them, or once a
/// person set the same values, both are overrides.
#[test]
fn values_nobody_set_follow_the_paragraph_style() {
    use serde_json::json;
    let mut d = crate::Document::new(100.0, 100.0);
    let chars = attrs(json!({"language": "fr", "charAlign": "icfTop"}));
    d.para_styles.push(TextStyleDef { char_attrs: chars, ..TextStyleDef::new("Body", Default::default()) });
    let styles = TypeStyles::of(&d);
    let mut changes = TypeChanges::new(styles.clone(), styles);
    let made = NewTypeDefaults { language: Some("de"), char_align: Some(CharAlign::EmBoxCenter) };
    let new = CharStyle { language: Some("de".into()), char_align: CharAlign::EmBoxCenter, new_type: made, ..CharStyle::default() };
    let body = changes.follow(None, Some("Body"), &new).unwrap();
    assert_eq!((body.language.as_deref(), body.char_align, body.new_type), (Some("fr"), CharAlign::IcfTop, made));
    assert_eq!(changes.follow(Some("Body"), None, &body), Some(new.clone()));
    assert_eq!(changes.clear(Some("Body"), None, &CharStyle { language: Some("tr".into()), ..body }), Some(new.clone()));
    let mut set = new.clone();
    set.choose_language(Some("de".into()));
    set.choose_char_align(CharAlign::EmBoxCenter);
    assert_eq!(set, CharStyle { new_type: NewTypeDefaults::default(), ..new });
    assert_eq!(changes.follow(None, Some("Body"), &set), None);
}

/// New type is in the document's language where no style sets one: it takes a paragraph style's
/// language, as type in the default language does, and goes back to the document's. A language set on
/// the character, or given by the Normal character style, is another matter.
#[test]
fn type_in_the_documents_language_takes_a_paragraph_styles() {
    use serde_json::json;
    let mut d = crate::Document::new(100.0, 100.0);
    d.setup.language = "German".into();
    d.para_styles.push(TextStyleDef { char_attrs: attrs(json!({"language": "fr"})), ..TextStyleDef::new("Body", Default::default()) });
    let german = crate::setup::char_language("German").unwrap();
    assert!(german.is_some());
    let styles = TypeStyles::of(&d);
    assert_eq!(styles.new_type().language.as_deref(), german);
    let mut changes = TypeChanges::new(styles.clone(), styles);
    let set = |l: Option<&str>| CharStyle { language: l.map(str::to_string), ..CharStyle::default() };
    let french = Some(Some("fr".to_string()));
    assert_eq!(changes.follow(None, Some("Body"), &set(german)).map(|st| st.language), french);
    assert_eq!(changes.follow(None, Some("Body"), &set(None)).map(|st| st.language), french);
    assert_eq!(changes.follow(None, Some("Body"), &set(Some("tr"))), None, "its own language stays");
    assert_eq!(changes.follow(Some("Body"), None, &set(Some("fr"))).map(|st| st.language), Some(german.map(str::to_string)));
    // The default language in the Normal character style leaves new type in the document's.
    d.char_styles.push(TextStyleDef::new(NORMAL_CHAR, attrs(json!({"language": null}))));
    let styles = TypeStyles::of(&d);
    assert_eq!(styles.new_type().language.as_deref(), german);
    assert_eq!(TypeChanges::new(styles.clone(), styles).follow(None, Some("Body"), &set(german)).map(|st| st.language), french);
    d.char_styles.pop();
    // With a language in the Normal character style, the document's is one set on the character.
    d.char_styles.push(TextStyleDef::new(NORMAL_CHAR, attrs(json!({"language": "it"}))));
    let styles = TypeStyles::of(&d);
    assert_eq!(styles.new_type().language.as_deref(), Some("it"));
    assert_eq!(TypeChanges::new(styles.clone(), styles).follow(None, Some("Body"), &set(german)), None);
}

/// A style that gives another font drops the old font's Variable Font settings, and a style's
/// attributes that a file gives and no style sets are left out.
#[test]
fn a_paragraph_styles_font_drops_the_old_fonts_settings() {
    use serde_json::json;
    let mut d = crate::Document::new(100.0, 100.0);
    let chars = json!({"font_family": "Other Family", "style_name": "Injected", "kerningBefore": 40.0});
    d.para_styles.push(TextStyleDef { char_attrs: attrs(chars), ..TextStyleDef::new("Body", Default::default()) });
    let styles = TypeStyles::of(&d);
    let plain = styles.base(None);
    let cur = CharStyle { font_version: Some("1.0".into()), font_axes: [("wght".to_string(), 500.0)].into_iter().collect(), ..plain };
    let st = TypeChanges::new(styles.clone(), styles).follow(None, Some("Body"), &cur).unwrap();
    assert_eq!((st.font_family.as_str(), st.font_version, st.font_axes.len()), ("Other Family", None, 0));
    assert_eq!((st.style_name, st.kerning_before), (None, cur.kerning_before));
}

/// The Variable Font settings of `[Normal Paragraph Style]` are for the font under it, also when
/// `[Normal Character Style]` is the one that names it: a paragraph style that names the same font
/// keeps them, and one that names another font does not.
#[test]
fn a_paragraph_style_that_repeats_the_normal_font_keeps_its_settings() {
    use serde_json::json;
    let mut d = crate::Document::new(100.0, 100.0);
    d.char_styles.push(TextStyleDef::new(NORMAL_CHAR, attrs(json!({"font_family": "Lead", "font_style": "Bold"}))));
    let styles = [
        (NORMAL_PARA, json!({"fontAxes": {"wght": 500.0}})),
        ("Same", json!({"font_family": "Lead", "font_style": "Bold"})),
        ("Other", json!({"font_family": "Lead", "font_style": "Light"})),
    ];
    for (name, chars) in styles {
        d.para_styles.push(TextStyleDef { char_attrs: attrs(chars), ..TextStyleDef::new(name, Default::default()) });
    }
    let styles = TypeStyles::of(&d);
    let axes = |para| styles.base(Some(para)).font_axes.get("wght").copied();
    assert_eq!(axes("Same"), Some(500.0));
    assert_eq!(axes("Other"), None);
}

/// A character style that names the font of `[Normal Character Style]` has that font's settings
/// except under a paragraph style in another font, so a change of paragraph style brings them back
/// and drops them again though neither paragraph style sets any.
#[test]
fn a_change_of_paragraph_font_brings_back_the_normal_fonts_settings() {
    use serde_json::json;
    let mut d = crate::Document::new(100.0, 100.0);
    d.char_styles.push(TextStyleDef::new(NORMAL_CHAR, attrs(json!({"font_family": "Lead", "fontAxes": {"wght": 300.0}}))));
    d.char_styles.push(TextStyleDef::new("Word", attrs(json!({"font_family": "Lead"}))));
    d.para_styles.push(TextStyleDef { char_attrs: attrs(json!({"font_family": "Other"})), ..TextStyleDef::new("Body", Default::default()) });
    let styles = TypeStyles::of(&d);
    let mut changes = TypeChanges::new(styles.clone(), styles.clone());
    let mut word = styles.layered(Some("Body"), Some("Word"));
    word.style_name = Some("Word".into());
    assert_eq!((word.font_family.as_str(), word.font_axes.len()), ("Lead", 0));
    let plain = changes.follow(Some("Body"), None, &word).unwrap();
    assert_eq!((plain.font_family.as_str(), plain.font_axes.get("wght")), ("Lead", Some(&300.0)));
    assert_eq!(changes.follow(None, Some("Body"), &plain).map(|st| st.font_axes.len()), Some(0));
    // Settings set on the character stay.
    let own = CharStyle { font_axes: [("wght".to_string(), 700.0)].into_iter().collect(), ..plain };
    assert_eq!(changes.follow(None, Some("Body"), &own), None);
}

/// A paragraph style's version and Variable Font settings are for its own font: a character set in
/// another font gets neither, and one that goes back to the font under the style gets that font's.
#[test]
fn a_paragraph_styles_font_settings_stay_with_its_font() {
    use serde_json::json;
    let axes = |v: f64| [("wght".to_string(), v)].into_iter().collect::<std::collections::BTreeMap<_, _>>();
    let mut d = crate::Document::new(100.0, 100.0);
    d.char_styles.push(TextStyleDef::new(NORMAL_CHAR, attrs(json!({"font_family": "Under", "fontAxes": {"wght": 300.0}}))));
    let chars = json!({"font_family": "Lead", "fontAxes": {"wght": 500.0}, "font_version": "1.0", "size": 20.0});
    d.para_styles.push(TextStyleDef { char_attrs: attrs(chars), ..TextStyleDef::new("Body", Default::default()) });
    let styles = TypeStyles::of(&d);
    let mut changes = TypeChanges::new(styles.clone(), styles.clone());
    let word = CharStyle { font_family: "Word".into(), ..CharStyle::default() };
    let st = changes.follow(None, Some("Body"), &word).unwrap();
    assert_eq!((st.font_family.as_str(), st.font_version, st.font_axes.len(), st.size), ("Word", None, 0, 20.0));
    // Set in the style's font by hand, a word keeps its own settings.
    let same = CharStyle { font_family: "Lead".into(), ..CharStyle::default() };
    let st = changes.follow(None, Some("Body"), &same).unwrap();
    assert_eq!((st.font_family.as_str(), st.font_version, st.font_axes.len(), st.size), ("Lead", None, 0, 20.0));
    let st = changes.clear(None, Some("Body"), &word).unwrap();
    assert_eq!((st.font_family.as_str(), st.font_version.as_deref(), &st.font_axes), ("Lead", Some("1.0"), &axes(500.0)));
    let back = changes.follow(Some("Body"), None, &styles.base(Some("Body"))).unwrap();
    assert_eq!((back.font_family.as_str(), back.font_version, back.font_axes), ("Under", None, axes(300.0)));
}

/// A type path's own fill and stroke are saved only when set, read back as saved, and point type,
/// which has no type path, shows none.
#[test]
fn a_type_paths_paint_is_saved_only_when_set() {
    let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) };
    let bare = serde_json::to_value(&t).unwrap();
    assert!(bare.get("typePath").is_none());
    assert!(serde_json::from_value::<TextObject>(bare).unwrap().type_path_paint.is_none());
    let ap = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 2.0);
    t.type_path_paint = Some(Box::new(ap.clone()));
    let saved = serde_json::to_value(&t).unwrap();
    assert!(saved.get("typePath").is_some());
    let back = serde_json::from_value::<TextObject>(saved).unwrap();
    assert_eq!(back.type_path_appearance(), Some(&ap));
    assert!(back.type_path_outset() >= 1.0, "half the 2 pt stroke at least");
    let point = TextObject { kind: TextKind::Point, ..back };
    assert!(point.type_path_appearance().is_none() && point.type_path_outline().is_none());
}

/// Dynamic Text is off for new type and for type saved before it, and saved only when on.
#[test]
fn dynamic_text_is_saved_only_when_on() {
    let t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
    assert!(!t.dynamic_text);
    let off = serde_json::to_value(&t).unwrap();
    assert!(off.get("dynamicText").is_none());
    assert!(!serde_json::from_value::<TextObject>(off).unwrap().dynamic_text);
    let on = TextObject { dynamic_text: true, ..t };
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(saved["dynamicText"], true);
    assert!(serde_json::from_value::<TextObject>(saved).unwrap().dynamic_text);
}

/// Area type made in a new frame has its lines measured by their cap height, and saves that; type
/// saved without it reads as off and stays so when its frame changes.
#[test]
fn cap_height_lines_are_on_in_a_new_frame_and_off_in_older_type() {
    let frame = |w: f64| craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, w, 50.0));
    let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
    assert!(serde_json::to_value(&t).unwrap().get("capHeightLines").is_none());
    t.set_new_frame(frame(100.0));
    let mut saved = serde_json::to_value(&t).unwrap();
    assert_eq!(saved["capHeightLines"], true);
    assert!(serde_json::from_value::<TextObject>(saved.clone()).unwrap().cap_height_lines);
    saved.as_object_mut().unwrap().remove("capHeightLines");
    let mut old = serde_json::from_value::<TextObject>(saved).unwrap();
    assert!(old.reframe(frame(80.0)).is_some());
    assert!(!old.cap_height_lines);
}

/// Area type made in a new frame has its first baseline measured by its font's letters, and saves
/// that. Type saved without a measure has the font's metrics, also when its frame changes, and saves
/// without one again. A measure that isn't one doesn't read.
#[test]
fn a_first_baseline_is_measured_by_letters_in_a_new_frame_and_by_the_font_in_older_type() {
    let frame = |w: f64| craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, w, 50.0));
    let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
    t.area.first_baseline = FirstBaseline::EmBoxHeight;
    t.set_new_frame(frame(100.0));
    let mut saved = serde_json::to_value(&t).unwrap();
    assert_eq!(saved["area"]["firstBaselineMeasure"], "letters");
    assert_eq!(serde_json::from_value::<TextObject>(saved.clone()).unwrap().area.measure(), FirstBaselineMeasure::Letters);
    saved["area"].as_object_mut().unwrap().remove("firstBaselineMeasure");
    let mut old = serde_json::from_value::<TextObject>(saved.clone()).unwrap();
    assert!(old.reframe(frame(80.0)).is_some());
    assert_eq!(old.area.measure(), FirstBaselineMeasure::Font);
    assert_eq!(serde_json::to_value(&old).unwrap()["area"], saved["area"]);
    saved["area"]["firstBaselineMeasure"] = "ink".into();
    assert!(serde_json::from_value::<TextObject>(saved).is_err());
}

/// A frame is an upright box when its outline runs along the box's sides, drawn with lines or with
/// straight curves. A curve or a closing line across the box makes it a shaped frame, even with all
/// its points at the box's corners.
#[test]
fn a_curve_between_a_boxs_corners_makes_a_shaped_frame() {
    let frames = [
        ("M0,0 L100,0 L100,100 L0,100 Z", false),
        ("M0,0 C0,0 100,0 100,0 C100,0 100,100 100,100 L0,100 Z", false),
        ("M0,0 C0,0 100,0 100,100 L0,100 Z", true),
        ("M0,0 Q100,0 100,100 L0,100 Z", true),
        ("M0,0 L100,0 L100,100 L0,100 L100,100 Z", true),
    ];
    for (outline, shaped) in frames {
        let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        t.set_new_frame(craft_geom::PathData::from_bezpath(&kurbo::BezPath::from_svg(outline).unwrap()));
        assert_eq!(t.in_shaped_frame(), shaped, "{outline}");
    }
}

/// Character Direction is saved only when set, and styles written before it existed read as
/// Default.
#[test]
fn character_direction_is_saved_only_when_set() {
    let st = CharStyle::default();
    assert_eq!(st.char_direction, None);
    assert!(serde_json::to_value(&st).unwrap().get("charDirection").is_none());
    for (d, key) in [(ParaDirection::LeftToRight, "leftToRight"), (ParaDirection::RightToLeft, "rightToLeft")] {
        let set = CharStyle { char_direction: Some(d), ..CharStyle::default() };
        assert_eq!(serde_json::to_value(&set).unwrap()["charDirection"], key);
        assert_eq!(serde_json::from_value::<CharStyle>(serde_json::to_value(&set).unwrap()).unwrap(), set);
    }
    let old = serde_json::to_value(&st).unwrap();
    assert_eq!(serde_json::from_value::<CharStyle>(old).unwrap().char_direction, None);
}

/// Ruby saves with the type and a file saved before it (no `ruby` key) reads with none.
#[test]
fn ruby_is_saved_and_missing_ruby_reads_as_none() {
    let mut t = TextObject::point(Point::ZERO, "漢字", CharStyle::default());
    t.ruby = vec![RubySpan { size_percent: 40.0, overhang: false, ..RubySpan::new(0, 6, "かんじ") }];
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains("かんじ"));
    let back: TextObject = serde_json::from_str(&json).unwrap();
    assert_eq!(back.ruby, t.ruby);
    assert!((back.ruby[0].size_percent - 40.0).abs() < 1e-9 && !back.ruby[0].overhang);
    // Old files have no `ruby` key: none.
    let mut old: serde_json::Value = serde_json::from_str(&json).unwrap();
    old.as_object_mut().unwrap().remove("ruby");
    assert!(serde_json::from_value::<TextObject>(old).unwrap().ruby.is_empty());
    // A damaged file's range past the text and its empty reading are clamped away.
    let mut damaged = t.clone();
    damaged.ruby = vec![RubySpan::new(0, 10_000, "かんじ"), RubySpan::new(3, 2, " "), RubySpan::new(0, 3, "")];
    damaged.normalize_ruby();
    assert_eq!((damaged.ruby[0].start, damaged.ruby[0].end), (0, 6));
}

/// Digits map every digit of the three sets into the chosen one, leave the rest alone, and
/// are saved only when set.
#[test]
fn digits_map_between_the_numeral_systems() {
    let map = |d: Digits, s: &str| -> String { s.chars().map(|c| d.map(c)).collect() };
    for s in ["0123456789", "٠١٢٣٤٥٦٧٨٩", "۰۱۲۳۴۵۶۷۸۹"] {
        assert_eq!(map(Digits::Default, s), s);
        assert_eq!(map(Digits::Arabic, s), "0123456789");
        assert_eq!(map(Digits::Hindi, s), "٠١٢٣٤٥٦٧٨٩");
        assert_eq!(map(Digits::Farsi, s), "۰۱۲۳۴۵۶۷۸۹");
    }
    // Letters, punctuation and other scripts' digits (Devanagari ३) are not digits of these sets.
    assert_eq!(map(Digits::Hindi, "a-Z ३ ٪ ۔"), "a-Z ३ ٪ ۔");
    let st = CharStyle::default();
    assert!(serde_json::to_value(&st).unwrap().get("digits").is_none());
    let farsi = CharStyle { digits: Digits::Farsi, ..CharStyle::default() };
    assert_eq!(serde_json::to_value(&farsi).unwrap()["digits"], "farsi");
    // Styles written before the attribute existed (no `digits` key) read as Default.
    let old = serde_json::to_value(&st).unwrap();
    assert_eq!(serde_json::from_value::<CharStyle>(old).unwrap().digits, Digits::Default);
    assert_eq!(serde_json::from_value::<CharStyle>(serde_json::to_value(&farsi).unwrap()).unwrap(), farsi);
}

/// The font height reference is the em box by default and is saved only when it is another.
#[test]
fn font_height_reference_is_saved_only_when_not_the_em_box() {
    let st = CharStyle::default();
    assert_eq!(st.font_height_reference, FontHeightReference::EmBox);
    assert!(serde_json::to_value(&st).unwrap().get("fontHeightReference").is_none());
    for (r, key) in
        [(FontHeightReference::CapHeight, "capHeight"), (FontHeightReference::XHeight, "xHeight"), (FontHeightReference::IcfBox, "icfBox")]
    {
        let set = CharStyle { font_height_reference: r, ..CharStyle::default() };
        assert_eq!(serde_json::to_value(&set).unwrap()["fontHeightReference"], key);
        assert_eq!(serde_json::from_value::<CharStyle>(serde_json::to_value(&set).unwrap()).unwrap(), set);
    }
    // Styles written before the attribute existed read as the em box.
    let old = serde_json::to_value(&st).unwrap();
    assert_eq!(serde_json::from_value::<CharStyle>(old).unwrap().font_height_reference, FontHeightReference::EmBox);
}

/// Insert Aki Left and Right are 0 by default and saved only when not 0, each side on its own;
/// styles written before them read as 0, and a value out of range from a file is kept from 0 to one
/// em.
#[test]
fn insert_aki_is_saved_only_when_set() {
    let st = CharStyle::default();
    assert_eq!((st.aki_left, st.aki_right), (0.0, 0.0));
    let saved = serde_json::to_value(&st).unwrap();
    assert!(saved.get("akiLeft").is_none() && saved.get("akiRight").is_none());
    for set in [
        CharStyle { aki_left: 250.0, ..CharStyle::default() },
        CharStyle { aki_right: 500.0, ..CharStyle::default() },
        CharStyle { aki_left: 125.5, aki_right: 1000.0, ..CharStyle::default() },
    ] {
        let saved = serde_json::to_value(&set).unwrap();
        assert_eq!(saved.get("akiLeft").and_then(serde_json::Value::as_f64).unwrap_or(0.0), set.aki_left);
        assert_eq!(saved.get("akiRight").and_then(serde_json::Value::as_f64).unwrap_or(0.0), set.aki_right);
        assert_eq!(saved.get("akiLeft").is_some(), set.aki_left != 0.0);
        assert_eq!(serde_json::from_value::<CharStyle>(saved).unwrap(), set);
    }
    let old = serde_json::to_value(&st).unwrap();
    let read = serde_json::from_value::<CharStyle>(old).unwrap();
    assert_eq!((read.aki_left, read.aki_right), (0.0, 0.0));
    let mut damaged = CharStyle { aki_left: -20.0, aki_right: 4000.0, ..CharStyle::default() };
    damaged.keep_dimensions_in_range();
    assert_eq!((damaged.aki_left, damaged.aki_right), (0.0, MAX_AKI));
    let mut damaged = CharStyle { aki_left: f64::NAN, aki_right: f64::INFINITY, ..CharStyle::default() };
    damaged.keep_dimensions_in_range();
    assert_eq!((damaged.aki_left, damaged.aki_right), (0.0, MAX_AKI));
    // A character style from a file is kept in range the same way.
    let mut d = crate::Document::new(100.0, 100.0);
    let attrs = serde_json::json!({"akiLeft": 5000, "akiRight": -1});
    d.char_styles.push(TextStyleDef::new("Spaced", attrs.as_object().cloned().unwrap_or_default()));
    d.keep_values_in_range();
    assert_eq!((d.char_styles[0].attrs["akiLeft"].as_f64(), d.char_styles[0].attrs["akiRight"].as_f64()), (Some(MAX_AKI), Some(0.0)));
}

/// Characters from a file without paint opacities, as earlier versions saved them, are opaque. An opacity is
/// saved only below 100%, and one out of range is brought into it.
#[test]
fn paint_opacity_is_saved_only_when_set() {
    let old = serde_json::to_value(CharStyle::default()).unwrap();
    assert!(old.get("fill_opacity").is_none() && old.get("stroke_opacity").is_none(), "{old}");
    let read = serde_json::from_value::<CharStyle>(old).unwrap();
    assert_eq!((read.fill_opacity, read.stroke_opacity), (1.0, 1.0));
    let set = CharStyle { fill_opacity: 0.25, stroke_opacity: 0.0, ..CharStyle::default() };
    let saved = serde_json::to_value(&set).unwrap();
    assert_eq!((saved["fill_opacity"].as_f64(), saved["stroke_opacity"].as_f64()), (Some(0.25), Some(0.0)));
    assert_eq!(serde_json::from_value::<CharStyle>(saved).unwrap(), set);
    let mut damaged = CharStyle { fill_opacity: 7.0, stroke_opacity: f32::NAN, ..CharStyle::default() };
    damaged.keep_dimensions_in_range();
    assert_eq!((damaged.fill_opacity, damaged.stroke_opacity), (1.0, 1.0));
}

/// Adjust Horizontal and Vertical Diacritic Position are 0 by default and saved only when not 0,
/// each on its own; styles written before them read as 0, and a value out of range from a file is
/// kept within one em either way.
#[test]
fn diacritic_positions_are_saved_only_when_set() {
    let st = CharStyle::default();
    assert_eq!((st.diacritic_horizontal, st.diacritic_vertical), (0.0, 0.0));
    let saved = serde_json::to_value(&st).unwrap();
    assert!(saved.get("diacriticHorizontal").is_none() && saved.get("diacriticVertical").is_none());
    for set in [
        CharStyle { diacritic_horizontal: -250.0, ..CharStyle::default() },
        CharStyle { diacritic_vertical: 500.0, ..CharStyle::default() },
        CharStyle { diacritic_horizontal: 12.5, diacritic_vertical: -1000.0, ..CharStyle::default() },
    ] {
        let saved = serde_json::to_value(&set).unwrap();
        assert_eq!(saved.get("diacriticHorizontal").and_then(serde_json::Value::as_f64).unwrap_or(0.0), set.diacritic_horizontal);
        assert_eq!(saved.get("diacriticVertical").and_then(serde_json::Value::as_f64).unwrap_or(0.0), set.diacritic_vertical);
        assert_eq!(saved.get("diacriticHorizontal").is_some(), set.diacritic_horizontal != 0.0);
        assert_eq!(saved.get("diacriticVertical").is_some(), set.diacritic_vertical != 0.0);
        assert_eq!(serde_json::from_value::<CharStyle>(saved).unwrap(), set);
    }
    let mut damaged = CharStyle { diacritic_horizontal: -4000.0, diacritic_vertical: 4000.0, ..CharStyle::default() };
    damaged.keep_dimensions_in_range();
    assert_eq!((damaged.diacritic_horizontal, damaged.diacritic_vertical), (-MAX_DIACRITIC_POSITION, MAX_DIACRITIC_POSITION));
    let mut damaged = CharStyle { diacritic_horizontal: f64::NAN, diacritic_vertical: f64::NEG_INFINITY, ..CharStyle::default() };
    damaged.keep_dimensions_in_range();
    assert_eq!((damaged.diacritic_horizontal, damaged.diacritic_vertical), (0.0, -MAX_DIACRITIC_POSITION));
    // A character style from a file is kept in range the same way.
    let mut d = crate::Document::new(100.0, 100.0);
    let attrs = serde_json::json!({"diacriticHorizontal": 5000, "diacriticVertical": -5000});
    d.char_styles.push(TextStyleDef::new("Moved", attrs.as_object().cloned().unwrap_or_default()));
    d.keep_values_in_range();
    let kept = |key: &str| d.char_styles[0].attrs[key].as_f64();
    assert_eq!((kept("diacriticHorizontal"), kept("diacriticVertical")), (Some(MAX_DIACRITIC_POSITION), Some(-MAX_DIACRITIC_POSITION)));
}

/// Tsume is 0 by default and saved only when not 0; styles written before it read as 0, and a
/// value out of range from a file, in a run or a character style, is kept from 0 to 100.
#[test]
fn tsume_is_saved_only_when_set_and_kept_in_range() {
    let st = CharStyle::default();
    assert_eq!(st.tsume, 0.0);
    let saved = serde_json::to_value(&st).unwrap();
    assert!(saved.get("tsume").is_none());
    let read = serde_json::from_value::<CharStyle>(saved).unwrap();
    assert_eq!(read.tsume, 0.0);
    let set = CharStyle { tsume: 37.5, ..CharStyle::default() };
    let saved = serde_json::to_value(&set).unwrap();
    assert_eq!(saved.get("tsume").and_then(serde_json::Value::as_f64), Some(37.5));
    assert_eq!(serde_json::from_value::<CharStyle>(saved).unwrap(), set);
    for (stored, kept) in [(-5.0, 0.0), (250.0, MAX_TSUME), (f64::NAN, 0.0), (f64::INFINITY, MAX_TSUME), (50.0, 50.0)] {
        let mut damaged = CharStyle { tsume: stored, ..CharStyle::default() };
        damaged.keep_dimensions_in_range();
        assert_eq!(damaged.tsume, kept, "{stored}");
    }
    let mut d = crate::Document::new(100.0, 100.0);
    for tsume in [500, -1] {
        let attrs = serde_json::json!({ "tsume": tsume });
        d.char_styles.push(TextStyleDef::new(format!("Tight {tsume}"), attrs.as_object().cloned().unwrap_or_default()));
    }
    d.keep_values_in_range();
    assert_eq!((d.char_styles[0].attrs["tsume"].as_f64(), d.char_styles[1].attrs["tsume"].as_f64()), (Some(MAX_TSUME), Some(0.0)));
}

/// The Warichu Settings Line Breaking Options are 1 by default and saved only when not 1; styles
/// written before them read as 1, and a value out of range from a file, in a run or a character
/// style, is kept within 1 to 10.
#[test]
fn warichu_break_chars_are_saved_only_when_set_and_kept_in_range() {
    let saved = serde_json::to_value(CharStyle::default()).unwrap();
    assert!(saved.get("warichuCharsBefore").is_none() && saved.get("warichuCharsAfter").is_none());
    // A style written before the options: the saved default, which holds neither key.
    let read = serde_json::from_value::<CharStyle>(saved).unwrap();
    assert_eq!((read.warichu_chars_before, read.warichu_chars_after), (1, 1));
    let set = CharStyle { warichu_chars_before: 3, ..CharStyle::default() };
    let saved = serde_json::to_value(&set).unwrap();
    assert_eq!(saved.get("warichuCharsBefore").and_then(serde_json::Value::as_u64), Some(3));
    assert!(saved.get("warichuCharsAfter").is_none());
    assert_eq!(serde_json::from_value::<CharStyle>(saved).unwrap(), set);
    let mut damaged = CharStyle { warichu_chars_before: 0, warichu_chars_after: 40, ..CharStyle::default() };
    damaged.keep_dimensions_in_range();
    assert_eq!((damaged.warichu_chars_before, damaged.warichu_chars_after), (1, 10));
    let mut d = crate::Document::new(100.0, 100.0);
    let attrs = serde_json::json!({"warichuCharsBefore": 2.6, "warichuCharsAfter": 99, "warichuLines": 0});
    d.char_styles.push(TextStyleDef::new("Breaks", attrs.as_object().cloned().unwrap_or_default()));
    d.keep_values_in_range();
    let kept = |key: &str| d.char_styles[0].attrs[key].as_u64();
    assert_eq!((kept("warichuCharsBefore"), kept("warichuCharsAfter"), kept("warichuLines")), (Some(3), Some(10), Some(1)));
}

/// A saved Warichu Lines or Line Breaking Option that a byte can't hold, or with a fraction,
/// reads, and is then kept within the option's range; a value that is not a number is refused.
#[test]
fn damaged_warichu_counts_are_read_and_kept_in_range() {
    let read = |key: &str, value: serde_json::Value| {
        let mut saved = serde_json::to_value(CharStyle::default()).unwrap();
        saved[key] = value;
        serde_json::from_str::<CharStyle>(&saved.to_string())
    };
    let counts = |s: &CharStyle| [s.warichu_lines, s.warichu_chars_before, s.warichu_chars_after];
    for (i, (key, hi)) in [("warichuLines", 6), ("warichuCharsBefore", 10), ("warichuCharsAfter", 10)].into_iter().enumerate() {
        for (value, want) in [(-1i64, 1), (i64::MIN, 1), (0, 1), (3, 3), (256, hi), (257, hi), (i64::MAX, hi)] {
            let mut style = read(key, value.into()).unwrap();
            // Out of range until it is kept in range, so the style commands can refuse it.
            let unchanged = (1..=i64::from(hi)).contains(&value);
            assert_eq!(style.check_ranges(|k| k == key).is_ok(), unchanged, "{key} {value}");
            style.keep_dimensions_in_range();
            assert_eq!(counts(&style)[i], want, "{key} {value}");
        }
        for (value, want) in [(2.6, 3), (0.2, 1), (-0.5, 1), (99.5, hi), (1e300, hi)] {
            let mut style = read(key, value.into()).unwrap();
            style.keep_dimensions_in_range();
            assert_eq!(counts(&style)[i], want, "{key} {value}");
        }
        for (value, whole) in [(2.5, false), (-1.0, false), (0.0, false), (256.0, false), (3.0, true)] {
            let attrs = serde_json::json!({key: value});
            let checked = CharStyle::check_whole_numbers(attrs.as_object().unwrap());
            assert_eq!(checked.map_err(|e| e.key), if whole { Ok(()) } else { Err(key.to_string()) }, "{key} {value}");
        }
        for value in [serde_json::json!("3"), serde_json::Value::Null] {
            assert!(read(key, value.clone()).is_err(), "{key} {value}");
        }
    }
}

/// A character stroke's weight, miter limit and dashes are kept within the ranges the style
/// commands take. A miter limit saved as null reads as the largest one, and the commands' check of
/// their JSON refuses it.
#[test]
fn character_stroke_numbers_are_kept_in_range() {
    let stroke = |key: &str| ["stroke_width", "stroke_miter_limit", "stroke_dash"].contains(&key);
    let mut style = CharStyle {
        stroke_width: f64::INFINITY,
        stroke_miter_limit: f64::INFINITY,
        stroke_dash: Some(Dash { pattern: vec![1e30, 2.0], offset: 0.0, align_corners: false }),
        ..CharStyle::default()
    };
    assert!(style.check_ranges(stroke).is_err());
    style.keep_stroke_in_range();
    assert_eq!(style.check_ranges(stroke), Ok(()));
    assert_eq!((style.stroke_width, style.stroke_miter_limit), (crate::MAX_COORD, 500.0));
    assert_eq!(style.stroke_dash.as_ref().map(|d| d.pattern.clone()), Some(vec![crate::MAX_COORD, 2.0]));
    let saved = serde_json::to_string(&style).unwrap();
    assert_eq!(serde_json::from_str::<CharStyle>(&saved).unwrap(), style, "{saved}");

    let mut saved = serde_json::to_value(CharStyle::default()).unwrap();
    saved["stroke_miter_limit"] = serde_json::Value::Null;
    assert_eq!(serde_json::from_str::<CharStyle>(&saved.to_string()).unwrap().stroke_miter_limit, 500.0);
    let refused = CharStyle::check_whole_numbers(saved.as_object().unwrap());
    assert_eq!(refused.map_err(|e| e.key), Err("stroke_miter_limit".to_string()));
    saved["stroke_miter_limit"] = serde_json::json!(4.0);
    assert_eq!(CharStyle::check_whole_numbers(saved.as_object().unwrap()), Ok(()));
}

/// A style saved with a null miter limit, a paragraph style's character attributes included, holds
/// the largest one once its file opens, as its type does, so the style commands take it. A style's
/// other nulls and limits stay.
#[test]
fn a_character_styles_null_miter_limit_becomes_the_largest() {
    use serde_json::{Value, json};
    let mut d = crate::Document::new(100.0, 100.0);
    for attrs in [json!({"stroke_miter_limit": null, "leading": null}), json!({"stroke_miter_limit": 4.0}), json!({"size": 12.0})] {
        let attrs = attrs.as_object().cloned().unwrap();
        d.para_styles.push(TextStyleDef { char_attrs: attrs.clone(), ..TextStyleDef::new("Inked", Default::default()) });
        d.char_styles.push(TextStyleDef::new("Inked", attrs));
    }
    d.keep_values_in_range();
    let limit = |attrs: &serde_json::Map<String, Value>| attrs.get("stroke_miter_limit").and_then(Value::as_f64);
    let limits: Vec<Option<f64>> = d.char_styles.iter().map(|s| limit(&s.attrs)).collect();
    assert_eq!(limits, [Some(500.0), Some(4.0), None]);
    assert_eq!(d.para_styles.iter().map(|s| limit(&s.char_attrs)).collect::<Vec<_>>(), limits);
    assert_eq!(d.char_styles[0].attrs.get("leading"), Some(&Value::Null));
    assert_eq!(CharStyle::check_whole_numbers(&d.char_styles[0].attrs), Ok(()));
}

/// Each Indic numeral system draws 0–9 (and the Arabic-Indic sets) as the ten digits of its
/// script's block; every system saves under its id, which reads back, and other names are refused.
#[test]
fn indic_digits_map_to_their_scripts_block() {
    let map = |d: Digits, s: &str| -> String { s.chars().map(|c| d.map(c)).collect() };
    for (d, zero) in [
        (Digits::Devanagari, 0x966),
        (Digits::Bengali, 0x9E6),
        (Digits::Gurmukhi, 0xA66),
        (Digits::Gujarati, 0xAE6),
        (Digits::Odia, 0xB66),
        (Digits::Tamil, 0xBE6),
        (Digits::Telugu, 0xC66),
        (Digits::Kannada, 0xCE6),
        (Digits::Malayalam, 0xD66),
    ] {
        let block: String = (zero..zero + 10).map(|u| char::from_u32(u).unwrap()).collect();
        // test-lint: allow all-unguarded block holds the 10 characters from zero on
        assert!(block.chars().all(char::is_numeric), "{d:?}: {block}");
        for s in ["0123456789", "٠١٢٣٤٥٦٧٨٩", "۰۱۲۳۴۵۶۷۸۹"] {
            assert_eq!(map(d, s), block, "{d:?}");
        }
        assert_eq!(map(d, "a-Z ٪"), "a-Z ٪");
    }
    assert_eq!(map(Digits::Devanagari, "page 12"), "page १२");
    assert_eq!(serde_json::to_value(Digits::Devanagari).unwrap(), "devanagari");
    assert_eq!(serde_json::from_value::<Digits>("farsi".into()).unwrap(), Digits::Farsi);
    assert_eq!(Digits::Malayalam.id(), "malayalam");
    assert_eq!(Digits::from_id("default"), Some(Digits::Default));
    assert_eq!(Digits::from_id("roman"), None);
    assert!(serde_json::from_value::<Digits>("roman".into()).is_err());
}

/// Language is saved only when set; styles written before it existed read as the default.
#[test]
fn language_is_saved_only_when_set() {
    let st = CharStyle::default();
    let old = serde_json::to_value(&st).unwrap();
    assert!(old.get("language").is_none());
    assert_eq!(serde_json::from_value::<CharStyle>(old).unwrap().language, None);
    let turkish = CharStyle { language: Some("tr".into()), ..CharStyle::default() };
    assert_eq!(serde_json::to_value(&turkish).unwrap()["language"], "tr");
    assert_eq!(serde_json::from_value::<CharStyle>(serde_json::to_value(&turkish).unwrap()).unwrap(), turkish);
}

/// Auto leading follows the paragraph's Auto Leading; a set leading doesn't.
#[test]
fn paragraph_effective_leading_follows_auto_leading() {
    let st = CharStyle { size: 10.0, leading: None, ..CharStyle::default() };
    let mut para = ParaStyle::default();
    assert_eq!(para.effective_leading(&st), st.effective_leading(), "default 120%");
    para.justification.auto_leading = 200.0;
    assert_eq!(para.effective_leading(&st), 20.0);
    para.justification.auto_leading = 0.0;
    assert_eq!(para.effective_leading(&st), 0.0);
    let set = CharStyle { leading: Some(14.0), ..st.clone() };
    assert_eq!(para.effective_leading(&set), 14.0);
    para.justification.auto_leading = f64::NAN;
    assert_eq!(para.effective_leading(&st), st.effective_leading(), "not a number");
}

/// A file can't feed layout justification values `text.setFormat` would refuse: each is
/// clamped to its range, one that isn't finite takes its default, and a Minimum, Desired and
/// Maximum out of order go back to their defaults.
#[test]
fn justification_options_read_from_a_file_stay_in_range() {
    let d = JustificationOptions::default();
    let read: ParaStyle = serde_json::from_value(serde_json::json!({
        "justification": {
            "word_spacing": [-5.0, 1e300, 1e308], "letter_spacing": [10.0, 5.0, 20.0],
            "glyph_scaling": [1.0, 100.0, 9e9], "auto_leading": -1e12
        }
    }))
    .unwrap();
    let j = read.justification;
    assert_eq!(j.word_spacing, [0.0, 1000.0, 1000.0]);
    assert_eq!(j.letter_spacing, d.letter_spacing, "out of order");
    assert_eq!(j.glyph_scaling, [50.0, 100.0, 200.0]);
    assert_eq!(j.auto_leading, 0.0);
    let mut j = JustificationOptions {
        word_spacing: [f64::NAN, 100.0, f64::INFINITY],
        letter_spacing: [-1.0, 0.0, f64::NEG_INFINITY],
        auto_leading: f64::NAN,
        ..d.clone()
    };
    j.keep_in_range();
    assert_eq!((j.word_spacing, j.letter_spacing, j.auto_leading), (d.word_spacing, [-1.0, 0.0, 0.0], d.auto_leading));
    let mut same = d.clone();
    same.keep_in_range();
    assert_eq!(same, d);
}

/// Korean Line Break Anywhere is off for a new paragraph and saved only when off; a paragraph
/// saved before it existed, or a text object saved without paragraph attributes, reads with it on,
/// and both values read back as saved.
#[test]
fn korean_line_break_anywhere_is_saved_only_when_off() {
    let off = ParaStyle::default();
    assert!(!off.korean_line_break_anywhere);
    let saved = serde_json::to_value(&off).unwrap();
    assert_eq!(saved["korean_line_break_anywhere"], false);
    assert_eq!(serde_json::from_value::<ParaStyle>(saved).unwrap(), off);
    let on = ParaStyle { korean_line_break_anywhere: true, ..ParaStyle::default() };
    let saved = serde_json::to_value(&on).unwrap();
    assert!(saved.get("korean_line_break_anywhere").is_none());
    assert_eq!(serde_json::from_value::<ParaStyle>(saved).unwrap(), on);
    let old: ParaStyle = serde_json::from_str(r#"{"justify":"Left"}"#).unwrap();
    assert!(old.korean_line_break_anywhere);
    let mut saved = serde_json::to_value(TextObject::point(Point::ZERO, "가나", CharStyle::default())).unwrap();
    assert_eq!(saved["para"]["korean_line_break_anywhere"], false);
    saved.as_object_mut().unwrap().remove("para");
    let old: TextObject = serde_json::from_value(saved).unwrap();
    assert_eq!(old.para, ParaStyle { korean_line_break_anywhere: true, ..ParaStyle::default() });
}

/// Numbered lists: each number style writes its numbers and rolls over (letters after Z,
/// roman numerals in subtractive forms, zero-padded numbers past their digits), the marker adds
/// a period, and the count runs through list paragraphs, skips empty and bulleted ones and
/// starts again after a paragraph in no list. A list from before number styles reads as
/// bulleted, and a bulleted list saves no number style.
#[test]
fn number_styles_write_their_numbers_and_roll_over() {
    let numbers = |style: NumberStyle, ns: &[u32]| ns.iter().map(|&n| style.format(n)).collect::<Vec<_>>();
    assert_eq!(numbers(NumberStyle::Arabic, &[1, 9, 10, 123]), ["1", "9", "10", "123"]);
    assert_eq!(
        numbers(NumberStyle::UpperLetters, &[1, 2, 26, 27, 28, 52, 53, 3999, 4000]),
        ["A", "B", "Z", "AA", "BB", "ZZ", "AAA", &"U".repeat(154), "4000"]
    );
    assert_eq!(numbers(NumberStyle::LowerLetters, &[1, 26, 27]), ["a", "z", "aa"]);
    assert_eq!(
        numbers(NumberStyle::UpperRoman, &[1, 2, 3, 4, 5, 9, 14, 40, 90, 400, 1994, 3999, 4000]),
        ["I", "II", "III", "IV", "V", "IX", "XIV", "XL", "XC", "CD", "MCMXCIV", "MMMCMXCIX", "4000"]
    );
    assert_eq!(numbers(NumberStyle::LowerRoman, &[1, 4, 9, 12]), ["i", "iv", "ix", "xii"]);
    assert_eq!(numbers(NumberStyle::TwoDigits, &[1, 9, 10, 99, 100]), ["01", "09", "10", "99", "100"]);
    assert_eq!(numbers(NumberStyle::ThreeDigits, &[1, 10, 999, 1000]), ["001", "010", "999", "1000"]);
    assert_eq!(ParaList::numbered(NumberStyle::UpperRoman).marker(4), "IV.");
    assert_eq!(ParaList::bulleted(Bullet::Square).marker(4), "\u{25AA}");
    let (num, dot) = (Some(ParaList::numbered(NumberStyle::Arabic)), Some(ParaList::bulleted(Bullet::Dot)));
    let mut count = ListCounts::default();
    let markers: Vec<Option<String>> = [(num, false), (num, true), (dot, false), (num, false), (None, false), (num, false)]
        .iter()
        .map(|&(l, empty)| ParaList::next_marker(l, empty, &mut count))
        .collect();
    assert_eq!(markers, [Some("1.".into()), None, Some("\u{2022}".into()), Some("2.".into()), None, Some("1.".into())]);
    assert_eq!(count.parts(), (1, vec![]));
    let read = |v: serde_json::Value| serde_json::from_value::<ParaList>(v).unwrap();
    assert_eq!(read(serde_json::json!({"bullet": "dash"})), ParaList::bulleted(Bullet::Dash));
    assert_eq!(read(serde_json::json!({"number": "threeDigits"})), ParaList::numbered(NumberStyle::ThreeDigits));
    assert_eq!(serde_json::to_value(ParaList::bulleted(Bullet::Dash)).unwrap(), serde_json::json!({"bullet": "dash"}));
    assert_eq!(
        serde_json::to_value(ParaList::numbered(NumberStyle::LowerRoman)).unwrap(),
        serde_json::json!({"bullet": "dot", "number": "lowerRoman"})
    );
}

/// A list's marker alignment: Left by default and not saved, Right saved as `"align": "right"`;
/// a list saved without it reads as Left.
#[test]
fn a_list_saves_its_marker_alignment_only_when_it_is_right() {
    let right = ParaList::numbered(NumberStyle::Arabic).aligned(ListAlign::Right);
    assert_eq!(ParaList::bulleted(Bullet::Dot).align, ListAlign::Left);
    assert_eq!(serde_json::to_value(right).unwrap(), serde_json::json!({"bullet": "dot", "number": "arabic", "align": "right"}));
    assert_eq!(serde_json::to_value(ParaList::bulleted(Bullet::Dash)).unwrap(), serde_json::json!({"bullet": "dash"}));
    let read = |v: serde_json::Value| serde_json::from_value::<ParaList>(v).unwrap();
    assert_eq!(read(serde_json::json!({"bullet": "dot", "number": "arabic", "align": "right"})), right);
    assert_eq!(read(serde_json::json!({"bullet": "square"})).align, ListAlign::Left);
    assert!(serde_json::from_value::<ParaList>(serde_json::json!({"align": "center"})).is_err());
}

/// Typed list detection: "1.", "1)", "A." and "A)" and a space at the start of a paragraph
/// start a numbered list, and "*", "+", "#" and ">" and a space start a bulleted list with the
/// filled dot, the hollow circle, the filled square and the dash. Other text, the same characters
/// later in a paragraph or without the space, and a paragraph already in a list start nothing.
#[test]
fn typed_list_starts_are_found_at_a_paragraphs_start() {
    let (arabic, letters, dot) =
        (ParaList::numbered(NumberStyle::Arabic), ParaList::numbered(NumberStyle::UpperLetters), ParaList::bulleted(Bullet::Dot));
    let (circle, square, dash) = (ParaList::bulleted(Bullet::Circle), ParaList::bulleted(Bullet::Square), ParaList::bulleted(Bullet::Dash));
    let typed = ["1.", "1)", "A.", "A)", "*", "+", "#", ">"].map(ParaList::typed);
    assert_eq!(typed, [arabic, arabic, letters, letters, dot, circle, square, dash].map(Some));
    for other in ["", "2.", "a.", "a)", "I.", "1", "A", "1:", "-", "•", "1.)", " 1.", "*1", "１."] {
        assert_eq!(ParaList::typed(other), None, "{other:?}");
    }
    let mut t = TextObject::point(Point::ZERO, "Fruit\n1. Apples\nA) x * y\n+ ", CharStyle::default());
    assert_eq!(t.typed_list_at(9), Some((6, arabic)));
    assert_eq!(t.typed_list_at(19), Some((16, letters)));
    assert_eq!(t.typed_list_at(27), Some((25, circle)));
    // Not at the paragraph's start, not right after the space, or past the end.
    for at in [0, 5, 8, 10, 15, 23, 25, 26, 99] {
        assert_eq!(t.typed_list_at(at), None, "{at}");
    }
    let mut styles = t.paragraph_styles();
    styles[1].list = Some(ParaList::bulleted(Bullet::Square));
    t.set_paragraph_styles(styles);
    assert_eq!(t.typed_list_at(9), None, "a list paragraph stays as it is");
    assert_eq!(t.typed_list_at(19), Some((16, letters)));
}

/// List levels: each level counts its own numbers, a deeper paragraph starts its count at 1,
/// a paragraph back at a shallower level goes on with that level's count, and a paragraph in
/// no list starts every level again. A level past the first sets the paragraph 18 pt further
/// in; the file saves the level only when it is not 1, and a level outside 1 to 9 reads as the
/// nearest one. A type object's counts save level 1 and the deeper levels apart.
#[test]
fn list_levels_count_their_own_numbers_and_save_only_past_the_first() {
    let num = |level| Some(ParaList::numbered(NumberStyle::Arabic).at_level(level));
    let dot = |level| Some(ParaList::bulleted(Bullet::Dot).at_level(level));
    let mut counts = ListCounts::default();
    let markers: Vec<Option<String>> = [
        (num(1), false),
        (num(2), false),
        (num(2), false),
        (num(3), false),
        (num(2), true),
        (num(2), false),
        (num(1), false),
        (num(2), false),
        (dot(1), false),
        (num(2), false),
        (num(1), false),
        (None, false),
        (num(2), false),
    ]
    .iter()
    .map(|&(l, empty)| ParaList::next_marker(l, empty, &mut counts))
    .collect();
    let want = ["1.", "1.", "2.", "1.", "", "3.", "2.", "1.", "\u{2022}", "1.", "3.", "", "1."];
    assert_eq!(markers.iter().map(|m| m.as_deref().unwrap_or("")).collect::<Vec<_>>(), want);
    assert_eq!(counts, ListCounts([0, 1, 0, 0, 0, 0, 0, 0, 0]));
    assert_eq!((ParaList::default().level, ParaList::bulleted(Bullet::Dot).depth()), (1, 1));
    assert_eq!([0, 1, 4, 9, 12].map(|l| ParaList::bulleted(Bullet::Dot).at_level(l).depth()), [1, 1, 4, 9, 9]);
    assert_eq!([1, 2, 9].map(|l| ParaList::bulleted(Bullet::Dot).at_level(l).level_indent()), [0.0, 18.0, 144.0]);
    let para = ParaStyle { left_indent: 18.0, list: dot(3), ..Default::default() };
    assert_eq!((para.laid_out_left_indent(), ParaStyle { list: None, ..para.clone() }.laid_out_left_indent()), (54.0, 18.0));
    assert_eq!(serde_json::to_value(dot(1)).unwrap(), serde_json::json!({"bullet": "dot"}));
    assert_eq!(serde_json::to_value(num(4)).unwrap(), serde_json::json!({"bullet": "dot", "number": "arabic", "level": 4}));
    let read = |v: serde_json::Value| serde_json::from_value::<ParaList>(v).unwrap();
    assert_eq!((read(serde_json::json!({"bullet": "dash"})).level, read(serde_json::json!({"level": 4}))), (1, dot(4).unwrap()));
    assert!(serde_json::from_value::<ParaList>(serde_json::json!({"level": "two"})).is_err());
    assert!(serde_json::from_value::<ParaList>(serde_json::json!({"level": 2.5})).is_err());
    let levels = [serde_json::json!(0), serde_json::json!(-1), serde_json::json!(12), serde_json::json!(300), serde_json::json!(u64::MAX)];
    assert_eq!(
        levels.map(|l| read(serde_json::json!({ "level": l })).level),
        [1, 1, 9, 9, 9],
        "a saved level outside 1 to 9 reads as the nearest one"
    );
    let deep = ListCounts([5, 0, 2, 0, 0, 0, 0, 0, 0]);
    assert_eq!(deep.parts(), (5, vec![0, 2]));
    assert_eq!((ListCounts::from_parts(5, &[0, 2]), ListCounts::default().parts()), (deep, (0, vec![])));
    let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
    t.set_list_counts(deep);
    assert_eq!((t.list_count, t.list_level_counts.as_slice(), t.list_counts()), (5, &[0, 2][..], deep));
    let saved = serde_json::to_value(&t).unwrap();
    assert_eq!((&saved["listCount"], &saved["listLevelCounts"]), (&serde_json::json!(5), &serde_json::json!([0, 2])));
    t.set_list_counts(ListCounts::default());
    assert!(serde_json::to_value(&t).unwrap().get("listLevelCounts").is_none(), "no counts past level 1 are saved without them");
    let mut saved = serde_json::to_value(&t).unwrap();
    saved["listLevelCounts"] = serde_json::json!((1..=20).collect::<Vec<u32>>());
    let opened = serde_json::from_value::<TextObject>(saved).unwrap();
    assert_eq!(opened.list_level_counts, (1..=8).collect::<Vec<u32>>(), "a file keeps only the counts of levels 2 to 9");
}

/// A frame saves which of its end paragraphs are in polytonic Greek only when one of them is, so the
/// frames of a symbol's art, which are in no thread, keep their line breaks when a file opens.
#[test]
fn a_frame_saves_its_polytonic_ends_only_when_set() {
    let mut t = TextObject::point(Point::ZERO, "λέγοντες", CharStyle::default());
    assert!(serde_json::to_value(&t).unwrap().get("polytonicEnds").is_none());
    for (first, last, saved_as) in [(true, false, r#"{"first":true}"#), (false, true, r#"{"last":true}"#)] {
        t.polytonic_ends = PolytonicEnds { first, last };
        let saved = serde_json::to_value(&t).unwrap();
        assert_eq!(saved["polytonicEnds"].to_string(), saved_as);
        assert_eq!(serde_json::from_value::<TextObject>(saved).unwrap().polytonic_ends, t.polytonic_ends);
    }
}

/// A frame saves that its first paragraph goes on from another frame, and the character before it that a
/// repeat mark can stand for, only when they are set.
#[test]
fn a_frame_saves_its_continued_paragraph_only_when_set() {
    let mut t = TextObject::point(Point::ZERO, "\u{3005}", CharStyle::default());
    let plain = serde_json::to_value(&t).unwrap();
    assert_eq!([plain.get("firstParaContinues"), plain.get("firstParaLead")], [None, None]);
    (t.first_para_continues, t.first_para_lead) = (true, Some('\u{6642}'));
    let saved = serde_json::to_value(&t).unwrap();
    assert_eq!((&saved["firstParaContinues"], &saved["firstParaLead"]), (&serde_json::json!(true), &serde_json::json!("\u{6642}")));
    let opened = serde_json::from_value::<TextObject>(saved).unwrap();
    assert_eq!((opened.first_para_continues, opened.first_para_lead), (true, Some('\u{6642}')));
}

/// A numbered paragraph given a number shows it, and the numbered paragraphs after it at its level
/// count on from it; deeper levels still count from 1 after it, a bulleted or empty paragraph does
/// not use the number, and a paragraph in no list still starts the count again. The file saves the
/// number only when it is set, and a saved number outside 1 to 999999999 reads as the nearest one.
#[test]
fn a_numbered_paragraph_given_a_number_starts_its_level_count_there() {
    let num = |level, start| Some(ParaList::numbered(NumberStyle::Arabic).at_level(level).starting_at(start));
    let dot = Some(ParaList::bulleted(Bullet::Dot).starting_at(Some(7)));
    let mut counts = ListCounts::default();
    let markers: Vec<Option<String>> = [
        (num(1, None), false),
        (num(1, Some(5)), false),
        (num(1, None), false),
        (num(2, None), false),
        (num(2, Some(1)), false),
        (num(2, None), false),
        (num(1, None), false),
        (num(1, Some(9)), true),
        (num(1, None), false),
        (dot, false),
        (num(1, Some(1)), false),
        (None, false),
        (num(1, None), false),
    ]
    .iter()
    .map(|&(l, empty)| ParaList::next_marker(l, empty, &mut counts))
    .collect();
    let want = ["1.", "5.", "6.", "1.", "1.", "2.", "7.", "", "8.", "\u{2022}", "1.", "", "1."];
    assert_eq!(markers.iter().map(|m| m.as_deref().unwrap_or("")).collect::<Vec<_>>(), want);
    let mut counts = ListCounts::default();
    let roman = Some(ParaList::numbered(NumberStyle::UpperRoman).starting_at(Some(MAX_LIST_START)));
    assert_eq!(ParaList::next_marker(roman, false, &mut counts).as_deref(), Some("999999999."));
    let zero = Some(ParaList::numbered(NumberStyle::Arabic).starting_at(Some(0)));
    assert_eq!(ParaList::next_marker(zero, false, &mut counts).as_deref(), Some("1."), "a number below 1 counts as 1");
    assert_eq!(serde_json::to_value(num(1, None)).unwrap(), serde_json::json!({"bullet": "dot", "number": "arabic"}));
    assert_eq!(serde_json::to_value(num(1, Some(5))).unwrap(), serde_json::json!({"bullet": "dot", "number": "arabic", "start": 5}));
    let read = |v: serde_json::Value| serde_json::from_value::<ParaList>(v).unwrap().start;
    assert_eq!(read(serde_json::json!({"number": "arabic", "start": 5})), Some(5));
    assert_eq!(read(serde_json::json!({"number": "arabic"})), None);
    assert_eq!(read(serde_json::json!({"number": "arabic", "start": null})), None);
    let starts = [serde_json::json!(0), serde_json::json!(-3), serde_json::json!(5_000_000_000_u64), serde_json::json!(u64::MAX)];
    assert_eq!(
        starts.map(|s| read(serde_json::json!({ "number": "arabic", "start": s }))),
        [Some(1), Some(1), Some(MAX_LIST_START), Some(MAX_LIST_START)],
        "a saved number outside 1 to 999999999 reads as the nearest one"
    );
    for bad in [serde_json::json!(2.5), serde_json::json!("5"), serde_json::json!(true)] {
        assert!(serde_json::from_value::<ParaList>(serde_json::json!({ "start": bad })).is_err(), "{bad}");
    }
}

/// Return in a paragraph that its list gives a number makes paragraphs without it, also while
/// every paragraph shares one style; Return at the start of its text moves the number with the
/// text, and Return elsewhere leaves it where it was.
#[test]
fn return_does_not_copy_a_paragraphs_number() {
    let five = ParaStyle { list: Some(ParaList::numbered(NumberStyle::Arabic).starting_at(Some(5))), ..ParaStyle::default() };
    let starts = |t: &TextObject| t.paragraph_styles().iter().map(|p| p.list.and_then(|l| l.start)).collect::<Vec<_>>();
    // One style for the whole text: Return after "one" splits it.
    let mut t = TextObject::point(Point::ZERO, "onetwo", CharStyle::default());
    t.set_all_paras(five);
    t.splice_paras(3, 3, "\n");
    t.runs[0].text.insert(3, '\n');
    t.normalize_paras();
    assert_eq!(starts(&t), [Some(5), None]);
    assert!(t.para_at(1).list.is_some_and(|l| l.number == Some(NumberStyle::Arabic)), "the new paragraph stays in the list");
    // Return at the start of "two" (a paragraph with a number of its own): the number moves on
    // with the text, and the empty paragraph left before it has none.
    t.edit_paras(Some(1..2), |p| p.list = p.list.map(|l| l.starting_at(Some(8))));
    t.splice_paras(4, 4, "\n\n");
    t.runs[0].text.insert_str(4, "\n\n");
    t.normalize_paras();
    assert_eq!(t.plain_text(), "one\n\n\ntwo");
    assert_eq!(starts(&t), [Some(5), None, None, Some(8)]);
    // A whole paragraph pasted at the start of "two": the number stays with "two".
    t.splice_paras(6, 6, "Pasted\n");
    t.runs[0].text.insert_str(6, "Pasted\n");
    t.normalize_paras();
    assert_eq!(t.plain_text(), "one\n\n\nPasted\ntwo");
    assert_eq!(starts(&t), [Some(5), None, None, None, Some(8)]);
    // "two" replaced by two paragraphs: none of its text is left, so the first new one keeps it.
    t.splice_paras(13, 16, "A\nB");
    t.runs[0].text.replace_range(13..16, "A\nB");
    t.normalize_paras();
    assert_eq!(t.plain_text(), "one\n\n\nPasted\nA\nB");
    assert_eq!(starts(&t), [Some(5), None, None, None, Some(8), None]);
    // Text without a number keeps one style for every paragraph.
    let mut t = TextObject::point(Point::ZERO, "onetwo", CharStyle::default());
    t.set_all_paras(ParaStyle { list: Some(ParaList::numbered(NumberStyle::Arabic)), ..ParaStyle::default() });
    t.splice_paras(3, 3, "\n");
    assert!(t.paras.is_empty());
}

/// In a threaded frame whose first paragraph continues from the frame before, the text at the
/// frame's start is not the start of a paragraph, so typing a list's start there starts nothing.
/// The paragraphs after it still start lists.
#[test]
fn typed_list_starts_skip_a_continued_paragraph() {
    let dot = ParaList::bulleted(Bullet::Dot);
    let mut t = TextObject::point(Point::ZERO, "* Pears\n* ", CharStyle::default());
    assert_eq!(t.typed_list_at(2), Some((0, dot)));
    t.first_para_continues = true;
    assert_eq!(t.typed_list_at(2), None, "a continued paragraph starts no list");
    assert_eq!(t.typed_list_at(10), Some((8, dot)));
}

#[test]
fn character_controls_reject_collapsed_and_nonfinite_transforms() {
    let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
    for matrix in [[0.0; 6], [1.0, 1.0, 2.0, 2.0, 0.0, 0.0], [f64::INFINITY, 0.0, 0.0, 1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 1.0, f64::NAN, 0.0]] {
        t.xf = Affine::new(matrix);
        assert!(t.effective_char_style(&t.first_style()).is_none());
    }
    t.xf = Affine::rotate(0.83);
    assert_eq!(t.effective_char_style(&t.first_style()).unwrap().size, 12.0);
    t.xf = Affine::scale(1e308);
    assert!(t.effective_char_style(&t.first_style()).is_none(), "overflowing point size");
}

#[test]
fn point_text_basics() {
    let t = TextObject::point(Point::new(10.0, 20.0), "Hello", CharStyle::default());
    assert_eq!(t.plain_text(), "Hello");
    let b = t.bounds().unwrap();
    assert!(b.x0 >= 10.0 - 1e-9 && b.y1 > 20.0);
    assert_eq!(CharStyle::default().effective_leading(), 14.399999999999999);
}

fn justified(j: Justify) -> ParaStyle {
    ParaStyle { justify: j, ..ParaStyle::default() }
}

#[test]
fn paragraph_styles_split_merge_and_normalize() {
    let mut t = TextObject::point(Point::ZERO, "one\ntwo\nthree", CharStyle::default());
    assert_eq!((t.paragraph_count(), t.paras.len()), (3, 0), "one style for all: nothing stored");
    assert_eq!(t.paragraphs_in(0, 0), 0..1);
    assert_eq!(t.paragraphs_in(4, 4), 1..2);
    assert_eq!(t.paragraphs_in(2, 9), 0..3);
    assert_eq!(t.paragraphs_in(99, 99), 2..3, "clamped to the text");
    t.edit_paras(Some(1..2), |p| p.justify = Justify::Center);
    let js = |t: &TextObject| t.paragraph_styles().iter().map(|p| p.justify).collect::<Vec<_>>();
    assert_eq!(js(&t), [Justify::Left, Justify::Center, Justify::Left]);
    // Return inside "two": the new paragraph continues its style.
    t.splice_paras(5, 5, "\n");
    t.runs[0].text.insert(5, '\n');
    assert_eq!(js(&t), [Justify::Left, Justify::Center, Justify::Center, Justify::Left]);
    // Deleting the break between "one" and "t": the first paragraph's style wins.
    t.splice_paras(3, 4, "");
    t.runs[0].text.remove(3);
    assert_eq!(t.plain_text(), "onet\nwo\nthree");
    assert_eq!(js(&t), [Justify::Left, Justify::Center, Justify::Left]);
    // An edit that skips the splice is repaired by normalizing (the last style continues).
    t.runs[0].text.push_str("\nfour");
    t.normalize_paras();
    assert_eq!(js(&t), [Justify::Left, Justify::Center, Justify::Left, Justify::Left]);
    // `para` is paragraph 0's; all alike collapses to `para` alone.
    t.edit_paras(Some(0..1), |p| p.justify = Justify::Right);
    assert_eq!(t.para.justify, Justify::Right);
    t.edit_paras(None, |p| p.justify = Justify::Right);
    assert!(t.paras.is_empty() && t.para.justify == Justify::Right);
    // A short list repeats its last entry, a long one is cut.
    t.set_paragraph_styles(vec![justified(Justify::Left), justified(Justify::Center)]);
    assert_eq!(js(&t), [Justify::Left, Justify::Center, Justify::Center, Justify::Center]);
    t.set_paragraph_styles(vec![justified(Justify::Center); 9]);
    assert!(t.paras.is_empty() && t.para.justify == Justify::Center);
    // Old documents (no `paras`) load; new ones keep paragraph 0 in `para`.
    t.edit_paras(Some(3..4), |p| p.space_before = 4.0);
    let json = serde_json::to_value(&t).unwrap();
    assert_eq!(json["para"]["justify"], json["paras"][0]["justify"]);
    let mut old = json.clone();
    old.as_object_mut().unwrap().remove("paras");
    let back: TextObject = serde_json::from_value(old).unwrap();
    assert!(back.paras.is_empty() && back.para_at(3).justify == Justify::Center);
    let back: TextObject = serde_json::from_value(json).unwrap();
    assert_eq!(back.para_at(3).space_before, 4.0);
}

/// Text Flow is saved only when by rows: area type by columns (the default) saves as it did before
/// the option, and files from before it read by columns; other values don't read.
#[test]
fn text_flow_is_saved_only_when_by_rows() {
    let by_columns = serde_json::to_value(AreaOptions::default()).unwrap();
    assert!(by_columns.get("flow").is_none());
    assert_eq!(serde_json::from_value::<AreaOptions>(by_columns).unwrap().flow, TextFlow::Columns);
    let by_rows = serde_json::to_value(AreaOptions { flow: TextFlow::Rows, ..AreaOptions::default() }).unwrap();
    assert_eq!(by_rows["flow"], "rows");
    assert_eq!(serde_json::from_value::<AreaOptions>(by_rows).unwrap().flow, TextFlow::Rows);
    assert!(serde_json::from_value::<AreaOptions>(serde_json::json!({"flow": "diagonal"})).is_err());
}

/// A line shift counts with the First Baseline, its measure and the vertical alignment it was measured
/// with. Top and Justify share the first line's, and only Justify has one for the last line. A First
/// Baseline that is the same by either measure keeps its shift with the other one, and so does vertical
/// type with any First Baseline.
#[test]
fn a_line_shift_counts_with_the_options_it_was_measured_with() {
    use FirstBaselineMeasure::{Font, Letters};
    use VerticalAlign::{Bottom, Center, Justify, Top};
    let with = |measured: VerticalAlign, now: VerticalAlign, (first, last): (f64, f64)| AreaOptions {
        first_baseline: FirstBaseline::CapHeight,
        vertical_align: now,
        line_shift: Some(LineShift { first_baseline: FirstBaseline::CapHeight, first_baseline_measure: Font, vertical_align: measured, first, last }),
        ..AreaOptions::default()
    };
    for (measured, now, shares, want) in [
        (Top, Top, (0.25, 0.5), (0.25, 0.0)),
        (Center, Center, (-0.25, 0.5), (-0.25, 0.0)),
        (Bottom, Bottom, (0.25, 0.5), (0.25, 0.0)),
        (Justify, Justify, (0.25, -0.5), (0.25, -0.5)),
        (Justify, Top, (0.25, -0.5), (0.25, 0.0)),
        (Top, Justify, (0.25, 0.0), (0.25, 0.0)),
        (Top, Center, (0.25, 0.0), (0.0, 0.0)),
        (Center, Top, (0.25, 0.0), (0.0, 0.0)),
        (Center, Bottom, (0.25, 0.0), (0.0, 0.0)),
        (Bottom, Justify, (0.25, 0.0), (0.0, 0.0)),
    ] {
        assert_eq!(with(measured, now, shares).lines_lower(), want, "{shares:?} of {measured:?} with {now:?}");
    }
    let other = AreaOptions { first_baseline: FirstBaseline::XHeight, ..with(Top, Top, (0.25, 0.0)) };
    assert_eq!(other.lines_lower(), (0.0, 0.0), "another First Baseline");
    assert_eq!(AreaOptions::default().lines_lower(), (0.0, 0.0), "type without a shift");
    for (first_baseline, measured, now, want) in [
        (FirstBaseline::Ascent, Font, Font, 0.25),
        (FirstBaseline::Ascent, Letters, Letters, 0.25),
        (FirstBaseline::Ascent, Font, Letters, 0.0),
        (FirstBaseline::Ascent, Letters, Font, 0.0),
        (FirstBaseline::EmBoxHeight, Letters, Letters, 0.25),
        (FirstBaseline::EmBoxHeight, Font, Letters, 0.0),
        (FirstBaseline::CapHeight, Font, Letters, 0.25),
        (FirstBaseline::XHeight, Font, Letters, 0.25),
        (FirstBaseline::Leading, Font, Letters, 0.25),
        (FirstBaseline::Fixed, Font, Letters, 0.25),
    ] {
        let shift = LineShift { first_baseline, first_baseline_measure: measured, vertical_align: Top, first: 0.25, last: 0.0 };
        let area = AreaOptions { first_baseline, first_baseline_measure: now, line_shift: Some(shift), ..AreaOptions::default() };
        assert_eq!(area.lines_lower(), (want, 0.0), "{first_baseline:?} measured by {measured:?}, now by {now:?}");
        let mut t = TextObject::point(Point::ZERO, "Area", CharStyle::default());
        t.area = area;
        assert_eq!(t.lines_lower(), (want, 0.0), "{first_baseline:?} measured by {measured:?}, now by {now:?}");
        t.vertical = true;
        assert_eq!(t.lines_lower(), (0.25, 0.0), "vertical {first_baseline:?} measured by {measured:?}, now by {now:?}");
        t.area.first_baseline = if first_baseline == FirstBaseline::XHeight { FirstBaseline::CapHeight } else { FirstBaseline::XHeight };
        assert_eq!(t.lines_lower(), (0.0, 0.0), "vertical type with another First Baseline than {first_baseline:?}");
    }
}

/// Area type is saved with its line shift only when it has one, and comes back with it. The font's
/// measure is left out, as in the options. A share past the limit is read as 0.
#[test]
fn a_line_shift_is_saved_only_when_set() {
    use serde_json::json;
    assert_eq!(serde_json::to_value(AreaOptions::default()).unwrap().get("lineShift"), None);
    let mut shift = LineShift {
        first_baseline: FirstBaseline::CapHeight,
        first_baseline_measure: FirstBaselineMeasure::Font,
        vertical_align: VerticalAlign::Justify,
        first: 0.25,
        last: -0.5,
    };
    for (first_baseline_measure, last, saved) in [
        (FirstBaselineMeasure::Font, -0.5, json!({"firstBaseline": "capHeight", "verticalAlign": "justify", "first": 0.25, "last": -0.5})),
        (FirstBaselineMeasure::Font, 0.0, json!({"firstBaseline": "capHeight", "verticalAlign": "justify", "first": 0.25})),
        (
            FirstBaselineMeasure::Letters,
            0.0,
            json!({"firstBaseline": "capHeight", "firstBaselineMeasure": "letters", "verticalAlign": "justify", "first": 0.25}),
        ),
    ] {
        (shift.first_baseline_measure, shift.last) = (first_baseline_measure, last);
        let value = serde_json::to_value(AreaOptions { line_shift: Some(shift), ..AreaOptions::default() }).unwrap();
        assert_eq!(value["lineShift"], saved);
        assert_eq!(serde_json::from_value::<AreaOptions>(value).unwrap().line_shift, Some(shift));
    }
    for (first, last, read) in [(1.0, -1.0, (1.0, -1.0)), (1.001, 0.5, (0.0, 0.5)), (0.5, -2.0, (0.5, 0.0))] {
        let area: AreaOptions = serde_json::from_value(json!({
            "verticalAlign": "justify",
            "lineShift": {"verticalAlign": "justify", "first": first, "last": last}
        }))
        .unwrap();
        assert_eq!(area.lines_lower(), read, "{first}, {last}");
    }
}

/// First Baseline Em Box Height saves as `emBoxHeight` with its minimum and reads back; files from
/// before it read their own first baseline as they did, Ascent when they have none.
#[test]
fn em_box_height_first_baseline_is_saved_and_read_back() {
    let set = AreaOptions { first_baseline: FirstBaseline::EmBoxHeight, first_baseline_min: 9.0, ..AreaOptions::default() };
    let saved = serde_json::to_value(&set).unwrap();
    assert_eq!((saved["firstBaseline"].as_str(), saved["firstBaselineMin"].as_f64()), (Some("emBoxHeight"), Some(9.0)));
    assert_eq!(serde_json::from_value::<AreaOptions>(saved).unwrap(), set);
    let old = serde_json::json!({"firstBaseline": "leading", "firstBaselineMin": 3.0});
    assert_eq!(serde_json::from_value::<AreaOptions>(old).unwrap().first_baseline, FirstBaseline::Leading);
    assert_eq!(serde_json::from_value::<AreaOptions>(serde_json::json!({})).unwrap().first_baseline, FirstBaseline::Ascent);
    assert!(serde_json::from_value::<AreaOptions>(serde_json::json!({"firstBaseline": "emBox"})).is_err());
}

/// 120 × 40 area type at (40, 40), its text drawn at twice its size.
fn area_type() -> TextObject {
    let mut t = TextObject::point(Point::ZERO, "Some text", CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 20.0)) };
    t.xf = Affine::translate((40.0, 40.0)) * Affine::scale(2.0);
    t
}

/// Text wraps around a clip group by the objects in its clipping path that clip, not by a symbol
/// instance, a guide or a hidden member there.
#[test]
fn a_clip_group_wraps_by_what_clips_in_its_clipping_path() {
    use crate::{Appearance, Node, NodeId, NodeKind};
    use std::sync::Arc;

    let square = |id: u64, x: f64| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default());
    let shape = Arc::new(square(1, 0.0));
    let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((200.0, 0.0)) });
    let mut guide = square(3, 200.0);
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let mut hidden = square(4, 200.0);
    hidden.visible = false;
    for other in [instance, guide, hidden] {
        let mask = Arc::new(Node::group(NodeId(5), vec![shape.clone(), Arc::new(other)]));
        let clip = Node::new(NodeId(6), NodeKind::Group { children: vec![mask, Arc::new(square(7, 0.0))], clip: true });
        assert_eq!(wrap_outline(&clip).subpaths, shape.path_data().unwrap().subpaths);
    }
}

/// A guide with text wrap options keeps no text away, and one in a group with options adds nothing to the
/// group's outline, also when that group is the clipping path of a clip group.
#[test]
fn a_guide_keeps_no_text_away() {
    use crate::{Node, NodeId, NodeKind};
    use std::sync::Arc;

    let mut guide = clip_member(102, Rect::new(100.0, 40.0, 120.0, 60.0));
    assert_eq!((wrap_outline(&guide).subpaths.len(), crate::text::wrap_outline_units(&guide)), (1, 5), "before it is a guide");
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    assert!(wrap_outline(&guide).is_empty());
    assert_eq!(crate::text::wrap_outline_units(&guide), 0);

    // A live object wraps by its bounds, but not when it holds only guides.
    let art = Arc::new(clip_member(101, Rect::new(60.0, 40.0, 80.0, 60.0)));
    let guide_and = |other: Option<Arc<Node>>| {
        let children = std::iter::once(Arc::new(guide.clone())).chain(other).collect();
        Node::new(NodeId(111), NodeKind::Intertwine { children })
    };
    for (live, units) in [(guide_and(None), 0), (guide_and(Some(art)), 5)] {
        assert_eq!((wrap_outline(&live).is_empty(), crate::text::wrap_outline_units(&live)), (units == 0, units));
    }

    let shape = Rect::new(60.0, 40.0, 80.0, 60.0);
    let group = Node::group(NodeId(110), vec![Arc::new(clip_member(101, shape)), Arc::new(guide)]);
    assert_eq!(wrap_outline(&group).bounds(), Some(shape));
    assert_eq!(wrap_members(&group).len(), 1);

    let (mut d, frame, _) = mask_with_options(group, false, 0);
    assert_eq!(resolve_wrap(None, &mut d), [frame]);
    assert_eq!(wrap_shapes(&d, frame).iter().map(|s| s.path.subpaths.len()).collect::<Vec<_>>(), [1]);
}

/// Each object that clips in a clip group's clipping path is a member of the wrap shape of its own,
/// so where two overlap no hole is left for text. The clip group can be nested in a group or be the
/// clipping path of another clip group.
#[test]
fn overlapping_objects_in_a_clip_groups_clipping_path_wrap_as_members() {
    use crate::{Appearance, Document, LayerColor, Node, NodeId, NodeKind};
    use std::sync::Arc;

    let square = |id: u64, x: f64| {
        let path = craft_geom::shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0));
        Arc::new(Node::path(NodeId(id), path, Appearance::default()))
    };
    let mask = |group: bool| {
        let children = vec![square(101, 60.0), square(102, 70.0)];
        let mut mask = if group { Node::group(NodeId(103), vec![]) } else { Node::layer(NodeId(103), "Mask", LayerColor::Preset(0)) };
        *mask.children_mut().unwrap() = children;
        Arc::new(mask)
    };
    let clip = |id: u64, path: Arc<Node>| Node::new(NodeId(id), NodeKind::Group { children: vec![path, square(id + 1, 60.0)], clip: true });
    let nested = clip(106, Arc::new(clip(104, mask(true))));
    let grouped = Node::group(NodeId(106), vec![Arc::new(clip(104, mask(true)))]);
    for (case, mut source) in [("group", clip(104, mask(true))), ("layer", clip(104, mask(false))), ("nested", nested), ("grouped", grouped)] {
        let members: Vec<_> = wrap_members(&source).into_iter().map(|m| m.subpaths).collect();
        assert_eq!(members, [60.0, 70.0].map(|x| craft_geom::shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)).subpaths), "{case}");
        source.extras_mut().wrap = Some(TextWrap::default());
        let mut d = Document::new(300.0, 300.0);
        let layer = d.default_layer();
        let frame = d.alloc_id();
        d.insert(layer, usize::MAX, Node::new(frame, NodeKind::Text(Box::new(area_type())))).unwrap();
        d.insert(layer, usize::MAX, source).unwrap();
        assert_eq!(resolve_wrap(None, &mut d), vec![frame], "{case}");
        let NodeKind::Text(t) = &d.node(frame).unwrap().kind else { panic!("the frame is area type") };
        assert_eq!((t.wrap[0].path.subpaths.len(), t.wrap[0].member_ends.as_slice()), (2, [1].as_slice()), "{case}");
        // Eight anchors, two subpaths, two possible member boundaries and the shape.
        assert_eq!(wrap_copy_units(&d), 13, "{case}");
    }
}

/// A clip group with the id `id` whose clipping path is a group of `members` that clips to where
/// they overlap.
fn clipped_by_overlap(id: u64, members: Vec<crate::Node>) -> crate::Node {
    use crate::{Node, NodeId, NodeKind};
    use std::sync::Arc;

    let mut mask = Node::group(NodeId(id + 1), members.into_iter().map(Arc::new).collect());
    mask.extras_mut().clip_intersect = true;
    let art = clip_member(id + 2, Rect::new(0.0, 0.0, 200.0, 200.0));
    Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true })
}

fn clip_member(id: u64, r: Rect) -> crate::Node {
    crate::Node::path(crate::NodeId(id), craft_geom::shapes::rectangle(r), crate::Appearance::default())
}

/// The outline text wraps around for `n` is the rectangle `r`, within the tolerance of a boolean.
#[track_caller]
fn assert_wraps_by(n: &crate::Node, r: Rect, case: &str) {
    assert_wraps_by_part(n, r, r.area(), case);
}

/// The outline text wraps around for `n` has the box `r` and fills `area` of it, within the
/// tolerance of a boolean.
#[track_caller]
fn assert_wraps_by_part(n: &crate::Node, r: Rect, area: f64, case: &str) {
    let outline = wrap_outline(n);
    let b = outline.bounds().unwrap_or_else(|| panic!("{case}: no outline"));
    let off = (b.x0 - r.x0).abs().max((b.y0 - r.y0).abs()).max((b.x1 - r.x1).abs()).max((b.y1 - r.y1).abs());
    assert!(off < 1e-3, "{case}: {b:?}, not {r:?}");
    let filled = craft_pathops::area(&outline, craft_geom::FillRule::EvenOdd);
    assert!((filled - area).abs() < 1e-2, "{case}: {filled} of {r:?} filled, not {area}");
}

/// Text wraps around a clip group whose clipping path clips to where its members overlap by that
/// overlap, as one member of the wrap shape. The clip group can be nested in a group or be the
/// clipping path of another clip group.
#[test]
fn a_clip_group_that_clips_by_overlap_wraps_by_the_overlap() {
    use crate::{Document, Node, NodeId, NodeKind};
    use std::sync::Arc;

    let clip =
        || clipped_by_overlap(110, vec![clip_member(101, Rect::new(60.0, 40.0, 80.0, 60.0)), clip_member(102, Rect::new(70.0, 45.0, 90.0, 65.0))]);
    let art = Arc::new(clip_member(120, Rect::new(0.0, 0.0, 200.0, 200.0)));
    let nested = Node::new(NodeId(121), NodeKind::Group { children: vec![Arc::new(clip()), art], clip: true });
    let grouped = Node::group(NodeId(121), vec![Arc::new(clip())]);
    for (case, mut source) in [("clip group", clip()), ("nested", nested), ("grouped", grouped)] {
        assert_wraps_by(&source, Rect::new(70.0, 45.0, 80.0, 60.0), case);
        source.extras_mut().wrap = Some(TextWrap::default());
        let mut d = Document::new(300.0, 300.0);
        let layer = d.default_layer();
        let frame = d.alloc_id();
        d.insert(layer, usize::MAX, Node::new(frame, NodeKind::Text(Box::new(area_type())))).unwrap();
        d.insert(layer, usize::MAX, source).unwrap();
        assert_eq!(resolve_wrap(None, &mut d), vec![frame], "{case}");
        let NodeKind::Text(t) = &d.node(frame).unwrap().kind else { panic!("the frame is area type") };
        assert_eq!((t.wrap.len(), t.wrap[0].path.subpaths.len(), t.wrap[0].member_ends.len()), (1, 1, 0), "{case}");
        // The anchors of the outline, its subpath, a possible member boundary and the shape, and the
        // work of intersecting the two rectangles.
        assert_eq!(wrap_copy_units(&d), t.wrap[0].path.anchor_count() + 3 + wrap::overlap_work(8), "{case}");
    }
}

/// `mask` with Text Wrap options of its own above an area type object, held by a new clip group or,
/// with `layer`, by a clipped layer. `at` is its place among the holder's two children. Gives the
/// document, the area type and the holder.
fn mask_with_options(mut mask: crate::Node, layer: bool, at: usize) -> (crate::Document, crate::NodeId, crate::NodeId) {
    use crate::{LayerColor, Node, NodeId};
    use std::sync::Arc;

    mask.extras_mut().wrap = Some(TextWrap::default());
    let mut children = vec![Arc::new(clip_member(221, Rect::new(0.0, 0.0, 200.0, 200.0)))];
    children.insert(at, Arc::new(mask));
    let mut holder = if layer { Node::layer(NodeId(220), "Clipped", LayerColor::Preset(0)) } else { Node::group(NodeId(220), vec![]) };
    *holder.children_mut().unwrap() = children;
    holder.set_clips(true);
    let (mut d, frames) = below_wrap_objects(1, |_| vec![]);
    let layer = d.default_layer();
    let holder = d.insert(layer, usize::MAX, holder).unwrap();
    (d, frames[0], holder)
}

/// The clipping path of a clip group made by [`clipped_by_overlap`].
fn overlapping_mask(members: Vec<crate::Node>) -> crate::Node {
    (*clipped_by_overlap(110, members).children().unwrap()[0]).clone()
}

/// A clipping path that clips to where its members overlap wraps by that overlap when the Text Wrap
/// options are its own, as its clip group does when the options are on that. It can be in a clip
/// group, a clipped layer or the clipping path of another clip group. Out of the first place, or in a
/// group that does not clip, it clips nothing and wraps by its members.
#[test]
fn a_clipping_path_with_its_own_options_wraps_by_the_overlap() {
    use crate::{Node, NodeId, NodeKind};
    use std::sync::Arc;

    let members = || vec![clip_member(101, Rect::new(60.0, 40.0, 80.0, 60.0)), clip_member(102, Rect::new(70.0, 45.0, 90.0, 65.0))];
    let (mut whole, frames) = below_wrap_objects(1, |_| vec![clipped_by_overlap(110, members())]);
    resolve_wrap(None, &mut whole);
    let expected = wrap_shapes(&whole, frames[0]);
    assert_eq!((expected.len(), expected[0].path.subpaths.len()), (1, 1));

    let mask = || overlapping_mask(members());
    let mut nested = mask_with_options(mask(), false, 0);
    let inner = nested.0.remove(nested.2).unwrap();
    let art = Arc::new(clip_member(231, Rect::new(0.0, 0.0, 200.0, 200.0)));
    let layer = nested.0.default_layer();
    nested.0.insert(layer, usize::MAX, Node::new(NodeId(230), NodeKind::Group { children: vec![inner, art], clip: true })).unwrap();
    let cases = [("clip group", mask_with_options(mask(), false, 0)), ("clipped layer", mask_with_options(mask(), true, 0)), ("nested", nested)];
    for (case, (mut d, frame, _)) in cases {
        assert_eq!(resolve_wrap(None, &mut d), vec![frame], "{case}");
        assert_eq!(wrap_shapes(&d, frame), expected, "{case}");
        assert_eq!(wrap_copy_units(&d), wrap_copy_units(&whole), "{case}");
    }

    let mut plain = mask_with_options(mask(), false, 0);
    plain.0.node_mut(plain.2).unwrap().set_clips(false);
    for (case, (mut d, frame, _)) in [("second", mask_with_options(mask(), false, 1)), ("no clip", plain)] {
        assert_eq!(resolve_wrap(None, &mut d), vec![frame], "{case}");
        let shapes = wrap_shapes(&d, frame);
        assert_eq!((shapes.len(), shapes[0].path.subpaths.len(), shapes[0].member_ends.as_slice()), (1, 2, [1].as_slice()), "{case}");
    }
}

/// A clipping path that clips to where its members overlap is one for as long as its group clips, on its
/// own and as part of its clip group.
#[test]
fn a_clipping_path_counts_as_an_overlap_while_its_group_clips() {
    let members = vec![clip_member(101, Rect::new(60.0, 40.0, 80.0, 60.0)), clip_member(102, Rect::new(70.0, 45.0, 90.0, 65.0))];
    let mask = overlapping_mask(members);
    let id = mask.id;
    let (mut d, _, holder) = mask_with_options(mask, false, 0);
    let counted = |d: &crate::Document| [id, holder, crate::NodeId(101)].map(|id| overlap_masks_in(d, d.node(id).unwrap()));
    assert_eq!(counted(&d), [1, 1, 0]);
    d.node_mut(holder).unwrap().set_clips(false);
    assert_eq!(counted(&d), [0; 3]);
}

/// A clipping path with a group in it that clips to where its members overlap counts as one too, and only
/// while it clips. A clip group in it that has such a clipping path counts by itself, before and after.
#[test]
fn a_clipping_path_counts_as_an_overlap_for_a_group_in_it() {
    use std::sync::Arc;

    let members = || vec![clip_member(101, Rect::new(60.0, 40.0, 80.0, 60.0)), clip_member(102, Rect::new(70.0, 45.0, 90.0, 65.0))];
    let cases = [("group", overlapping_mask(members()), [1, 1, 0], [0; 3]), ("clip group", clipped_by_overlap(110, members()), [1, 2, 0], [1, 1, 0])];
    for (case, inner, clipping, released) in cases {
        let mask = crate::Node::group(crate::NodeId(120), vec![Arc::new(inner)]);
        let id = mask.id;
        let (mut d, _, holder) = mask_with_options(mask, false, 0);
        let counted = |d: &crate::Document| [id, holder, crate::NodeId(101)].map(|id| overlap_masks_in(d, d.node(id).unwrap()));
        assert_eq!(counted(&d), clipping, "{case}");
        d.node_mut(holder).unwrap().set_clips(false);
        assert_eq!(counted(&d), released, "{case}: released");
    }
}

/// A clipping path whose members share no area hides the art of its clip group, and its own Text
/// Wrap options keep no text away.
#[test]
fn a_clipping_path_with_its_own_options_and_no_overlap_wraps_no_text() {
    let members = vec![clip_member(101, Rect::new(60.0, 40.0, 70.0, 60.0)), clip_member(102, Rect::new(80.0, 40.0, 90.0, 60.0))];
    let (mut d, _, _) = mask_with_options(overlapping_mask(members), false, 0);
    assert!(resolve_wrap(None, &mut d).is_empty());
    assert_eq!(wrap_copy_units(&d), 0);
}

/// A clipping path that only changes places in its clip group wraps by other shapes, so the shapes
/// worked out before are not kept.
#[test]
fn a_clipping_path_moved_out_of_its_place_wraps_again() {
    let members = vec![clip_member(101, Rect::new(60.0, 40.0, 80.0, 60.0)), clip_member(102, Rect::new(70.0, 45.0, 90.0, 65.0))];
    let (mut d, frame, holder) = mask_with_options(overlapping_mask(members), false, 0);
    resolve_wrap(None, &mut d);
    let subpaths = |d: &crate::Document| wrap_shapes(d, frame).iter().map(|s| s.path.subpaths.len()).collect::<Vec<_>>();
    assert_eq!(subpaths(&d), [1]);
    for expected in [2, 1] {
        let before = d.clone();
        d.node_mut(holder).unwrap().children_mut().unwrap().swap(0, 1);
        assert!(!same_wrap_inputs(&before.layers, &d.layers));
        let mut budget = MAX_WRAP_WORK;
        assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut budget), Some(vec![frame]));
        assert_eq!(subpaths(&d), [expected]);
    }
}

/// Members that share no area, or one that clips nothing, hide the art of the clip group, which then
/// keeps no text away. A single visible member clips by its whole shape.
#[test]
fn a_clip_group_whose_members_share_no_area_wraps_no_text() {
    use crate::{Document, Node, NodeKind};

    let left = || clip_member(101, Rect::new(60.0, 40.0, 70.0, 60.0));
    let right = || clip_member(102, Rect::new(80.0, 40.0, 90.0, 60.0));
    let touching = clip_member(102, Rect::new(70.0, 40.0, 90.0, 60.0));
    let mut guide = left();
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    // The boxes share an area, the shapes do not: two triangles on either side of a diagonal gap.
    let triangle = |id: u64, points: [(f64, f64); 3]| {
        let anchors = points.map(|p| craft_geom::Anchor::corner(Point::from(p)));
        crate::Node::path(crate::NodeId(id), PathData::new(vec![craft_geom::SubPath::new(anchors.to_vec(), true)]), crate::Appearance::default())
    };
    let below = triangle(101, [(60.0, 40.0), (60.0, 60.0), (80.0, 60.0)]);
    let above = triangle(102, [(65.0, 40.0), (85.0, 40.0), (85.0, 60.0)]);
    // Only members whose boxes share an area are intersected.
    let cases = [
        ("apart", vec![left(), right()], 0),
        ("touching", vec![left(), touching], 0),
        ("a guide", vec![left(), guide], 0),
        ("triangles", vec![below, above], wrap::overlap_work(6)),
    ];
    for (case, members, work) in cases {
        let mut source = clipped_by_overlap(110, members);
        assert!(wrap_outline(&source).is_empty(), "{case}");
        source.extras_mut().wrap = Some(TextWrap::default());
        let mut d = Document::new(300.0, 300.0);
        let layer = d.default_layer();
        let frame = d.alloc_id();
        d.insert(layer, usize::MAX, Node::new(frame, NodeKind::Text(Box::new(area_type())))).unwrap();
        d.insert(layer, usize::MAX, source).unwrap();
        assert!(resolve_wrap(None, &mut d).is_empty(), "{case}");
        assert_eq!(wrap_copy_units(&d), work, "{case}");
    }
    let mut hidden = right();
    hidden.visible = false;
    assert_wraps_by(&clipped_by_overlap(110, vec![left(), hidden.clone()]), Rect::new(60.0, 40.0, 70.0, 60.0), "one visible member");
    assert!(wrap_outline(&clipped_by_overlap(110, vec![hidden])).is_empty(), "no visible member");
}

/// The objects of a member that is a group count together, and a compound path counts by its fill
/// rule: a hole in it stays out of the overlap.
#[test]
fn the_overlap_text_wraps_around_follows_the_shapes_of_each_member() {
    use crate::{Node, NodeId, NodeKind};
    use std::sync::Arc;

    let pair = Node::group(
        NodeId(101),
        vec![Arc::new(clip_member(102, Rect::new(0.0, 0.0, 10.0, 10.0))), Arc::new(clip_member(103, Rect::new(30.0, 0.0, 40.0, 10.0)))],
    );
    let clip = clipped_by_overlap(110, vec![pair, clip_member(104, Rect::new(5.0, 0.0, 35.0, 10.0))]);
    assert_wraps_by_part(&clip, Rect::new(5.0, 0.0, 35.0, 10.0), 100.0, "a group");
    assert_eq!(wrap_outline(&clip).subpaths.len(), 2);

    let ring = [Rect::new(0.0, 0.0, 40.0, 40.0), Rect::new(10.0, 10.0, 30.0, 30.0)];
    let contours: Vec<_> = ring.iter().zip(101..).map(|(r, id)| Arc::new(clip_member(id, *r))).collect();
    let compound = |rule| Node::new(NodeId(100), NodeKind::Compound { children: contours.clone(), rule });
    // The band of the ring at the left of the hole.
    let clip = clipped_by_overlap(110, vec![compound(craft_geom::FillRule::EvenOdd), clip_member(104, Rect::new(5.0, 12.0, 28.0, 28.0))]);
    assert_wraps_by(&clip, Rect::new(5.0, 12.0, 10.0, 28.0), "a hole");
    // A member over the whole ring leaves the hole in the overlap.
    let clip = clipped_by_overlap(110, vec![compound(craft_geom::FillRule::EvenOdd), clip_member(104, Rect::new(-5.0, -5.0, 45.0, 45.0))]);
    assert_wraps_by_part(&clip, Rect::new(0.0, 0.0, 40.0, 40.0), 1200.0, "a hole inside");
    let outline = wrap_outline(&clip);
    assert_eq!(outline.subpaths.len(), 2);
    // The hole of the ring fills up the overlap, so the overlap's own hole is in the same place.
    let hole = craft_geom::shapes::rectangle(ring[1]);
    let (even_odd, union) = (craft_geom::FillRule::EvenOdd, craft_pathops::BoolOp::Union);
    let filled = craft_pathops::area(&craft_pathops::boolean(&outline, even_odd, &hole, even_odd, union), even_odd);
    assert!((filled - 1600.0).abs() < 1e-2, "a hole inside: {filled} filled with the hole of the ring");
    // Contours that run the same way leave no hole under the non-zero rule, in a single member too.
    let clip = clipped_by_overlap(110, vec![compound(craft_geom::FillRule::NonZero)]);
    assert_wraps_by(&clip, Rect::new(0.0, 0.0, 40.0, 40.0), "no hole");
    assert_eq!(wrap_outline(&clip).subpaths.len(), 1);
}

/// A member that holds an overlap beside another shape counts by that overlap and the shape, not by all
/// of the shapes. An overlap in it whose members lie apart adds nothing, and without another shape text
/// wraps around nothing.
#[test]
fn an_overlap_beside_a_shape_in_a_member_counts_by_itself() {
    use crate::{Node, NodeId};
    use std::sync::Arc;

    let square = |id: u64, x: f64| clip_member(id, Rect::new(x, 0.0, x + 20.0, 20.0));
    let wide = || clip_member(120, Rect::new(0.0, 0.0, 200.0, 10.0));
    let holder = |members: Vec<Node>| Node::group(NodeId(100), members.into_iter().map(Arc::new).collect());
    let (over, apart) = (|| vec![square(101, 0.0), square(102, 10.0)], || vec![square(101, 0.0), square(102, 30.0)]);
    for clip_group in [false, true] {
        let inner = |members: Vec<Node>| if clip_group { clipped_by_overlap(140, members) } else { overlapping_mask(members) };
        let clip = |members: Vec<Node>| clipped_by_overlap(130, vec![holder(members), wide()]);
        let case = |what: &str| format!("{what}, in a clip group: {clip_group}");
        let beside = clip(vec![inner(over()), square(103, 50.0)]);
        assert_wraps_by_part(&beside, Rect::new(10.0, 0.0, 70.0, 10.0), 300.0, &case("beside a square"));
        assert_wraps_by(&clip(vec![inner(apart()), square(103, 50.0)]), Rect::new(50.0, 0.0, 70.0, 10.0), &case("apart beside a square"));
        assert_eq!(wrap_outline(&clip(vec![inner(apart())])).subpaths.len(), 0, "{}", case("apart"));
    }
}

/// `count` rectangles as one path: `r` and copies of it, each two units further along `axis`.
fn bars(id: u64, count: usize, r: Rect, axis: craft_geom::Vec2) -> crate::Node {
    let subpaths = (0..count).flat_map(|i| craft_geom::shapes::rectangle(r + axis * (2.0 * i as f64)).subpaths);
    crate::Node::path(crate::NodeId(id), PathData::new(subpaths.collect()), crate::Appearance::default())
}

/// A clip group whose clipping path has a member with a row of `squares` unit squares, one every two
/// units, and a rectangle over the first five of them. Its ids are the five from `id`.
fn clipped_row(id: u64, squares: usize) -> crate::Node {
    let row = bars(id + 3, squares, Rect::new(0.0, 0.0, 1.0, 1.0), craft_geom::Vec2::new(1.0, 0.0));
    clipped_by_overlap(id, vec![row, clip_member(id + 4, Rect::new(0.0, 0.0, 10.0, 1.0))])
}

/// Members with more anchors than the limit are not intersected, and an overlap with more anchors is
/// not used: text wraps around the box that the members' boxes share.
#[test]
fn overlaps_past_the_anchor_limit_wrap_by_the_box_the_members_share() {
    // The rectangle has four of the anchors.
    let most = (wrap::MAX_OVERLAP_ANCHORS - 4) / 4;
    assert_eq!(wrap_outline(&clipped_row(110, most)).subpaths.len(), 5);
    let past = wrap_outline(&clipped_row(110, most + 1));
    assert_eq!(past.subpaths, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 1.0)).subpaths);
    // 40 bars across and 40 bars down hold 320 anchors and cross in 1,600 squares.
    let across = bars(113, 40, Rect::new(0.0, 0.0, 79.0, 1.0), craft_geom::Vec2::new(0.0, 1.0));
    let down = bars(114, 40, Rect::new(0.0, 0.0, 1.0, 79.0), craft_geom::Vec2::new(1.0, 0.0));
    let crossed = wrap_outline(&clipped_by_overlap(110, vec![across, down]));
    assert_eq!(crossed.subpaths, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 79.0, 79.0)).subpaths);
}

/// A document with an area type object below `sources` in each of `layers` layers, every source a
/// wrap object, and the ids of the area type.
fn below_wrap_objects(layers: usize, mut sources: impl FnMut(u64) -> Vec<crate::Node>) -> (crate::Document, Vec<crate::NodeId>) {
    let mut d = crate::Document::new(300.0, 300.0);
    let mut frames = vec![];
    for layer in 0..layers {
        let id = if layer == 0 { d.layers[0].id } else { d.add_layer(None) };
        let frame = d.alloc_id();
        d.insert(Some(id), usize::MAX, crate::Node::new(frame, crate::NodeKind::Text(Box::new(area_type())))).unwrap();
        frames.push(frame);
        for mut source in sources(layer as u64) {
            source.extras_mut().wrap = Some(TextWrap::default());
            d.insert(Some(id), usize::MAX, source).unwrap();
        }
    }
    (d, frames)
}

fn wrap_shapes(d: &crate::Document, frame: crate::NodeId) -> Vec<WrapShape> {
    let crate::NodeKind::Text(t) = &d.node(frame).unwrap().kind else { panic!("the frame is area type") };
    t.wrap.clone()
}

/// The overlaps of one layer are measured from the top down until their work reaches the budget, and
/// the clip groups below wrap by the box that their members share, whether or not the overlaps are
/// already kept. With a clip group gone, the budget has room for the overlap of the next one.
#[test]
fn a_layer_measures_overlaps_up_to_its_budget() {
    // 255 squares and a rectangle hold 1,024 anchors.
    let fit = wrap::MAX_OVERLAP_WORK / wrap::overlap_work(1024);
    let groups = fit + 3;
    let (mut d, frames) = below_wrap_objects(1, |_| (0..groups as u64).map(|i| clipped_row(1000 + 10 * i, 255)).collect());
    let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
    // The shapes are bottom first. Each measured one is the five squares under the rectangle.
    let expected = |boxes: usize, measured: usize| [vec![1; boxes], vec![5; measured]].concat();
    let subpaths = |d: &crate::Document| wrap_shapes(d, frames[0]).iter().map(|s| s.path.subpaths.len()).collect::<Vec<_>>();
    for pass in 0..2 {
        resolve_wrap(None, &mut d);
        assert_eq!(subpaths(&d), expected(3, fit), "pass {pass}");
        assert!(wrap_copy_units(&d) >= fit * wrap::overlap_work(1024));
        assert_eq!(wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start, fit, "pass {pass}");
    }
    let before = d.clone();
    d.remove(crate::NodeId(1000 + 10 * (groups as u64 - 1))).unwrap();
    let mut budget = MAX_WRAP_WORK;
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut budget), Some(frames.clone()));
    assert_eq!(subpaths(&d), expected(2, fit));
}

/// Move the Text Wrap options of clip group `id`, made by [`clipped_by_overlap`], to its clipping path.
fn move_options_to_mask(d: &mut crate::Document, id: u64) {
    let wrap = d.node_mut(crate::NodeId(id)).unwrap().extras_mut().wrap.take();
    assert!(wrap.is_some());
    d.node_mut(crate::NodeId(id + 1)).unwrap().extras_mut().wrap = wrap;
}

/// Clipping paths with options of their own use up the budget of their layer as clip groups do, and
/// those below it wrap by the box that their members share.
#[test]
fn clipping_paths_with_their_own_options_share_the_budget_of_their_layer() {
    let groups = wrap::MAX_OVERLAP_WORK / wrap::overlap_work(1024) + 3;
    let (mut whole, frames) = below_wrap_objects(1, |_| (0..groups as u64).map(|i| clipped_row(1000 + 10 * i, 255)).collect());
    let mut own = whole.clone();
    for i in 0..groups as u64 {
        move_options_to_mask(&mut own, 1000 + 10 * i);
    }
    resolve_wrap(None, &mut whole);
    resolve_wrap(None, &mut own);
    let shapes = wrap_shapes(&own, frames[0]);
    assert_eq!(shapes.len(), groups);
    assert_eq!((shapes[0].path.subpaths.len(), shapes[groups - 1].path.subpaths.len()), (1, 5));
    assert_eq!(shapes, wrap_shapes(&whole, frames[0]));
    assert_eq!(wrap_copy_units(&own), wrap_copy_units(&whole));
}

/// With another wrap object gone, the kept shape of a clipping path with options of its own stays,
/// for less work than making it again.
#[test]
fn releasing_another_wrap_object_keeps_the_shape_of_a_clipping_path() {
    let (mut d, frames) = below_wrap_objects(1, |_| vec![clipped_row(1000, 255), clip_member(2000, Rect::new(0.0, 20.0, 10.0, 30.0))]);
    move_options_to_mask(&mut d, 1000);
    resolve_wrap(None, &mut d);
    let shapes = wrap_shapes(&d, frames[0]);
    // The clipping path is the lower of the two. Its shape is the five squares under the rectangle.
    assert_eq!((shapes.len(), shapes[0].path.subpaths.len()), (2, 5));
    let before = d.clone();
    d.node_mut(crate::NodeId(2000)).unwrap().extras_mut().wrap = None;
    let rebuild = changed_wrap_copy_units(&before, &d);
    let mut budget = MAX_WRAP_WORK;
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut budget), Some(frames.clone()));
    assert_eq!(wrap_shapes(&d, frames[0]), shapes[..1]);
    assert!(MAX_WRAP_WORK - budget < rebuild, "{} units, not less than {rebuild}", MAX_WRAP_WORK - budget);
}

/// With a complex clipping path gone and a simple wrap object left, the shapes are made again without
/// measuring the overlap that is gone: finding what it left behind would cost more.
#[test]
fn releasing_a_complex_clipping_path_measures_no_overlap() {
    let (mut d, frames) = below_wrap_objects(1, |_| vec![clipped_row(1000, 255), clip_member(2000, Rect::new(0.0, 20.0, 10.0, 30.0))]);
    let before = d.clone();
    d.remove(crate::NodeId(1000)).unwrap();
    let rebuild = changed_wrap_copy_units(&before, &d);
    assert!(rebuild < wrap::overlap_work(1024));
    let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
    let mut budget = MAX_WRAP_WORK;
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut budget), Some(frames.clone()));
    assert_eq!(wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start, 0);
    assert_eq!(wrap_shapes(&d, frames[0]).len(), 1);
    assert_eq!(MAX_WRAP_WORK - budget, rebuild);
}

/// The room that an attempt to keep the shapes has for an overlap is what the shapes it copied above
/// that overlap left. With less than the overlap takes, the overlap is not measured.
#[test]
fn an_overlap_with_no_room_beside_the_copied_shapes_is_not_measured() {
    let released = clip_member(2000, Rect::new(0.0, 20.0, 10.0, 30.0));
    let kept = bars(2010, 13, Rect::new(0.0, 0.0, 1.0, 1.0), craft_geom::Vec2::new(1.0, 0.0));
    let (mut d, _) = below_wrap_objects(1, |_| vec![clipped_row(1000, 15), released.clone(), kept.clone()]);
    // Another area type object between the clipping path and the two paths.
    let (layer, above) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 2, crate::Node::new(above, crate::NodeKind::Text(Box::new(area_type())))).unwrap();
    resolve_wrap(None, &mut d);
    assert_eq!(wrap_shapes(&d, above).len(), 2);
    // The clipping path moves in memory, so its overlap is no longer kept.
    d.node_mut(crate::NodeId(1001)).unwrap();
    let before = d.clone();
    for id in [1000, 2000] {
        d.remove(crate::NodeId(id)).unwrap();
    }
    // The attempt takes less work than wrapping again does. That has room for the overlap, and not for
    // the overlap and the 14 contours copied for the upper object.
    let (rebuild, overlap) = (changed_wrap_copy_units(&before, &d), wrap::overlap_work(64));
    assert!((overlap + 1..overlap + 14).contains(&rebuild), "{rebuild} units and {overlap} for the overlap");
    let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
    let mut budget = MAX_WRAP_WORK;
    assert!(resolve_wrap_bounded(&before, &mut d, &mut budget).is_some());
    assert_eq!(wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start, 0);
    assert_eq!(wrap_shapes(&d, above).len(), 1);
    assert_eq!(MAX_WRAP_WORK - budget, rebuild);
}

/// Counting the wrap work of a document stops measuring overlaps once the count is past the limit
/// that refuses it.
#[test]
fn a_document_stops_measuring_overlaps_past_the_work_limit() {
    let squares = (wrap::MAX_OVERLAP_ANCHORS - 4) / 4;
    let work = wrap::overlap_work(wrap::MAX_OVERLAP_ANCHORS);
    // One overlap fits in each layer, and the first `most` of them are past the limit together.
    let most = MAX_WRAP_WORK / work + 1;
    let document = || below_wrap_objects(most + 3, |layer| vec![clipped_row(1000 + 10 * layer, squares)]).0;
    let before = crate::Document::new(300.0, 300.0);
    let changed = |d: &crate::Document| changed_wrap_copy_units(&before, d);
    for (case, count) in [("file", &wrap_work as &dyn Fn(&crate::Document) -> usize), ("copies", &wrap_copy_units), ("changed", &changed)] {
        let d = document();
        let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
        assert!(count(&d) > MAX_WRAP_WORK, "{case}");
        assert_eq!(wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start, most, "{case}");
    }
    let mut d = document();
    let mut budget = MAX_WRAP_WORK;
    let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut budget), None);
    assert_eq!(budget, MAX_WRAP_WORK);
    assert_eq!(wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start, most);
}

/// An edit that can't keep the cached wrap shapes measures no overlap of the layer as it was, or
/// counts the ones it measured toward the edit's work limit.
#[test]
fn overlaps_of_the_layer_before_an_edit_count_toward_its_work_limit() {
    let measured = || wrap::OVERLAPS_MEASURED.with(|c| c.get());
    // The outlines of 100 squares take more work than both overlaps.
    let squares = || bars(1020, 100, Rect::new(0.0, 0.0, 1.0, 1.0), craft_geom::Vec2::new(1.0, 0.0));
    let rows = || vec![clipped_row(1000, 15), clipped_row(1010, 15)];
    let cases = [
        // Both overlaps of the edited layer are kept from counting its work. Text wraps by the moved
        // one, so the one before the move is not measured.
        ("moved", [vec![squares()], rows()].concat(), true, 0, 0),
        // The text holds no shape to remove, which shows only once the overlaps are measured.
        ("removed", [vec![squares()], rows()].concat(), false, 1, wrap::overlap_work(64)),
        // The two overlaps take more work than wrapping by the one that is left.
        ("removed at a loss", rows(), false, 0, 0),
    ];
    for (case, sources, moved, extra, charged) in cases {
        // The wrap shapes of `before` are not resolved, so none of its overlaps are kept.
        let (before, _) = below_wrap_objects(1, |_| sources.clone());
        let mut d = before.clone();
        if moved {
            d.node_mut(crate::NodeId(1010)).unwrap().transform(Affine::translate((5.0, 0.0)), false);
        } else {
            d.remove(crate::NodeId(1010)).unwrap();
        }
        let units = changed_wrap_copy_units(&before, &d);
        let start = measured();
        // A limit that the layer just fits in still takes it.
        for limit in [MAX_WRAP_WORK, units] {
            let mut budget = limit;
            assert!(resolve_wrap_bounded(&before, &mut d.clone(), &mut budget).is_some(), "{case}");
            assert_eq!(measured() - start, extra, "{case}");
            assert_eq!(budget, limit.saturating_sub(units + charged), "{case}");
        }
    }
}

/// A clip group below every area type object of its layer wraps no text: an edit above it keeps the
/// cached shapes, and its overlap is not measured or counted.
#[test]
fn an_overlap_below_the_area_type_costs_an_edit_nothing() {
    use crate::NodeId;

    let (mut d, frames) = below_wrap_objects(1, |_| vec![clip_member(1020, Rect::new(0.0, 0.0, 20.0, 20.0))]);
    let mut below = clipped_row(1000, 255);
    below.extras_mut().wrap = Some(TextWrap::default());
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, below).unwrap();
    let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
    assert_eq!(resolve_wrap(None, &mut d), frames);
    let before = d.clone();
    d.node_mut(NodeId(1020)).unwrap().appearance = crate::Appearance::default_art().into();
    let mut budget = MAX_WRAP_WORK;
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut budget), Some(vec![]));
    assert_eq!((budget, wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start), (MAX_WRAP_WORK, 0));
}

/// Every overlap of a layer with many clip groups is kept, so the passes after the first one measure
/// none again.
#[test]
fn the_overlaps_of_many_clip_groups_are_measured_once() {
    let groups = 1000;
    let member = |id: u64, x: f64| clip_member(id, Rect::new(x, 0.0, x + 20.0, 20.0));
    let (mut d, frames) = below_wrap_objects(1, |_| {
        let ids = (0..groups as u64).map(|i| 1000 + 10 * i);
        ids.map(|id| clipped_by_overlap(id, vec![member(id + 3, 0.0), member(id + 4, 10.0)])).collect()
    });
    let start = wrap::OVERLAPS_MEASURED.with(|c| c.get());
    for pass in 0..2 {
        assert!(wrap_copy_units(&d) <= MAX_WRAP_WORK);
        resolve_wrap(None, &mut d);
        assert_eq!(wrap_shapes(&d, frames[0]).len(), groups);
        assert_eq!(wrap::OVERLAPS_MEASURED.with(|c| c.get()) - start, groups, "pass {pass}");
    }
}

/// The overlap is measured once for the passes that count, outline and count again, and again when a
/// member of the clipping path changes.
#[test]
fn an_unchanged_overlap_is_measured_once() {
    use std::sync::Arc;

    let clip = clipped_by_overlap(110, vec![clip_member(101, Rect::new(0.0, 0.0, 20.0, 20.0)), clip_member(102, Rect::new(10.0, 0.0, 30.0, 20.0))]);
    let measured = || wrap::OVERLAPS_MEASURED.with(|c| c.get());
    let start = measured();
    let copy = clip.clone();
    for n in [&clip, &copy, &clip] {
        assert_wraps_by(n, Rect::new(10.0, 0.0, 20.0, 20.0), "unchanged");
    }
    assert_eq!(measured() - start, 1);
    drop(copy);
    let mut moved = clip;
    let mask = Arc::make_mut(&mut moved.children_mut().unwrap()[0]);
    let member = Arc::make_mut(&mut mask.children_mut().unwrap()[1]);
    member.transform(Affine::translate((5.0, 0.0)), false);
    assert_wraps_by(&moved, Rect::new(15.0, 0.0, 20.0, 20.0), "moved");
    assert_eq!(measured() - start, 2);
}

/// The wrap work estimate counts the marked clipping path, not the clip's bottom member.
#[test]
fn marked_clip_wrap_estimate_matches_the_selected_outline() {
    use std::sync::Arc;

    use crate::{Appearance, Document, Node, NodeKind};
    use craft_geom::shapes;

    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.default_layer();
    let id = doc.alloc_id();
    doc.insert(layer, usize::MAX, Node::new(id, NodeKind::Text(Box::new(area_type())))).unwrap();
    let mut artwork = shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0));
    artwork.subpaths.extend(shapes::ellipse(Rect::new(10.0, 10.0, 80.0, 80.0)).subpaths);
    let art = Node::path(doc.alloc_id(), artwork, Appearance::default_art());
    let mut mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), Appearance::default_art());
    mask.set_clipping_path(true);
    let selected = wrap_outline(&mask);
    let mut clip = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(art), Arc::new(mask)], clip: true });
    clip.extras_mut().wrap = Some(TextWrap::default());
    assert_eq!(wrap_outline(&clip), selected);
    doc.insert(layer, usize::MAX, clip).unwrap();
    let anchors: usize = selected.subpaths.iter().map(|sp| sp.anchors.len()).sum();
    // The clip is a group, so each subpath may also end a member.
    let member_ends = selected.subpaths.len();
    assert_eq!(wrap_work(&doc), anchors + member_ends + 1);
    assert_eq!(wrap_copy_units(&doc), anchors + selected.subpaths.len() + member_ends + 1);
}

#[test]
fn repainting_a_wrap_path_keeps_cached_shapes_at_the_work_limit() {
    use crate::{Appearance, Document, Node, NodeKind};
    use vectorcraft_color::{Color, Paint};

    let mut d = Document::new(300.0, 300.0);
    let layer = d.default_layer();
    let frame = d.alloc_id();
    d.insert(layer, usize::MAX, Node::new(frame, NodeKind::Text(Box::new(area_type())))).unwrap();
    let id = d.alloc_id();
    let mut source = Node::path(id, craft_geom::shapes::rectangle(Rect::new(60.0, 40.0, 80.0, 60.0)), Appearance::default_art());
    source.extras_mut().wrap = Some(TextWrap::default());
    d.insert(layer, usize::MAX, source).unwrap();
    assert_eq!(resolve_wrap(None, &mut d), vec![frame]);
    let before = d.clone();
    d.node_mut(id).unwrap().appearance.set_fill(Paint::solid(Color::BLACK));
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut 0), Some(vec![]));
    assert!(std::ptr::eq(before.node(frame).unwrap(), d.node(frame).unwrap()));

    d.node_mut(id).unwrap().transform(Affine::translate((1.0, 0.0)), false);
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut 0), None);
}

#[test]
fn a_bounded_wrap_refresh_walks_each_changed_layer_once() {
    use crate::{Appearance, Document, Node, NodeKind};

    let mut d = Document::new(300.0, 300.0);
    let layer = d.default_layer();
    let art = d.alloc_id();
    d.insert(layer, usize::MAX, Node::path(art, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
    // A layer without area type.
    let before = d.clone();
    d.node_mut(art).unwrap().transform(Affine::translate((5.0, 0.0)), false);
    let mut work = 100;
    wrap::ROOTS_WALKED.with(|c| c.set(0));
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut work), Some(vec![]));
    assert_eq!(wrap::ROOTS_WALKED.with(|c| c.get()), 1, "the changed layer is walked once");
    assert_eq!(work, 100);

    // A layer with area type and no wrap object.
    let frame = d.alloc_id();
    d.insert(layer, 0, Node::new(frame, NodeKind::Text(Box::new(area_type())))).unwrap();
    let before = d.clone();
    d.node_mut(art).unwrap().transform(Affine::translate((5.0, 0.0)), false);
    wrap::ROOTS_WALKED.with(|c| c.set(0));
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut work), Some(vec![]));
    assert_eq!(wrap::ROOTS_WALKED.with(|c| c.get()), 1, "the changed layer is walked once");
    assert_eq!(work, 100);
}

#[test]
fn a_bounded_wrap_refresh_reflows_type_when_its_wrap_object_moves_or_goes() {
    use crate::{Appearance, Document, Node, NodeKind};

    let mut d = Document::new(300.0, 300.0);
    let layer = d.default_layer();
    let frame = d.alloc_id();
    d.insert(layer, usize::MAX, Node::new(frame, NodeKind::Text(Box::new(area_type())))).unwrap();
    let id = d.alloc_id();
    let mut source = Node::path(id, craft_geom::shapes::rectangle(Rect::new(60.0, 40.0, 80.0, 60.0)), Appearance::default_art());
    source.extras_mut().wrap = Some(TextWrap::default());
    d.insert(layer, usize::MAX, source).unwrap();
    assert_eq!(resolve_wrap(None, &mut d), vec![frame]);
    let wrap_of = |d: &Document| match &d.node(frame).unwrap().kind {
        NodeKind::Text(t) => t.wrap.clone(),
        _ => panic!("the frame is area type"),
    };
    let first = wrap_of(&d);
    assert_eq!(first.len(), 1);

    // Moving the wrap object reflows the type into the same shapes a full resolve gives.
    let before = d.clone();
    d.node_mut(id).unwrap().transform(Affine::translate((10.0, 0.0)), false);
    let mut work = usize::MAX;
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut work), Some(vec![frame]));
    let mut full = d.clone();
    resolve_wrap(None, &mut full);
    assert_eq!(wrap_of(&d), wrap_of(&full));
    assert_ne!(wrap_of(&d), first);

    // Removing it clears the type's shapes.
    let before = d.clone();
    d.remove(id).unwrap();
    assert_eq!(resolve_wrap_bounded(&before, &mut d, &mut work), Some(vec![frame]));
    assert!(wrap_of(&d).is_empty());
}

/// The overlap of a clipping path in a group with wrap options is charged once, for the area type of the
/// group and for the type below the group together, so both flow around the shape itself.
#[test]
fn an_overlap_in_a_wrap_group_is_charged_once() {
    use crate::{Document, Node, NodeId, NodeKind};
    use std::sync::Arc;

    let text = |id: u64| Node::new(NodeId(id), NodeKind::Text(Box::new(area_type())));
    let mut clipped = clipped_row(110, 775);
    clipped.extras_mut().wrap = Some(TextWrap::default());
    let mut group = Node::group(NodeId(20), vec![Arc::new(text(22)), Arc::new(clipped)]);
    group.extras_mut().wrap = Some(TextWrap::default());
    let mut d = Document::new(300.0, 300.0);
    let layer = d.default_layer();
    for n in [text(10), group] {
        d.insert(layer, usize::MAX, n).unwrap();
    }
    // The four anchors of the rectangle count too. The limit has room for one such overlap.
    let once = wrap::overlap_work(4 * 775 + 4);
    assert!((wrap::MAX_OVERLAP_WORK / 2 + 1..wrap::MAX_OVERLAP_WORK).contains(&once), "{once}");
    assert!((once + 1..2 * once).contains(&wrap_work(&d)), "{} for overlaps of {once}", wrap_work(&d));
    resolve_wrap(None, &mut d);
    let contours = |id: u64| wrap_shapes(&d, NodeId(id)).iter().map(|s| s.path.subpaths.len()).collect::<Vec<_>>();
    // Five squares, and for the lower type the frame of the type in the group too.
    assert_eq!((contours(22), contours(10)), (vec![5], vec![6]));
}

/// Area type 10 below a group with wrap options, 20, and a wrap object, 30. In the group, bottom
/// first: a wrap object, 21, area type, 22, a group with wrap options that holds area type, 24, below
/// a wrap object, 25, and a wrap object, 26. The shapes are resolved.
fn wrap_group_with_type() -> crate::Document {
    use crate::{Document, Node, NodeId, NodeKind};
    use std::sync::Arc;

    let text = |id: u64| Node::new(NodeId(id), NodeKind::Text(Box::new(area_type())));
    let wrap = |mut n: Node| {
        n.extras_mut().wrap = Some(TextWrap::default());
        n
    };
    let square = |id: u64| wrap(clip_member(id, Rect::new(id as f64, 40.0, id as f64 + 10.0, 60.0)));
    let group = |id: u64, members: Vec<Node>| wrap(Node::group(NodeId(id), members.into_iter().map(Arc::new).collect()));
    let inner = group(23, vec![text(24), square(25)]);
    let outer = group(20, vec![square(21), text(22), inner, square(26)]);
    let mut d = Document::new(300.0, 300.0);
    let layer = d.default_layer();
    for n in [text(10), outer, square(30)] {
        d.insert(layer, usize::MAX, n).unwrap();
    }
    resolve_wrap(None, &mut d);
    d
}

/// Area type in a group with wrap options flows around the wrap objects above it in the group and
/// above the group, not around the group. The type below the group flows around the group as one
/// object, and not once more around the wrap objects in it.
#[test]
fn area_type_in_a_wrap_group_flows_around_the_objects_above_it() {
    let d = wrap_group_with_type();
    let mut found = vec![];
    wrap_sources(&d, |n, sources, shapes| found.push((n.id.0, sources.iter().map(|s| s.id.0).collect::<Vec<_>>(), shapes.len())));
    assert_eq!(found, [(24, vec![25, 26, 30], 3), (22, vec![23, 26, 30], 3), (10, vec![20, 30], 2)]);
    assert_eq!([10, 22, 24].map(|id| wrap_shapes(&d, crate::NodeId(id)).len()), [2, 3, 3]);
    // A square counts 5: four anchors and the shape. The inner group holds two boxes and counts 11
    // with a boundary for each, and the outer one holds five and counts 26.
    assert_eq!(wrap_work(&d), (5 + 5 + 5) + (11 + 5 + 5) + (26 + 5));
}

/// Area type flows around the bounds of the drawn steps of a blend that waits to become live, also in a
/// group with wrap options, and around each member of any other group.
#[test]
fn area_type_flows_around_the_bounds_of_a_blend_to_be() {
    use crate::{Document, Node, NodeId, NodeKind};
    use std::sync::Arc;

    // The spine of the blend reaches past its steps.
    let bounds = Rect::new(0.0, 20.0, 100.0, 60.0);
    for (blend_to_be, in_group) in [(false, false), (false, true), (true, false), (true, true)] {
        let squares = [(21, 0.0), (22, 90.0)].map(|(id, x)| Arc::new(clip_member(id, Rect::new(x, 40.0, x + 10.0, 60.0))));
        let mut art = Node::group(NodeId(20), squares.to_vec());
        art.extras_mut().blend_box = blend_to_be.then_some(bounds);
        if in_group {
            art = Node::group(NodeId(30), vec![Arc::new(art)]);
        }
        art.extras_mut().wrap = Some(TextWrap::default());
        let mut d = Document::new(300.0, 300.0);
        let layer = d.default_layer();
        for n in [Node::new(NodeId(10), NodeKind::Text(Box::new(area_type()))), art.clone()] {
            d.insert(layer, usize::MAX, n).unwrap();
        }
        resolve_wrap(None, &mut d);
        let what = format!("a blend to be {blend_to_be}, in a group {in_group}");
        let shapes = wrap_shapes(&d, NodeId(10));
        let [shape] = shapes.as_slice() else { panic!("{what}: {shapes:?}") };
        // One box, or two squares with a boundary between them.
        let (boxes, boundaries) = if blend_to_be { (1, vec![]) } else { (2, vec![1]) };
        assert_eq!((shape.path.subpaths.len(), &shape.member_ends), (boxes, &boundaries), "{what}");
        let around = if blend_to_be { bounds } else { Rect::new(0.0, 40.0, 100.0, 60.0) };
        assert_eq!(wrap_outline(&art).bounds(), Some(around), "{what}");
        // Four anchors for each box, one for the shape, and one for each box of a group's members.
        assert_eq!(wrap_work(&d), 4 * boxes + 1 + if blend_to_be && !in_group { 0 } else { boxes }, "{what}");
    }
}

/// A wrap object has type below it only where that type flows around it: one in a group with wrap
/// options has none when all the type of the group is above it.
#[test]
fn a_wrap_object_in_a_wrap_group_has_the_type_of_the_group_below_it() {
    let d = wrap_group_with_type();
    let below = [20, 21, 23, 25, 26, 30].map(|id| has_area_type_below(&d, &[crate::NodeId(id)]));
    assert_eq!(below, [true, false, true, true, true, true]);
}

/// Only the area type below a wrap object with an outline in its layer gets wrap shapes: not that above
/// it or in another layer, nor that below an open line of two points, which has no outline to wrap around.
#[test]
fn only_area_type_below_a_wrap_outline_is_wrapped() {
    use crate::{Document, Node, NodeId, NodeKind};

    let text = |id: u64| Node::new(NodeId(id), NodeKind::Text(Box::new(area_type())));
    let line = Node::path(NodeId(23), craft_geom::shapes::line(Point::new(0.0, 0.0), Point::new(50.0, 50.0)), Appearance::default());
    let [square, line] = [clip_member(20, Rect::new(0.0, 40.0, 10.0, 60.0)), line].map(|mut n| {
        n.extras_mut().wrap = Some(TextWrap::default());
        n
    });
    let mut d = Document::new(300.0, 300.0);
    let (layer, other) = (d.layers[0].id, d.add_layer(None));
    for (layer, n) in [(layer, text(10)), (layer, square), (layer, text(11)), (other, text(12)), (other, line)] {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let mut found: Vec<u64> = wrapped_area_type(&d).into_iter().map(|id| id.0).collect();
    found.sort_unstable();
    assert_eq!(found, [10]);
}

/// An edit of a layer with type in a group with wrap options gives the shapes that resolving the
/// whole document gives: with the options of the group released, with a wrap object above it or in it
/// gone, and with one in it moved.
#[test]
fn a_bounded_wrap_refresh_follows_edits_around_type_in_a_wrap_group() {
    use crate::{Document, NodeId};

    type Edit = fn(&mut Document);
    let edits: [(&str, Edit, [usize; 3]); 4] = [
        ("release the group", |d| d.node_mut(NodeId(20)).unwrap().extras_mut().wrap = None, [4, 3, 3]),
        ("remove the object above the group", |d| drop(d.remove(NodeId(30)).unwrap()), [1, 2, 2]),
        ("remove an object in the group", |d| drop(d.remove(NodeId(26)).unwrap()), [2, 2, 2]),
        ("move an object in the group", |d| d.node_mut(NodeId(25)).unwrap().transform(Affine::translate((5.0, 0.0)), false), [2, 3, 3]),
    ];
    let shapes = |d: &Document| [10, 22, 24].map(|id| wrap_shapes(d, NodeId(id)));
    for (case, edit, counts) in edits {
        let before = wrap_group_with_type();
        let mut d = before.clone();
        edit(&mut d);
        let mut full = d.clone();
        resolve_wrap(None, &mut full);
        let mut work = MAX_WRAP_WORK;
        assert!(resolve_wrap_bounded(&before, &mut d, &mut work).is_some(), "{case}");
        let resolved = shapes(&d);
        assert_eq!(resolved.each_ref().map(Vec::len), counts, "{case}");
        assert_eq!(resolved, shapes(&full), "{case}");
    }
}

#[test]
fn a_wrap_object_below_every_area_type_object_makes_no_outline() {
    use crate::{Appearance, Document, Node, NodeKind};
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let wrap = |d: &mut Document, r: Rect| {
        let id = d.alloc_id();
        let mut n = Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art());
        n.extras_mut().wrap = Some(TextWrap::default());
        n
    };
    // Bottom to top: a wrap object, the area type, then a wrap object.
    let below = wrap(&mut d, Rect::new(0.0, 0.0, 250.0, 250.0));
    d.insert(Some(l), 9, below).unwrap();
    let id = d.alloc_id();
    d.insert(Some(l), 9, Node::new(id, NodeKind::Text(Box::new(area_type())))).unwrap();
    let above = wrap(&mut d, Rect::new(60.0, 40.0, 80.0, 60.0));
    let wraps = d.insert(Some(l), 9, above).unwrap();
    wrap::OUTLINES_MADE.with(|c| c.set(0));
    let mut sources = 0;
    wrap_sources(&d, |_, objects, shapes| {
        sources += 1;
        assert_eq!((objects.len(), shapes.len()), (1, 1));
    });
    assert_eq!(sources, 1);
    assert_eq!(wrap::OUTLINES_MADE.with(|c| c.get()), 1, "only the wrap object above the type is outlined");
    // The objects alone come without a copy of any shape into text space.
    let mut found = vec![];
    wrap_source_objects(&d, &[wraps], |n, objects| found.push((n.id, objects.iter().map(|o| o.id).collect::<Vec<_>>())));
    let mut expected = vec![];
    wrap_sources(&d, |n, objects, _| expected.push((n.id, objects.iter().map(|o| o.id).collect::<Vec<_>>())));
    assert_eq!(found, expected);
    wrap::SHAPES_COPIED.with(|c| c.set(0));
    wrap_source_objects(&d, &[wraps], |_, _| {});
    assert_eq!(wrap::SHAPES_COPIED.with(|c| c.get()), 0, "no wrap shape is copied");
    // A layer without one of the objects asked for is not outlined.
    wrap::OUTLINES_MADE.with(|c| c.set(0));
    wrap_source_objects(&d, &[id], |_, _| panic!("the area type is not a wrap object"));
    assert_eq!(wrap::OUTLINES_MADE.with(|c| c.get()), 0);
}

#[test]
fn area_resizes_its_frame_and_keeps_its_type() {
    let mut t = area_type();
    assert_eq!(t.bounds(), Some(Rect::new(40.0, 40.0, 160.0, 80.0)));
    // Bottom-right handle to (200, 140), about the top-left corner.
    let o = Affine::translate((40.0, 40.0));
    assert!(t.transform_area(o * Affine::scale_non_uniform(160.0 / 120.0, 100.0 / 40.0) * o.inverse()));
    assert_eq!(t.xf, Affine::translate((40.0, 40.0)) * Affine::scale(2.0), "the type keeps its size");
    let b = t.bounds().unwrap();
    assert!((b.x1 - 200.0).abs() < 1e-9 && (b.y1 - 140.0).abs() < 1e-9 && b.x0 == 40.0, "{b:?}");
    assert_eq!(t.area_frame().unwrap().bounds(), Some(b));
    // Point type has no area; a degenerate transform or a non-finite frame changes nothing.
    let mut p = TextObject::point(Point::ZERO, "x", CharStyle::default());
    assert!(!p.transform_area(Affine::scale(2.0)) && p.area_frame().is_none());
    let before = t.clone();
    assert!(!t.transform_area(Affine::scale(f64::INFINITY)));
    t.xf = Affine::scale(0.0);
    assert!(!t.transform_area(Affine::scale(2.0)));
    t.xf = before.xf;
    assert_eq!(t, before);
}

#[test]
fn area_anchors_move_in_document_space() {
    let mut t = area_type();
    // The bottom-right corner (anchor 2) 20 pt right: 10 pt in text space at 2×.
    assert!(t.move_area_anchors(&[(0, 2)], Vec2::new(20.0, 0.0)));
    let TextKind::Area { frame } = &t.kind else { panic!() };
    assert_eq!(frame.subpaths[0].anchors[2].p, Point::new(70.0, 20.0));
    assert_eq!(frame.subpaths[0].anchors[1].p, Point::new(60.0, 0.0), "the others stay");
    // A missing anchor changes nothing.
    let before = t.clone();
    assert!(!t.move_area_anchors(&[(0, 1), (0, 9)], Vec2::new(5.0, 5.0)));
    assert!(!t.move_area_anchors(&[(3, 0)], Vec2::new(5.0, 5.0)));
    assert_eq!(t, before);
}

/// The bounds of area type and type on a path that their transform turns or slants are those of
/// their frame or path on the document, not their own box turned or slanted.
#[test]
fn transformed_type_bounds_follow_its_frame_or_path() {
    let mut t = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
    let diagonal = PathData::new(vec![craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(100.0, 100.0)], false)]);
    let triangle = PathData::new(vec![craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)], true)]);
    // A curve, and a lone anchor off to its side.
    let (start, end) = (Point::ZERO, Point::new(100.0, 100.0));
    let curve =
        [craft_geom::Anchor::with_handles(start, start, Point::new(100.0, 0.0)), craft_geom::Anchor::with_handles(end, Point::new(0.0, 100.0), end)];
    let lone = craft_geom::SubPath::new(vec![craft_geom::Anchor::corner(Point::new(100.0, 0.0))], false);
    let curve = PathData::new(vec![craft_geom::SubPath::new(curve.to_vec(), false), lone]);
    let on_path = |path| TextKind::OnPath { path, start: 0.0, end: None };
    let kinds = [on_path(diagonal), on_path(curve), TextKind::Area { frame: triangle }];
    // Turned, and slanted along one axis or the other.
    let turns =
        [Affine::rotate(std::f64::consts::FRAC_PI_4), Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]), Affine::new([1.0, 0.5, 0.0, 1.0, 0.0, 0.0])];
    for kind in kinds {
        t.kind = kind;
        for xf in turns {
            t.xf = xf;
            let (bounds, drawn) = (t.bounds().unwrap(), t.type_path_outline().unwrap().bounds().unwrap());
            let off = [bounds.x0 - drawn.x0, bounds.y0 - drawn.y0, bounds.x1 - drawn.x1, bounds.y1 - drawn.y1];
            assert!(off.iter().all(|v| v.abs() < 1e-9), "{xf:?}: {bounds:?}, not {drawn:?}");
        }
        // A move and a scale carry the box as it is.
        t.xf = Affine::translate((10.0, 20.0)) * Affine::scale_non_uniform(2.0, 3.0);
        assert_eq!(t.bounds(), Some(Rect::new(10.0, 20.0, 210.0, 320.0)));
    }
}

/// Type on an open path may start before the path's start: the start is kept, saved and read back,
/// while the start bracket stays at the path's start. On a closed path, and for a start that is not
/// finite, the start is the start bracket as before.
#[test]
fn type_on_an_open_path_starts_before_the_path() {
    let pts = [Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0)];
    let on = |closed: bool, start: f64| TextKind::OnPath { path: PathData::new(vec![craft_geom::SubPath::polyline(&pts, closed)]), start, end: None };
    let open = on(false, -0.25);
    assert_eq!(open.path_text_start(), Some(-0.25));
    assert!(open.starts_before_path());
    assert_eq!(open.path_span(), Some((0.0, 1.0)));
    let saved = serde_json::to_value(&open).unwrap();
    assert_eq!(saved["start"], -0.25);
    assert_eq!(serde_json::from_value::<TextKind>(saved).unwrap(), open);
    assert_eq!(on(false, -1e9).path_text_start(), Some(-PATH_LEAD_MAX));
    assert_eq!(on(false, f64::NEG_INFINITY).path_text_start(), Some(0.0));
    assert_eq!(on(false, 0.25).path_text_start(), Some(0.25));
    assert!(!on(false, 0.0).starts_before_path());
    assert_eq!(on(true, -0.25).path_text_start(), Some(0.0));
    assert!(!on(true, -0.25).starts_before_path());
    assert_eq!(TextKind::Point.path_text_start(), None);
}

/// Builds from before [`Justify::Auto`] read new type's alignment as Left or Right (and ignore
/// `justify_auto`); this build reads Auto back.
#[test]
fn auto_alignment_saves_readable_by_older_builds() {
    #[derive(Deserialize, Debug, PartialEq)]
    enum OldJustify {
        Left,
        Center,
        Right,
        JustifyLeft,
        JustifyCenter,
        JustifyRight,
        JustifyAll,
    }
    #[derive(Deserialize)]
    struct OldPara {
        justify: OldJustify,
    }
    #[derive(Deserialize)]
    struct OldText {
        para: OldPara,
    }
    for (direction, physical) in
        [(Some(ParaDirection::RightToLeft), OldJustify::Right), (Some(ParaDirection::LeftToRight), OldJustify::Left), (None, OldJustify::Left)]
    {
        let mut t = TextObject::point(Point::ZERO, "שלום", CharStyle::default());
        t.para = ParaStyle { justify: Justify::Auto, direction, ..Default::default() };
        let json = serde_json::to_string(&t).unwrap();
        let old: OldText = serde_json::from_str(&json).unwrap();
        assert_eq!(old.para.justify, physical, "{json}");
        assert_eq!(serde_json::from_str::<TextObject>(&json).unwrap(), t);
    }
    // Other alignments save as before, without the flag.
    let p = ParaStyle { justify: Justify::Right, ..Default::default() };
    let json = serde_json::to_string(&p).unwrap();
    assert!(!json.contains("justify_auto"), "{json}");
    assert_eq!(serde_json::from_str::<ParaStyle>(&json).unwrap(), p);
    // Files from before the flag keep their alignment.
    assert_eq!(serde_json::from_str::<ParaStyle>(r#"{"justify":"Center"}"#).unwrap().justify, Justify::Center);
}

/// The default character and paragraph styles are in range, and each number outside its range,
/// one that is not a number included, is the error naming its attribute; an attribute the check
/// is not asked about is not checked.
#[test]
fn style_ranges_name_the_attribute_out_of_range() {
    let all = |_: &str| true;
    assert_eq!(CharStyle::default().check_ranges(all), Ok(()));
    let key = |s: CharStyle| s.check_ranges(all).map_err(|e| e.key);
    let d = CharStyle::default();
    assert_eq!(key(CharStyle { baseline_shift: f64::NAN, ..d.clone() }), Err("baseline_shift".into()));
    assert_eq!(key(CharStyle { leading: Some(1e9), ..d.clone() }), Err("leading".into()));
    assert_eq!(key(CharStyle { v_scale: 0.0, ..d.clone() }), Err("v_scale".into()));
    assert_eq!(key(CharStyle { kerning: Some(f64::INFINITY), ..d.clone() }), Err("kerning".into()));
    assert_eq!(key(CharStyle { rotation: 720.0, ..d.clone() }), Err("rotation".into()));
    assert_eq!(key(CharStyle { warichu_lines: 9, ..d.clone() }), Err("warichuLines".into()));
    assert_eq!(key(CharStyle { warichu_chars_before: 0, ..d.clone() }), Err("warichuCharsBefore".into()));
    assert_eq!(key(CharStyle { warichu_chars_after: 11, ..d.clone() }), Err("warichuCharsAfter".into()));
    assert_eq!(key(CharStyle { stroke_miter_limit: 0.0, ..d.clone() }), Err("stroke_miter_limit".into()));
    assert_eq!(key(CharStyle { small_caps: Some(0.0), ..d.clone() }), Err("small_caps".into()));
    let axes = std::iter::once(("wght".to_string(), f64::NAN)).collect();
    assert_eq!(key(CharStyle { font_axes: axes, ..d.clone() }), Err("fontAxes".into()));
    let dash = Some(Dash { pattern: vec![2.0, -1.0], offset: 0.0, align_corners: false });
    assert_eq!(key(CharStyle { stroke_dash: dash, ..d.clone() }), Err("stroke_dash.pattern".into()));
    assert_eq!(CharStyle { size: 0.0, ..d.clone() }.check_ranges(|k| k != "size"), Ok(()));

    let all = |_: &str, _: Option<&str>| true;
    let p = ParaStyle::default();
    assert_eq!(p.check_ranges(Some(&JustificationOptions::default()), &[], all), Ok(()));
    let key = |s: ParaStyle, j: Option<&JustificationOptions>| s.check_ranges(j, &[], all).map_err(|e| e.key);
    assert_eq!(key(ParaStyle { first_line_indent: f64::NAN, ..p.clone() }, None), Err("first_line_indent".into()));
    let stop = TabStop { position: 1.0, align: TabAlign::Left, leader: String::new(), align_on: '.' };
    assert_eq!(key(ParaStyle { tabs: vec![stop.clone(); TabStop::MAX_STOPS + 1], ..p.clone() }, None), Err("tabs".into()));
    let far = TabStop { position: -1.0, ..stop.clone() };
    assert_eq!(key(ParaStyle { tabs: vec![far.clone()], ..p.clone() }, None), Err("tabs.position".into()));
    assert_eq!(ParaStyle { tabs: vec![far.clone()], ..p.clone() }.check_ranges(None, &[far], all), Ok(()), "a kept stop");
    let hyphenation = HyphenationOptions { hyphen_limit: 99, ..HyphenationOptions::default() };
    assert_eq!(key(ParaStyle { hyphenation, ..p.clone() }, None), Err("hyphenation.hyphen_limit".into()));
    let reversed = JustificationOptions { word_spacing: [133.0, 100.0, 80.0], ..JustificationOptions::default() };
    assert_eq!(key(p.clone(), Some(&reversed)), Err("justification.word_spacing".into()));
}

#[test]
fn file_fonts_draw_type_only_while_its_text_is_the_files() {
    use super::file_fonts::*;
    use super::*;
    // The hash is the same everywhere and in every version (saved files carry it).
    assert_eq!(text_hash([""]), 0xcbf2_9ce4_8422_2325);
    assert_eq!(text_hash(["Ham", "burg"]), text_hash(["Hamburg"]));
    assert_ne!(text_hash(["Hamburg"]), text_hash(["Hamburh"]));
    let font = FileFont { family: "Source Serif 9".into(), style: "Regular".into(), key: "k".into() };
    let mut t = TextObject::point(Point::ZERO, "Ham", CharStyle::default());
    t.runs.push(TextRun::new("burg", CharStyle::default()));
    assert!(t.file_fonts_in_use().is_empty());
    t.file_fonts = Some(Box::new(FileFonts::new(vec![font.clone()], "Hamburg")));
    assert_eq!(t.file_fonts_in_use(), std::slice::from_ref(&font));
    // Saved and read back.
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains(r#""fileFonts":{"fonts":[{"family":"Source Serif 9","style":"Regular","key":"k"}]"#), "{json}");
    assert_eq!(serde_json::from_str::<TextObject>(&json).unwrap(), t);
    // Edited: none.
    t.runs[1].text.push('s');
    assert!(t.file_fonts_in_use().is_empty());
    // A file's list past the cap: the first ones.
    t.runs[1].text.pop();
    t.file_fonts.as_mut().unwrap().fonts = vec![font; MAX_FILE_FONTS + 5];
    assert_eq!(t.file_fonts_in_use().len(), MAX_FILE_FONTS);
}

/// Clipboard conversion preserves small dimensions and removes only negligible rounding noise.
#[test]
fn fragment_scaling_keeps_small_positive_dimensions() {
    for scale in [1e-10, 1e-8, 3e-8, 4e-8, 7e-8] {
        let mut t = TextObject::point(Point::ZERO, "a", CharStyle { size: 20.0, ..Default::default() });
        t.xf = Affine::scale(scale);
        t.runs[0].style.baseline_shift = -20.0;
        t.runs[0].style.leading = Some(20.0);
        t.para.left_indent = 20.0;
        let f = TypeFragment { runs: t.runs.clone(), paras: vec![t.para.clone()], ruby: vec![] };
        let shown = t.fragment_to_document(f.clone());
        assert!((shown.runs[0].style.size / (20.0 * scale) - 1.0).abs() < 1e-9);
        assert_eq!(shown.runs[0].style.baseline_shift, -shown.runs[0].style.size);
        assert_eq!(shown.runs[0].style.leading, Some(shown.runs[0].style.size));
        assert_eq!(shown.paras[0].left_indent, shown.runs[0].style.size);
        assert_eq!(shown.runs[0].style.tcy_up_down, 0.0);
        let restored = t.fragment_from_document(shown);
        assert!((restored.runs[0].style.size / f.runs[0].style.size - 1.0).abs() < 1e-9);
        assert!((restored.paras[0].left_indent / f.paras[0].left_indent - 1.0).abs() < 1e-9);
        t.xf = Affine::scale_non_uniform(scale, 1.0);
        let shown = t.fragment_to_document(f.clone());
        assert!((shown.runs[0].style.h_scale / (f.runs[0].style.h_scale * scale) - 1.0).abs() < 1e-9);
        assert!((t.fragment_from_document(shown).runs[0].style.h_scale - f.runs[0].style.h_scale).abs() < 1e-9);
    }
    // Ordinary floating-point noise still disappears at normal dimensions.
    let mut t = TextObject::point(Point::ZERO, "a", CharStyle { size: 20.0, ..Default::default() });
    t.xf = Affine::scale(2.0 + 1e-12);
    let shown = t.fragment_to_document(TypeFragment { runs: t.runs.clone(), ..Default::default() });
    assert_eq!(shown.runs[0].style.size, 40.0);
}

/// Inline art's extra raise is independent of character size in either writing direction.
#[test]
fn fragment_scaling_keeps_inline_art_raise() {
    for vertical in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.vertical = vertical;
        t.xf = Affine::scale(2.0);
        let mut art = InlineArt::new("mark");
        art.baseline_shift = -4.0;
        let f = TypeFragment { runs: vec![TextRun::inline(art, CharStyle::default())], paras: vec![], ruby: vec![] };
        let shown = t.fragment_to_document(f.clone());
        assert_eq!(shown.runs[0].inline.as_ref().unwrap().baseline_shift, -8.0);
        assert_eq!(t.fragment_from_document(shown), f);
        t.xf = Affine::IDENTITY;
        assert_eq!(t.fragment_to_document(f.clone()), f);
    }
}

/// Copied type takes its pattern tiles, placed gradients, strokes and contour distances at the size
/// they are drawn at, and pasting stores them at the destination's scale. Strokes and contours
/// scale by the square root of the absolute determinant.
#[test]
fn fragment_scaling_keeps_character_paints_and_strokes_as_drawn() {
    use crate::color::{
        Color, ContourDirection, ContourGradient, Freeform, FreeformPoint, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint,
    };

    let gradient = |kind| GradientPaint::new(Gradient::new(kind, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let tile = Affine::translate((3.0, 5.0)) * Affine::rotate(0.4);
    let (start, end, at) = (Point::new(2.0, -8.0), Point::new(30.0, -8.0), Point::new(6.0, -4.0));
    let mut placed = gradient(GradientKind::Linear);
    placed.geom = Some(GradientGeom { start, end, aspect: 1.0, focal: None });
    let mut points = gradient(GradientKind::Freeform);
    points.freeform = Some(Freeform { points: vec![FreeformPoint::new(at, Color::BLACK)], ..Default::default() });
    let mut contour = gradient(GradientKind::Contour);
    contour.contour = Some(ContourGradient { distance: 5.0, direction: ContourDirection::Outward, ..Default::default() });
    let fitted = Paint::Gradient(Box::new(gradient(GradientKind::Radial)));
    let [placed, points, contour, unset_contour] = [placed, points, contour, gradient(GradientKind::Contour)].map(|g| Paint::Gradient(Box::new(g)));
    let pattern = Paint::Pattern { pattern: "Dots".into(), xf: tile };
    let run = |fill: &Paint, stroke: &Paint| {
        let dash = Dash { pattern: vec![4.0, 2.0], offset: 1.0, align_corners: false };
        let style = CharStyle { fill: fill.clone(), stroke: stroke.clone(), stroke_width: 2.0, stroke_dash: Some(dash), ..Default::default() };
        TextRun::new("a", style)
    };
    let runs = vec![run(&pattern, &placed), run(&points, &pattern), run(&contour, &unset_contour), run(&fitted, &contour)];
    let f = TypeFragment { runs, ..Default::default() };

    // `f`'s paints are the ones above mapped through `a`; its strokes and contours are scaled by `mean`.
    let check = |f: &TypeFragment, a: Affine, mean: f64| {
        let near = |v: f64, to: f64| assert!((v - to).abs() < 1e-9, "{v} != {to} at {a:?}");
        let near_point = |p: Point, to: Point| assert!(p.distance(to) < 1e-9, "{p:?} != {to:?} at {a:?}");
        let placed_tile = |p: &Paint| {
            let Paint::Pattern { xf, .. } = p else { panic!("expected a pattern") };
            for p in [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)] {
                near_point(*xf * p, a * tile * p);
            }
        };
        let grad = |p: &Paint| {
            let Paint::Gradient(g) = p else { panic!("expected a gradient") };
            g.clone()
        };
        let [first, second, third, last] = f.runs.as_slice() else { panic!("expected four runs") };
        placed_tile(&first.style.fill);
        let geom = grad(&first.style.stroke).geom.unwrap();
        near_point(geom.start, a * start);
        near_point(geom.end, a * end);
        near_point(grad(&second.style.fill).freeform.unwrap().points[0].at, a * at);
        placed_tile(&second.style.stroke);
        let drawn = grad(&third.style.fill).contour().unwrap();
        near(drawn.distance, 5.0 * mean);
        assert_eq!(drawn.direction, ContourDirection::Outward);
        near(grad(&third.style.stroke).contour().unwrap().distance, ContourGradient::default().distance * mean);
        assert_eq!(last.style.fill, fitted);
        near(grad(&last.style.stroke).contour().unwrap().distance, 5.0 * mean);
        for r in &f.runs {
            near(r.style.stroke_width, 2.0 * mean);
            let dash = r.style.stroke_dash.as_ref().unwrap();
            near(dash.pattern[0], 4.0 * mean);
            near(dash.pattern[1], 2.0 * mean);
            near(dash.offset, mean);
        }
    };
    for (sx, sy, mean) in [(2.0, 2.0, 2.0), (8.0, 2.0, 4.0), (0.5, 2.0, 1.0)] {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.xf = Affine::translate((40.0, 60.0)) * Affine::rotate(0.3) * Affine::scale_non_uniform(sx, sy);
        let shown = t.fragment_to_document(f.clone());
        check(&shown, Affine::scale_non_uniform(sx, sy), mean);
        check(&t.fragment_from_document(shown), Affine::IDENTITY, 1.0);
        check(&t.fragment_from_document(f.clone()), Affine::scale_non_uniform(1.0 / sx, 1.0 / sy), 1.0 / mean);
    }

    // Sheared type: a vertical shear, a horizontal one, and a slant that keeps both axes' lengths.
    for coeffs in [[1.0, 1.0, 0.0, 1.0, 0.0, 0.0], [1.0, 0.0, 1.0, 1.0, 0.0, 0.0], [1.0, 0.0, 0.6, 0.8, 0.0, 0.0]] {
        let xf = Affine::new(coeffs);
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.xf = xf;
        t.runs.clone_from(&f.runs);
        let scale = t.style_scale().unwrap();
        // A transform with unit determinant has no stroke scale factor.
        let stroke_scale = crate::Scaling::factor(t.xf).unwrap_or(1.0);
        let shown = t.fragment_to_document(f.clone());
        check(&shown, Affine::scale_non_uniform(scale.points * scale.horizontal, scale.points), stroke_scale);
        assert_eq!(t.fragment_from_document(shown.clone()), f);
        let mut other = TextObject::point(Point::ZERO, "", CharStyle::default());
        other.xf = xf;
        let pasted = other.fragment_from_document(shown);
        for (stored, original) in pasted.runs.iter().zip(&f.runs) {
            assert!((stored.style.stroke_width - original.style.stroke_width).abs() < 1e-9);
        }
        if coeffs == [1.0, 0.0, 0.6, 0.8, 0.0, 0.0] {
            let geom = GradientGeom { start, end, aspect: 1e-9, focal: None };
            let mut radial = gradient(GradientKind::Radial);
            radial.geom = Some(geom);
            let shown = t.fragment_to_document(TypeFragment { runs: vec![run(&Paint::Gradient(Box::new(radial)), &pattern)], ..Default::default() });
            let Paint::Gradient(g) = &shown.runs[0].style.fill else { panic!("expected a gradient") };
            assert_eq!(g.geom, Some(geom));
        }
    }

    // Copying scaled type preserves the length of a short gradient, however far from the origin.
    for (x, length) in [(1000.0, 2e-7), (500000.0, 2e-7), (500000.0, 1.1e-9)] {
        let (from, to) = (Point::new(x, 0.0), Point::new(x + length, 0.0));
        let mut short = gradient(GradientKind::Linear);
        short.geom = Some(GradientGeom { start: from, end: to, aspect: 1.0, focal: None });
        let mut short_points = gradient(GradientKind::Freeform);
        // The third point is far from the two that are close together.
        let ends = [(from, Color::BLACK), (to, Color::WHITE), (Point::new(x + 1.0, 4.0), Color::BLACK)];
        short_points.freeform = Some(Freeform { points: ends.map(|(at, color)| FreeformPoint::new(at, color)).to_vec(), ..Default::default() });
        let [short, short_points] = [short, short_points].map(|g| Paint::Gradient(Box::new(g)));
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.xf = Affine::scale(2.0);
        let shown = t.fragment_to_document(TypeFragment { runs: vec![run(&short, &short_points)], ..Default::default() });
        let style = &shown.runs[0].style;
        let (Paint::Gradient(linear), Paint::Gradient(freeform)) = (&style.fill, &style.stroke) else { panic!("expected gradients") };
        let (geom, points) = (linear.geom.as_ref().unwrap(), &freeform.freeform.as_ref().unwrap().points);
        // The coordinates near 1,000,000 are about 1.2e-10 apart.
        for (what, drawn) in [("linear", geom.start.distance(geom.end)), ("freeform", points[0].at.distance(points[1].at))] {
            assert!((drawn - 2.0 * from.distance(to)).abs() < 5e-10, "{what} gradient {length} long at {x} is drawn {drawn} long");
        }
    }

    // Pasted back into the type it was copied from, the type has equal attributes: values that have
    // no short decimal form, an unset contour distance, and a conic gradient turned against an
    // uneven scale included.
    let mut conic = gradient(GradientKind::Conic);
    conic.geom = Some(GradientGeom { start, end: Point::new(20.0, 7.0), aspect: 0.7, focal: None });
    let mut own = f.clone();
    own.runs.push(run(&Paint::Gradient(Box::new(conic)), &pattern));
    own.paras = vec![ParaStyle { left_indent: 14.173228346456693, space_before: 2.834645669291339, ..Default::default() }];
    for (sx, sy) in [(0.72, 0.72), (1.29, 1.29), (2.0, 2.0), (8.0, 2.0), (0.79, 1.83)] {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs.clone_from(&own.runs);
        t.para = own.paras[0].clone();
        t.xf = Affine::rotate(0.3) * Affine::scale_non_uniform(sx, sy);
        let shown = t.fragment_to_document(own.clone());
        assert_ne!(shown, own);
        assert_eq!(t.fragment_from_document(shown), own, "{sx} x {sy}");
    }

    // Both the head with its glyph choice and the tail without it keep their stored paints.
    let mut style = own.runs.last().unwrap().style.clone();
    style.glyph_alternate = Some(GlyphChoice { ch: 'a', gid: 1, font: "Test".into(), version: String::new() });
    let mut t = TextObject::point(Point::ZERO, "ab", style.clone());
    t.xf = Affine::scale_non_uniform(8.0, 2.0);
    let tail_style = CharStyle { glyph_alternate: None, ..style.clone() };
    for (at, run) in [(0, TextRun::new("a", style)), (1, TextRun::new("b", tail_style))] {
        let part = TypeFragment { runs: vec![run], ..Default::default() };
        assert_eq!(t.fragment_from_document_at(t.fragment_to_document(part.clone()), at), part);
    }

    // Distinct contour settings can have equal document attributes. Each pasted run gets its own
    // stored style, including when both runs are pasted together.
    let mut explicit_contour = gradient(GradientKind::Contour);
    explicit_contour.contour = Some(ContourGradient::default());
    let explicit_contour = Paint::Gradient(Box::new(explicit_contour));
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    t.runs = vec![run(&unset_contour, &pattern), run(&explicit_contour, &pattern)];
    t.xf = Affine::scale(0.72);
    let own = TypeFragment { runs: t.runs.clone(), ..Default::default() };
    let shown = t.fragment_to_document(own.clone());
    assert_ne!(own.runs[0].style, own.runs[1].style);
    assert_eq!(shown.runs[0].style, shown.runs[1].style);
    for (at, run) in own.runs.iter().enumerate() {
        let part = TypeFragment { runs: vec![run.clone()], ..Default::default() };
        assert_eq!(t.fragment_from_document_at(t.fragment_to_document(part.clone()), at), part);
    }
    assert_eq!(t.fragment_from_document_at(shown, 0), own);

    // Type with the same scale that has none of those runs gets the values without rounding noise.
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    t.xf = Affine::scale(0.72);
    let plain_tile = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    let even = TypeFragment { runs: vec![run(&plain_tile, &placed), run(&points, &contour)], ..Default::default() };
    assert_eq!(t.fragment_from_document(t.fragment_to_document(even.clone())), even);

    // A contour distance past the limit on the clipboard returns to the type it came from as it was,
    // and is kept to the limit in type without that scale.
    let distance = |f: &TypeFragment| {
        let Paint::Gradient(g) = &f.runs[2].style.fill else { panic!("expected a gradient") };
        g.contour().unwrap().distance
    };
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    let plain = t.clone();
    t.xf = Affine::scale(ContourGradient::MAX_DISTANCE);
    let shown = t.fragment_to_document(f);
    assert!(distance(&shown) > ContourGradient::MAX_DISTANCE);
    assert!((distance(&t.fragment_from_document(shown.clone())) - 5.0).abs() < 1e-9);
    assert_eq!(distance(&plain.fragment_from_document(shown)), ContourGradient::MAX_DISTANCE);
}

/// Clipboard distances may exceed local storage limits before destination conversion.
#[test]
fn fragment_scaling_keeps_large_intermediate_distances() {
    for (vertical, xf, along, between) in [
        (false, Affine::scale(2.0), 2.0, 2.0),
        (false, Affine::scale_non_uniform(4.0, 2.0), 4.0, 2.0),
        (true, Affine::scale_non_uniform(4.0, 2.0), 2.0, 4.0),
    ] {
        let mut t = TextObject::point(Point::ZERO, "a", CharStyle::default());
        t.xf = xf;
        t.vertical = vertical;
        t.runs[0].style.size = crate::MAX_COORD * 0.8;
        t.para.left_indent = crate::MAX_COORD * 0.8;
        t.para.space_before = 5.0;
        t.para.tabs = vec![TabStop { position: 80_000.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
        let f = TypeFragment { runs: t.runs.clone(), paras: vec![t.para.clone()], ruby: vec![RubySpan::new(0, 1, "aye")] };
        let shown = t.fragment_to_document(f.clone());
        assert_eq!(shown.paras[0].tabs[0].position, f.paras[0].tabs[0].position * along);
        assert_eq!(shown.paras[0].space_before, f.paras[0].space_before * between);
        assert!(shown.paras[0].tabs[0].position > 100_000.0);
        assert!(shown.runs[0].style.size > crate::MAX_COORD);
        assert!(shown.paras[0].left_indent > crate::MAX_COORD);
        assert_eq!(t.fragment_from_document(shown.clone()), f);
        let identity = TextObject::point(Point::ZERO, "", CharStyle::default());
        assert_eq!(identity.fragment_from_document(shown).paras[0].tabs[0].position, 100_000.0);
        // Unrepresentable transforms leave the fragment unchanged.
        t.xf = Affine::scale(0.0);
        assert_eq!(t.fragment_to_document(f.clone()), f);
        assert_eq!(t.fragment_from_document(f.clone()), f);
        t.xf = Affine::scale(1e308);
        assert_eq!(t.fragment_to_document(f.clone()), f);
    }
}

#[test]
fn fragment_append_ignores_invalid_ruby_ranges() {
    let style = CharStyle::default();
    let first_reading = RubySpan::new(0, "漢".len(), "かん");
    let next_reading = RubySpan::new(0, "字".len(), "じ");
    let mut first = TypeFragment { runs: vec![TextRun::new("漢", style.clone())], ruby: vec![first_reading.clone()], ..Default::default() };
    let next = TypeFragment {
        runs: vec![TextRun::new("字", style)],
        ruby: vec![next_reading.clone(), RubySpan::new(usize::MAX, 0, "invalid"), RubySpan::new(0, "字".len() + 1, "outside")],
        ..Default::default()
    };
    first.append(next);
    assert_eq!(first.text(), "漢字");
    assert_eq!(first.ruby, [first_reading, RubySpan { start: "漢".len(), end: "漢字".len(), ..next_reading }]);
}

/// A shear keeps the lengths of character strokes exactly, so type with and without one shows the
/// same weight.
#[test]
fn a_shear_does_not_scale_character_strokes() {
    let mut t = TextObject::point(Point::ZERO, "a", CharStyle::default());
    for degrees in 0..=60 {
        t.xf = Affine::new([1.0, 0.0, f64::from(degrees).to_radians().tan(), 1.0, 0.0, 0.0]);
        assert_eq!(t.stroke_scale(), Some(1.0), "{degrees} degrees");
    }
    t.xf = Affine::scale_non_uniform(3.0, 1.0);
    assert_eq!(t.stroke_scale(), Some(3f64.sqrt()));
    t.xf = Affine::scale(0.0);
    assert_eq!(t.stroke_scale(), None);
}

/// Nested lists scale their effective indent and keep identity and same-object conversions.
#[test]
fn fragment_scaling_keeps_nested_list_indent() {
    for vertical in [false, true] {
        for level in [1, 2, 4] {
            let mut t = TextObject::point(Point::ZERO, "a", CharStyle::default());
            t.vertical = vertical;
            let mut list = ParaList::bulleted(Bullet::Dot);
            list.level = level;
            t.para.list = Some(list);
            t.para.left_indent = 18.0;
            let f = TypeFragment { runs: t.runs.clone(), paras: vec![t.para.clone()], ..Default::default() };
            assert_eq!(t.fragment_to_document(f.clone()), f);
            t.xf = Affine::scale(2.0);
            let shown = t.fragment_to_document(f.clone());
            assert_eq!(shown.paras[0].laid_out_left_indent(), t.para.laid_out_left_indent() * 2.0);
            assert_eq!(t.fragment_from_document(shown), f);
            t.xf = Affine::scale(0.0);
            assert_eq!(t.fragment_to_document(f.clone()), f);
            // A change only across lines keeps even a tiny along-line indent exactly.
            t.xf = if vertical { Affine::scale_non_uniform(2.0, 1.0) } else { Affine::scale_non_uniform(1.0, 2.0) };
            let mut tiny = f;
            tiny.paras[0].left_indent = 1e-10;
            assert_eq!(t.fragment_to_document(tiny.clone()).paras[0].left_indent, tiny.paras[0].left_indent);
        }
    }
}

/// Implicit grids survive serialization; invalid saved intervals use the standard grid.
#[test]
fn paragraph_tab_interval_validates_saved_values() {
    for value in [None, Some(0.0), Some(-1.0), Some(f64::INFINITY), Some(f64::NAN)] {
        let p = ParaStyle { default_tab_interval: value, ..Default::default() };
        assert_eq!(p.tab_interval(), DEFAULT_TAB_INTERVAL);
    }
    let p = ParaStyle { default_tab_interval: Some(72.0), ..Default::default() };
    let saved = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<ParaStyle>(&saved).unwrap(), p);
    let old: ParaStyle = serde_json::from_str("{}").unwrap();
    assert_eq!(old.tab_interval(), DEFAULT_TAB_INTERVAL);
}

/// Small nested-list distances survive conversion without being rounded to zero.
#[test]
fn fragment_scaling_keeps_tiny_effective_list_indent() {
    for vertical in [false, true] {
        for scale in [1e-10, 3e-8, 1.3, 2.0] {
            let mut t = TextObject::point(Point::ZERO, "a", CharStyle::default());
            t.vertical = vertical;
            t.xf = Affine::scale(scale);
            let mut list = ParaList::bulleted(Bullet::Dot);
            list.level = 2;
            t.para.list = Some(list);
            t.para.left_indent = 18.0;
            let f = TypeFragment { runs: t.runs.clone(), paras: vec![t.para.clone()], ..Default::default() };
            let shown = t.fragment_to_document(f.clone());
            let expected = t.para.laid_out_left_indent() * scale;
            assert!((shown.paras[0].laid_out_left_indent() / expected - 1.0).abs() < 1e-6);
            let restored = t.fragment_from_document(shown);
            assert!((restored.paras[0].left_indent / f.paras[0].left_indent - 1.0).abs() < 1e-6);
        }
    }
}

#[test]
fn baking_text_scale_preserves_character_contour_paint() {
    use crate::color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Contour,
        vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
    ))));
    let mut text = TextObject::point(Point::ZERO, "Type", CharStyle { fill: paint.clone(), stroke: paint, stroke_width: 2.0, ..Default::default() });
    text.xf = Affine::scale(2.0);
    assert!(text.scale_text_attributes());
    for paint in [&text.runs[0].style.fill, &text.runs[0].style.stroke] {
        let Paint::Gradient(g) = paint else { panic!("expected a contour gradient") };
        assert_eq!(g.contour().unwrap().distance, 2.0 * ContourGradient::default().distance);
    }
    assert_eq!(text.runs[0].style.stroke_width, 4.0);
    assert_eq!(text.xf, Affine::IDENTITY);
    text.xf = Affine::scale_non_uniform(2.0, 3.0);
    assert!(!text.scale_text_attributes());
    assert_eq!(text.xf, Affine::scale_non_uniform(2.0, 3.0));

    text.xf = Affine::scale(ContourGradient::MAX_DISTANCE);
    let size = text.runs[0].style.size;
    assert!(!text.scale_text_attributes());
    assert_eq!(text.runs[0].style.size, size, "a refused bake leaves character attributes intact");
}

#[test]
fn baking_non_uniform_text_scale_keeps_disabled_contour_stroke() {
    use crate::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let stroke = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Contour,
        vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
    ))));
    let mut text = TextObject::point(Point::ZERO, "Type", CharStyle { stroke: stroke.clone(), stroke_width: 0.0, ..Default::default() });
    text.xf = Affine::scale_non_uniform(2.0, 3.0);
    let expected = text.effective_char_style(&text.runs[0].style).unwrap();
    assert!(text.scale_text_attributes());
    assert_eq!(text.xf, Affine::IDENTITY);
    let style = &text.runs[0].style;
    assert_eq!(style.size, expected.size);
    assert_eq!(style.h_scale, expected.h_scale);
    assert_eq!(style.stroke, stroke);
    assert!(!style.has_stroke());
}

#[test]
fn baking_non_uniform_text_scale_keeps_clear_character_contour_paint() {
    use crate::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let mut stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    for stop in &mut stops {
        stop.opacity = 0.0;
    }
    let contour = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    for style in
        [CharStyle { stroke: contour.clone(), stroke_width: 2.0, ..Default::default() }, CharStyle { fill: contour.clone(), ..Default::default() }]
    {
        let mut text = TextObject::point(Point::ZERO, "Type", style.clone());
        text.xf = Affine::scale_non_uniform(2.0, 3.0);
        let expected = text.effective_char_style(&style).unwrap();
        assert_eq!(text.try_scale_text_attributes(), Ok(true));
        assert_eq!(text.xf, Affine::IDENTITY);
        let baked = &text.runs[0].style;
        assert_eq!((baked.size, baked.h_scale), (expected.size, expected.h_scale));
        assert_eq!((&baked.fill, &baked.stroke), (&style.fill, &style.stroke));
    }
}

/// Taking an even scale out of the matrix of type leaves the turn of the matrix and where the type is,
/// gives the lengths without the noise of the multiplication, and scales what was measured of it. A
/// paragraph keeps the standard grid of tab stops where no tab of its story goes to one.
#[test]
fn taking_an_even_scale_keeps_the_turn_and_the_measured_box() {
    use crate::color::{Color, Paint};

    let style = CharStyle { size: 0.7, leading: Some(1.1), stroke: Paint::solid(Color::BLACK), stroke_width: 0.3, ..Default::default() };
    assert!(TextObject::point(Point::ZERO, "A\ttab", style.clone()).uses_tab_stops());
    assert!(!TextObject::point(Point::ZERO, "Type", style.clone()).uses_tab_stops());
    let wider = Some(3.0 * DEFAULT_TAB_INTERVAL);
    for (words, tabbed, interval) in [("Type", false, None), ("Type", true, wider), ("A\ttab", true, wider)] {
        let mut text = TextObject::point(Point::ZERO, words, style.clone());
        text.para.left_indent = 1.1;
        text.xf = Affine::translate((40.0, 60.0)) * Affine::rotate(0.3) * Affine::scale(3.0);
        text.cached_bounds = Some(Rect::new(0.0, -1.0, 5.0, 2.0));
        let corner = text.xf * Point::new(5.0, 2.0);
        assert!(text.take_scale(3.0, tabbed));
        let now = &text.runs[0].style;
        assert_eq!((now.size, now.leading, now.stroke_width, text.para.left_indent), (2.1, Some(3.3), 0.9, 3.3), "{words}");
        assert_eq!(text.para.default_tab_interval, interval, "{words}");
        assert_eq!(text.cached_bounds, Some(Rect::new(0.0, -3.0, 15.0, 6.0)), "{words}");
        assert!((text.xf * Point::new(15.0, 6.0)).distance(corner) < 1e-9, "{words}: {:?}", text.xf);
        let turn = text.style_scale().unwrap();
        assert!((turn.points - 1.0).abs() < 1e-9 && (turn.horizontal - 1.0).abs() < 1e-9, "{words}: {turn:?}");
    }
}

/// Area type that takes a scale keeps the lines its file laid it out in, with and without tab stops
/// in its story, and type edited since it was read doesn't get them back.
#[test]
fn area_type_that_takes_a_scale_keeps_the_lines_of_its_file() {
    let frame = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 40.0));
    let mut text = TextObject::point(Point::ZERO, "Some words", CharStyle { size: 1.2, ..Default::default() });
    text.kind = TextKind::Area { frame };
    text.para.space_after = 0.5;
    text.xf = Affine::scale(10.0);
    text.keep_source_lines(vec![5, 10], vec![]);
    for (tabbed, interval) in [(false, None), (true, Some(10.0 * DEFAULT_TAB_INTERVAL))] {
        let mut large = text.clone();
        assert!(large.take_scale(10.0, tabbed));
        assert_eq!((large.para.space_after, large.para.default_tab_interval), (5.0, interval));
        assert_eq!(large.source_lines_in_use().map(|lines| lines.ends.as_slice()), Some([5, 10].as_slice()), "tabbed: {tabbed}");
    }
    text.runs[0].text.push('s');
    assert!(text.take_scale(10.0, false));
    assert_eq!(text.source_lines_in_use(), None);
}

/// Area type of one cell that takes a scale takes it into the gutters it doesn't use, as type with
/// columns does. The gutter of new area type stays as it is in type of one cell.
#[test]
fn area_type_that_takes_a_scale_scales_its_unused_gutters() {
    for (columns, gutter, row_gutter, want) in [
        (1, 1.8, None, (18.0, None)),
        (1, 1.8, Some(2.5), (18.0, Some(25.0))),
        (1, 18.0, None, (18.0, None)),
        (2, 1.8, Some(2.5), (18.0, Some(25.0))),
        (2, 18.0, None, (180.0, None)),
    ] {
        let mut text = TextObject::point(Point::ZERO, "Some words", CharStyle::default());
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 400.0)) };
        (text.area.columns, text.area.gutter, text.area.row_gutter) = (columns, gutter, row_gutter);
        text.xf = Affine::scale(10.0);
        assert!(text.take_scale(10.0, false));
        assert_eq!((text.area.gutter, text.area.row_gutter), want, "{columns} columns, {gutter}");
    }
}

/// Type whose size, stroke weight or tab stop would be past the range of a document keeps its scale in
/// the matrix.
#[test]
fn type_that_cannot_take_a_scale_stays_as_it_is() {
    let mut large = TextObject::point(Point::ZERO, "Type", CharStyle { size: crate::MAX_COORD / 2.0, ..Default::default() });
    large.xf = Affine::scale(3.0);
    let mut stroked = TextObject::point(Point::ZERO, "Type", CharStyle { stroke_width: crate::MAX_COORD / 2.0, ..Default::default() });
    stroked.xf = Affine::scale(3.0);
    let mut tabbed = TextObject::point(Point::ZERO, "A\ttab", CharStyle::default());
    tabbed.para.tabs = vec![TabStop { position: 40_000.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
    tabbed.xf = Affine::scale(3.0);
    for mut text in [large, stroked, tabbed] {
        let before = text.clone();
        assert!(!text.take_scale(3.0, true), "{:?}", text.xf);
        assert!(!text.take_scale(0.0, true), "{:?}", text.xf);
        assert_eq!(text, before);
    }
}

/// A radial gradient far thinner across than along keeps its extent across when type is copied
/// from or pasted into scaled type, and when Scale Text Attributes bakes the scale.
#[test]
fn text_scale_keeps_thin_radial_gradients() {
    use crate::color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let mut thin = GradientPaint::new(Gradient::new(GradientKind::Radial, stops));
    thin.geom = Some(GradientGeom { start: Point::new(2.0, -8.0), end: Point::new(30.0, -8.0), aspect: 1e-9, focal: None });
    let style = CharStyle { fill: Paint::Gradient(Box::new(thin)), ..Default::default() };
    let copied = TypeFragment { runs: vec![TextRun::new("a", style.clone())], ..Default::default() };
    // `ratio` is the vertical scale over the horizontal one.
    let check = |style: &CharStyle, ratio: f64, step: &str| {
        let Paint::Gradient(g) = &style.fill else { panic!("expected a gradient") };
        let aspect = g.geom.unwrap().aspect;
        assert!((aspect / (1e-9 * ratio) - 1.0).abs() < 1e-9, "{step}: {aspect} at ratio {ratio}");
    };
    for (sx, sy) in [(2.0, 2.0), (3.0, 0.5)] {
        let mut t = TextObject::point(Point::ZERO, "a", style.clone());
        t.xf = Affine::scale_non_uniform(sx, sy);
        check(&t.fragment_to_document(copied.clone()).runs[0].style, sy / sx, "copied");
        let mut destination = TextObject::point(Point::ZERO, "", CharStyle::default());
        destination.xf = t.xf;
        check(&destination.fragment_from_document(copied.clone()).runs[0].style, sx / sy, "pasted");
        assert_eq!(t.try_scale_text_attributes(), Ok(true));
        check(&t.runs[0].style, sy / sx, "baked");
    }
}

/// Character paints and strokes are drawn in text space, through the object's transform: baking the
/// scale into the characters keeps their tiles, placed gradients, weights and dashes as they are
/// drawn. A horizontal linear fill without a place of its own still fits the type.
#[test]
fn baking_text_scale_keeps_character_paints_and_strokes_as_drawn() {
    use crate::color::{Color, Freeform, FreeformPoint, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};

    let gradient = |kind| GradientPaint::new(Gradient::new(kind, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let tile = Affine::translate((3.0, 5.0)) * Affine::rotate(0.4);
    let pattern = Paint::Pattern { pattern: "Dots".into(), xf: tile };
    let (start, end, at) = (Point::new(2.0, -8.0), Point::new(30.0, -8.0), Point::new(6.0, -4.0));
    let mut placed = gradient(GradientKind::Linear);
    placed.geom = Some(GradientGeom { start, end, aspect: 1.0, focal: None });
    let mut points = gradient(GradientKind::Freeform);
    points.freeform = Some(Freeform { points: vec![FreeformPoint::new(at, Color::BLACK)], ..Default::default() });
    let fitted = Paint::Gradient(Box::new(gradient(GradientKind::Linear)));
    let (placed, points) = (Paint::Gradient(Box::new(placed)), Paint::Gradient(Box::new(points)));
    let paints = [(pattern.clone(), placed.clone()), (placed, pattern), (fitted.clone(), points)];

    for (sx, sy) in [(2.0, 2.0), (3.0, 0.5)] {
        let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
        text.runs = paints
            .iter()
            .map(|(fill, stroke)| {
                let dash = Dash { pattern: vec![4.0, 2.0], offset: 1.0, align_corners: false };
                let style =
                    CharStyle { fill: fill.clone(), stroke: stroke.clone(), stroke_width: 2.0, stroke_dash: Some(dash), ..Default::default() };
                TextRun::new("Type", style)
            })
            .collect();
        text.xf = Affine::translate((40.0, 60.0)) * Affine::rotate(0.3) * Affine::scale_non_uniform(sx, sy);
        let before = text.clone();
        assert_eq!(text.try_scale_text_attributes(), Ok(true));

        let near = |a: Point, b: Point| assert!(a.distance(b) < 1e-9, "{a:?} != {b:?} at {sx}x{sy}");
        let same = |was: &Paint, now: &Paint| match (was, now) {
            (Paint::Pattern { xf: was, .. }, Paint::Pattern { xf: now, .. }) => {
                for p in [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)] {
                    near(text.xf * *now * p, before.xf * *was * p);
                }
            }
            (Paint::Gradient(was), Paint::Gradient(now)) => {
                assert_eq!(was.geom.is_some(), now.geom.is_some());
                if let (Some(was), Some(now)) = (was.geom, now.geom) {
                    near(text.xf * now.start, before.xf * was.start);
                    near(text.xf * now.end, before.xf * was.end);
                }
                assert_eq!(was.freeform.is_some(), now.freeform.is_some());
                if let (Some(was), Some(now)) = (&was.freeform, &now.freeform) {
                    near(text.xf * now.points[0].at, before.xf * was.points[0].at);
                }
            }
            _ => panic!("the kind of paint changed"),
        };
        let drawn = (sx * sy).sqrt();
        for (was, now) in before.runs.iter().map(|r| &r.style).zip(text.runs.iter().map(|r| &r.style)) {
            same(&was.fill, &now.fill);
            same(&was.stroke, &now.stroke);
            assert!((now.stroke_width - was.stroke_width * drawn).abs() < 1e-9, "{} at {sx}x{sy}", now.stroke_width);
            let (was, now) = (was.stroke_dash.as_ref().unwrap(), now.stroke_dash.as_ref().unwrap());
            assert!((now.pattern[0] - was.pattern[0] * drawn).abs() < 1e-9 && (now.offset - was.offset * drawn).abs() < 1e-9);
        }
        assert_eq!(text.runs[2].style.fill, fitted);
    }
}

/// Snapping takes the place of a paint within rounding of another's, and leaves one farther off, of
/// another pattern or with a conic sweep the other way as it is.
#[test]
fn snapping_character_paints_joins_only_places_within_rounding() {
    use crate::color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};

    let style = |pattern: &str, dx: f64, aspect: f64| {
        let xf = Affine::translate((3.0 + dx, 5.0)) * Affine::rotate(0.4);
        let mut conic =
            GradientPaint::new(Gradient::new(GradientKind::Conic, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
        conic.geom = Some(GradientGeom { start: Point::new(2.0 + dx, -8.0), end: Point::new(30.0 + dx, -8.0), aspect, focal: None });
        CharStyle { fill: Paint::Pattern { pattern: pattern.into(), xf }, stroke: Paint::Gradient(Box::new(conic)), ..Default::default() }
    };
    let to = style("Dots", 0.0, 1e-8);
    let snapped = |mut s: CharStyle| {
        s.snap_placed_paints(&to);
        s
    };
    assert_ne!(style("Dots", 1e-9, 1e-8), to);
    assert_eq!(snapped(style("Dots", 1e-9, 1e-8)), to);
    for other in [style("Dots", 1e-3, 1e-8), style("Lines", 1e-3, 1e-8)] {
        assert_eq!(snapped(other.clone()), other);
    }
    let named = style("Lines", 1e-9, 1e-8);
    assert_eq!(snapped(named.clone()).fill, named.fill);
    let mirrored = style("Dots", 0.0, -1e-8);
    assert_eq!(snapped(mirrored.clone()).stroke, mirrored.stroke);
}

/// The extent of a gradient across its vector is compared in points: a tiny change of the aspect of a
/// long radial, conic or diamond gradient moves it by more than rounding. Snapping leaves such a
/// gradient as it is, and an appearance with it does not compare equal.
#[test]
fn snapping_character_paints_compares_gradient_extents_in_points() {
    use crate::color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};

    let style = |kind, (start, end, aspect): (f64, f64, f64)| {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut gradient = GradientPaint::new(Gradient::new(kind, stops));
        gradient.geom = Some(GradientGeom { start: Point::new(start, 0.0), end: Point::new(end, 0.0), aspect, focal: None });
        CharStyle { fill: Paint::Gradient(Box::new(gradient)), ..Default::default() }
    };
    let look = |s: &CharStyle| crate::Appearance::basic(s.fill.clone(), Paint::None, 1.0);
    let check = |kind, was, now, same: bool| {
        let (to, from) = (style(kind, was), style(kind, now));
        assert_ne!(from.fill, to.fill);
        let mut snapped = from.clone();
        snapped.snap_placed_paints(&to);
        let expected = if same { &to } else { &from };
        assert_eq!(snapped.fill, expected.fill, "{kind:?} at {now:?}");
        assert_eq!(look(&from).approx_eq(&look(&to)), same, "appearance with {kind:?} at {now:?}");
    };
    for kind in [GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        check(kind, (0.0, 1e6, 1.0), (0.0, 1e6, 1.0 + 5e-7), false);
        check(kind, (0.0, 1e6, 1.0), (0.0, 1e6, 1.0 + 1e-13), true);
        check(kind, (0.0, 1.0, 1.0), (0.0, 1.0, 1.0 + 5e-7), true);
        // The ends are within 1e-6 pt and the extents across are half a point apart.
        check(kind, (0.0, 1.0, 1e6), (0.0, 1.0 + 5e-7, 1e6), false);
    }
    // A linear gradient has no extent across its vector: only its ends count.
    check(GradientKind::Linear, (0.0, 1.0, 1.0), (0.75e-6, 1.0 - 0.75e-6, 1.0), true);
}

/// A gradient fitted to the type gives each point of the characters the same color after an uneven
/// scale is baked. One that fits the scaled type the same way stays fitted, as all do under an even
/// scale.
#[test]
fn baking_text_scale_keeps_fitted_character_gradients_as_drawn() {
    use crate::appearance::stroke_paint_bounds;
    use crate::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let fitted = |kind, angle| {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        Paint::Gradient(Box::new(GradientPaint { angle, ..GradientPaint::new(Gradient::new(kind, stops)) }))
    };
    let of = |paint: &Paint| match paint {
        Paint::Gradient(g) => (**g).clone(),
        p => panic!("not a gradient: {p:?}"),
    };
    let bounds = Rect::new(0.0, -10.0, 30.0, 6.0);
    // The kind, its angle, and whether the fill still fits the unevenly scaled type.
    let kinds = [
        (GradientKind::Linear, 0.0, true),
        (GradientKind::Linear, 90.0, true),
        (GradientKind::Linear, 30.0, false),
        (GradientKind::Radial, 0.0, false),
        (GradientKind::Conic, 0.0, false),
        (GradientKind::Diamond, 0.0, false),
        (GradientKind::Freeform, 0.0, false),
    ];
    for (sx, sy) in [(2.0, 2.0), (0.5, 3.0)] {
        for (kind, angle, refits) in kinds {
            let style = CharStyle { fill: fitted(kind, angle), stroke: fitted(kind, angle), stroke_width: 2.0, ..Default::default() };
            let mut text = TextObject::point(Point::ZERO, "Type", style);
            text.xf = Affine::translate((40.0, 60.0)) * Affine::rotate(0.3) * Affine::scale_non_uniform(sx, sy);
            text.cached_bounds = Some(bounds);
            let before = text.clone();
            assert_eq!(text.try_scale_text_attributes(), Ok(true));

            let (was, now) = (&before.runs[0].style, &text.runs[0].style);
            let even = sx == sy;
            assert_eq!(of(&now.fill).geom.is_none(), even || refits, "{kind:?} at {angle} degrees, {sx}x{sy}");
            assert_eq!(of(&now.stroke).geom.is_none(), even, "{kind:?} stroke at {angle} degrees, {sx}x{sy}");

            let scaled = Affine::scale_non_uniform(sx, sy).transform_rect_bbox(bounds);
            let to_new = text.xf.inverse() * before.xf;
            let paints = [
                (of(&was.fill), bounds, of(&now.fill), scaled),
                (of(&was.stroke), stroke_paint_bounds(bounds, was.stroke_width), of(&now.stroke), stroke_paint_bounds(scaled, now.stroke_width)),
            ];
            for (was, was_box, now, now_box) in paints {
                if kind == GradientKind::Freeform {
                    let (was, now) = (was.freeform_on(was_box), now.freeform_on(now_box));
                    assert_eq!(was.points.len(), now.points.len());
                    for (p, q) in was.points.iter().zip(&now.points) {
                        assert!((to_new * p.at).distance(q.at) < 1e-9, "{:?} != {:?}", to_new * p.at, q.at);
                    }
                    continue;
                }
                let (was, now) = (was.resolve(was_box), now.resolve(now_box));
                for p in [Point::new(3.0, -8.0), Point::new(17.0, 4.0), Point::new(26.0, -5.0)] {
                    let (a, b) = (was.param_at(kind, p), now.param_at(kind, to_new * p));
                    assert!((a - b).abs() < 1e-9, "{kind:?} at {angle} degrees, {sx}x{sy}: {a} != {b} at {p:?}");
                }
            }
        }
    }
}

/// A freeform fill fitted to wide type gets the same grid of points on type stretched wider, so it
/// stays fitted. Wide type that becomes tall gets another grid, and the points are placed.
#[test]
fn baking_text_scale_places_a_freeform_fill_only_for_another_grid() {
    use crate::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let freeform = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, stops))));
    let bounds = Rect::new(0.0, -9.0, 100.0, 3.0);
    for (sx, sy, stays) in [(3.0, 1.0, true), (0.1, 3.0, false)] {
        let mut text = TextObject::point(Point::ZERO, "Type", CharStyle { fill: freeform.clone(), ..Default::default() });
        text.xf = Affine::scale_non_uniform(sx, sy);
        text.cached_bounds = Some(bounds);
        assert_eq!(text.try_scale_text_attributes(), Ok(true));
        assert_eq!(text.runs[0].style.fill == freeform, stays, "{sx}x{sy}");
    }
}

/// Type that draws nothing keeps its fitted gradients fitted under an uneven scale: empty type, whose
/// box is one line high and has no width, blanks alone, and type of which no line fits its frame.
#[test]
fn baking_text_scale_leaves_gradients_fitted_on_type_that_draws_nothing() {
    use crate::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let fitted = |kind| Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.clone()))));
    let line = Rect::new(0.0, -9.0, 0.0, 3.0);
    let blanks = Rect::new(0.0, -9.0, 8.0, 3.0);
    // The text, its box, its measured ink, and whether its gradients stay fitted.
    let cases = [
        ("", line, None, true),
        ("", line, Some((line, None)), true),
        ("  ", blanks, Some((blanks, None)), true),
        ("Type", Rect::ZERO, Some((Rect::ZERO, None)), true),
        ("Type", blanks, Some((blanks, Some(blanks))), false),
        // Ink measured with another box says nothing about this one.
        ("Type", blanks, Some((line, None)), false),
    ];
    for (text, bounds, ink, stays) in cases {
        for (fill, stroke) in [(GradientKind::Radial, GradientKind::Radial), (GradientKind::Radial, GradientKind::Linear)] {
            let style = CharStyle { fill: fitted(fill), stroke: fitted(stroke), stroke_width: 2.0, ..Default::default() };
            let mut t = TextObject::point(Point::ZERO, text, style.clone());
            t.xf = Affine::scale_non_uniform(3.0, 1.0);
            (t.cached_bounds, t.cached_ink) = (Some(bounds), ink);
            assert_eq!(t.try_scale_text_attributes(), Ok(true));
            let now = &t.runs[0].style;
            assert_eq!((now.fill == style.fill, now.stroke == style.stroke), (stays, stays), "{text:?} in {bounds:?}, {stroke:?} stroke");
        }
    }
}

/// The letters' distance from the frame of area type counts the sides they stand out of, where the
/// document places them, and is 0 for letters inside it, type not laid out and point type.
#[test]
fn letters_past_bounds_measures_the_sides_they_stand_out_of() {
    let mut t = TextObject::point(Point::ZERO, "Type", CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)) };
    assert_eq!(t.letters_past_bounds(), 0.0, "not laid out");
    let mut past = |ink: Rect, xf: Affine| {
        (t.cached_bounds, t.cached_ink, t.xf) = (Some(ink), Some((ink, Some(ink))), xf);
        t.letters_past_bounds()
    };
    assert_eq!(past(Rect::new(10.0, 10.0, 90.0, 50.0), Affine::IDENTITY), 0.0, "inside");
    assert_eq!(past(Rect::new(10.0, -8.0, 90.0, 50.0), Affine::IDENTITY), 8.0, "above");
    assert_eq!(past(Rect::new(10.0, 10.0, 103.0, 64.0), Affine::translate((5.0, 5.0)) * Affine::scale(2.0)), 10.0, "past a corner, scaled");
    t.kind = TextKind::Point;
    assert_eq!(t.letters_past_bounds(), 0.0, "point type");

    // A 10 pt mitered stroke with the miter limit 10 can paint 50 pt past letters 10 pt inside the frame.
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)) };
    let ink = Rect::new(10.0, 10.0, 90.0, 50.0);
    (t.cached_bounds, t.cached_ink, t.xf) = (Some(ink), Some((ink, Some(ink))), Affine::IDENTITY);
    let style = &mut t.runs[0].style;
    (style.stroke, style.stroke_width, style.stroke_miter_limit) = (Paint::solid(Color::BLACK), 10.0, 10.0);
    assert!((t.letters_past_bounds() - 40.0 * std::f64::consts::SQRT_2).abs() < 1e-9, "the miter spikes of the strokes");
}

/// Type that is joined to other type keeps its fitted gradients fitted.
#[test]
fn baking_text_scale_to_join_leaves_gradients_fitted() {
    use crate::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let radial = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Radial, stops))));
    let style = CharStyle { fill: radial.clone(), stroke: radial.clone(), stroke_width: 2.0, ..Default::default() };
    let mut text = TextObject::point(Point::ZERO, "Type", style);
    text.xf = Affine::scale_non_uniform(3.0, 1.0);
    assert_eq!(text.try_scale_text_attributes_to_join(), Ok(true));
    assert_eq!((&text.runs[0].style.fill, &text.runs[0].style.stroke), (&radial, &radial));
}

#[test]
fn live_art_outset_includes_character_fill_contours() {
    use crate::color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use crate::{Node, NodeId, NodeKind, RepeatSpec};
    use std::sync::Arc;

    let mut style = CharStyle::default();
    let plain = TextObject::point(Point::ZERO, "Type", style.clone());
    let repeat = |text| {
        let art = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::grid(vec![art], 10.0, 10.0)))
    };
    let plain = repeat(plain);
    assert_eq!(plain.visual_bounds(), plain.geometric_bounds());
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    style.fill = Paint::Gradient(Box::new(GradientPaint {
        contour: Some(ContourGradient { distance: 8.0, direction: ContourDirection::Outward, ..Default::default() }),
        ..GradientPaint::new(gradient)
    }));
    let contour = repeat(TextObject::point(Point::ZERO, "Type", style));
    assert_eq!(contour.geometric_bounds(), plain.geometric_bounds());
    let (visual, geometric) = (contour.visual_bounds().unwrap(), contour.geometric_bounds().unwrap());
    assert!(visual.x0 < geometric.x0 && visual.x1 > geometric.x1);
    assert!(visual.y0 < geometric.y0 && visual.y1 > geometric.y1);
}
