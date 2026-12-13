use super::*;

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
    d.char_styles.push(TextStyleDef { name: "Spaced".into(), attrs: attrs.as_object().cloned().unwrap_or_default() });
    d.keep_type_values_in_range();
    assert_eq!((d.char_styles[0].attrs["akiLeft"].as_f64(), d.char_styles[0].attrs["akiRight"].as_f64()), (Some(MAX_AKI), Some(0.0)));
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
    d.char_styles.push(TextStyleDef { name: "Moved".into(), attrs: attrs.as_object().cloned().unwrap_or_default() });
    d.keep_type_values_in_range();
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
        d.char_styles.push(TextStyleDef { name: format!("Tight {tsume}"), attrs: attrs.as_object().cloned().unwrap_or_default() });
    }
    d.keep_type_values_in_range();
    assert_eq!((d.char_styles[0].attrs["tsume"].as_f64(), d.char_styles[1].attrs["tsume"].as_f64()), (Some(MAX_TSUME), Some(0.0)));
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
    d.insert(Some(l), 9, above).unwrap();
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
    wrap_source_objects(&d, |n, objects| found.push((n.id, objects.iter().map(|o| o.id).collect::<Vec<_>>())));
    let mut expected = vec![];
    wrap_sources(&d, |n, objects, _| expected.push((n.id, objects.iter().map(|o| o.id).collect::<Vec<_>>())));
    assert_eq!(found, expected);
    wrap::SHAPES_COPIED.with(|c| c.set(0));
    wrap_source_objects(&d, |_, _| {});
    assert_eq!(wrap::SHAPES_COPIED.with(|c| c.get()), 0, "no wrap shape is copied");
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
fn area_resize_transform_is_conjugated_through_the_text_transform() {
    use crate::LiveShape;
    let mut t = area_type();
    let live = LiveShape::Path {
        base: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 20.0)),
        radii: vec![8.0; 4],
        kinds: vec![Default::default(); 4],
        radii_relative: false,
    };
    t.frame_corners = Some(Box::new(live.clone()));
    if let TextKind::Area { frame } = &mut t.kind {
        *frame = live.to_path();
    }
    let local = Affine::scale_non_uniform(1.0, 0.5);
    let doc = t.xf * local * t.xf.inverse();
    assert!(t.transform_area(doc));
    let TextKind::Area { frame } = &t.kind else { panic!("area fixture") };
    let b = frame.bounds().unwrap();
    assert!((b.y0 - 0.0).abs() < 1e-8 && (b.y1 - 10.0).abs() < 1e-8, "{b:?}");
    assert_eq!(t.area_frame().unwrap().bounds().unwrap().width(), 120.0);
    let crate::LiveShape::Path { base, .. } = t.frame_corners.as_deref().unwrap() else { panic!("path live shape") };
    assert_eq!(base.bounds().unwrap().y0, 0.0);
    assert_eq!(base.bounds().unwrap().y1, 10.0);
}

#[test]
fn area_local_resize_does_not_require_an_invertible_text_transform() {
    let mut t = area_type();
    t.xf = Affine::scale_non_uniform(1e-13, 1.0);
    let height = match &t.kind {
        TextKind::Area { frame } => frame.bounds().unwrap().height(),
        _ => panic!("area fixture"),
    };
    assert!(t.transform_area_local(Affine::scale_non_uniform(1.0, 2.0)));
    let TextKind::Area { frame } = &t.kind else { panic!("area fixture") };
    assert!((frame.bounds().unwrap().height() - height * 2.0).abs() < 1e-8);
}

#[test]
fn area_resize_updates_dormant_live_corner_base() {
    use crate::LiveShape;
    let mut t = area_type();
    let live = LiveShape::Path {
        base: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 20.0)),
        radii: vec![0.0; 4],
        kinds: vec![craft_geom::shapes::CornerKind::Chamfer; 4],
        radii_relative: false,
    };
    t.frame_corners = Some(Box::new(live.clone()));
    if let TextKind::Area { frame } = &mut t.kind {
        *frame = live.to_path();
    }
    assert!(t.transform_area(Affine::scale_non_uniform(2.0, 1.0)));
    let LiveShape::Path { base, .. } = t.frame_corners.as_deref().unwrap() else { panic!("path live shape") };
    assert_eq!(base.bounds().unwrap().width(), 120.0);
    assert_eq!(t.area_frame().unwrap().bounds().unwrap().width(), 240.0);
}

#[test]
fn an_exact_document_space_anchor_path_no_op_keeps_live_corners() {
    use crate::LiveShape;
    let mut t = area_type();
    let live = LiveShape::Path {
        base: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 20.0)),
        radii: vec![8.0; 4],
        kinds: vec![Default::default(); 4],
        radii_relative: false,
    };
    t.frame_corners = Some(Box::new(live.clone()));
    if let TextKind::Area { frame } = &mut t.kind {
        *frame = live.to_path();
    }
    let before = t.clone();
    let document_path = t.area_frame().unwrap();
    assert!(t.set_anchor_path(&document_path));
    assert_eq!(t.frame_corners, before.frame_corners);
    assert_eq!(t.area_frame(), Some(document_path));
}

#[test]
fn an_area_anchor_path_edit_keeps_the_requested_contour_closure() {
    use crate::LiveShape;
    let base = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(
        &[Point::new(40.0, 40.0), Point::new(140.0, 40.0), Point::new(140.0, 140.0)],
        false,
    )]);
    let live = LiveShape::Path { base: base.clone(), radii: vec![0.0, 8.0, 0.0], kinds: vec![Default::default(); 3], radii_relative: false };
    let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
    t.kind = TextKind::Area { frame: live.to_path() };
    t.frame_corners = Some(Box::new(live));
    let mut closed = t.area_frame().unwrap();
    closed.subpaths[0].closed = true;

    assert!(t.set_anchor_path(&closed));
    assert!(t.area_frame().unwrap().subpaths[0].closed);
    let Some(LiveShape::Path { base, radii, .. }) = t.frame_corners.as_deref() else { panic!("live area outline") };
    assert!(base.subpaths[0].closed);
    assert_eq!(radii[1], 8.0);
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

#[test]
fn independent_rounded_handle_edits_keep_both_drawn_endpoints() {
    for corner in 0..4 {
        for endpoint in 0..2 {
            for out in [false, true] {
                let shape = crate::LiveShape::Path {
                    base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
                    radii: (0..4).map(|i| if i == corner { 20.0 } else { 0.0 }).collect(),
                    kinds: vec![Default::default(); 4],
                    radii_relative: false,
                };
                let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
                t.kind = TextKind::Area { frame: shape.to_path() };
                t.frame_corners = Some(Box::new(shape));
                let before = t.area_frame().unwrap();
                let lc = crate::LiveCorners::new(&before, t.frame_corners.as_deref()).unwrap();
                let refs: Vec<_> = lc.sources()[0].iter().enumerate().filter_map(|(ai, k)| (*k == corner).then_some(ai)).collect();
                assert_eq!(refs.len(), 2);
                let ai = refs[endpoint];
                let anchor = before.subpaths[0].anchors[ai];
                let target = if out { anchor.h_out } else { anchor.h_in } + craft_geom::Vec2::new(3.0, 7.0);
                assert!(t.set_area_handle((0, ai), out, target, None, true, false));
                let after = t.area_frame().unwrap();
                assert_eq!(after.anchor_count(), before.anchor_count());
                for (old_ai, old) in before.subpaths[0].anchors.iter().enumerate() {
                    let actual = after.anchors().find(|(_, _, a)| a.p.distance(old.p) < 1e-6).unwrap().2;
                    let mut expected = *old;
                    if old_ai == ai {
                        expected.set_handle(out, target, true);
                    }
                    assert!(actual.h_in.distance(expected.h_in) < 1e-6 && actual.h_out.distance(expected.h_out) < 1e-6);
                }
            }
        }
    }
}

#[test]
fn independent_rounded_arc_handle_preserves_the_adjacent_curved_side_handle() {
    let mut base = craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0));
    base.subpaths[0].anchors[1].h_out = Point::new(230.0, 65.0);
    base.subpaths[0].anchors[2].h_in = Point::new(170.0, 115.0);
    let shape = crate::LiveShape::Path { base, radii: vec![0.0, 20.0, 20.0, 0.0], kinds: vec![Default::default(); 4], radii_relative: false };
    let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
    t.kind = TextKind::Area { frame: shape.to_path() };
    t.frame_corners = Some(Box::new(shape));

    let before = t.area_frame().unwrap();
    let live = crate::LiveCorners::new(&before, t.frame_corners.as_deref()).unwrap();
    let corner_one: Vec<_> = live.sources()[0].iter().enumerate().filter_map(|(ai, source)| (*source == 1).then_some(ai)).collect();
    assert_eq!(corner_one.len(), 2);
    let edited_arc_endpoint = corner_one[0];
    let adjacent_side_endpoint = corner_one[1];
    let target = before.subpaths[0].anchors[edited_arc_endpoint].h_out + craft_geom::Vec2::new(3.0, 7.0);
    let adjacent_side_handle = before.subpaths[0].anchors[adjacent_side_endpoint].h_out;

    assert!(t.set_area_handle((0, edited_arc_endpoint), true, target, None, true, false));

    let after = t.area_frame().unwrap();
    let adjacent = after
        .anchors()
        .find(|(_, _, anchor)| anchor.p.distance(before.subpaths[0].anchors[adjacent_side_endpoint].p) < 1e-6)
        .expect("the unedited side endpoint remains in the frame")
        .2;
    assert!(adjacent.h_out.distance(adjacent_side_handle) < 1e-6, "the corner-2-trimmed side handle is not trimmed twice");
    let after_live = crate::LiveCorners::new(&after, t.frame_corners.as_deref()).unwrap();
    assert!(
        (0..after_live.base.anchor_count()).any(|i| after_live.radius(i) == 20.0),
        "the neighboring rounded corner stays live after corner one is materialized"
    );
}

#[test]
fn inconsistent_area_corner_mapping_rejects_edits_atomically() {
    for count in [0, 3, 5] {
        let mut base = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0));
        base.subpaths[0].anchors = (0..count).map(|i| craft_geom::Anchor::corner(Point::new(i as f64, 0.0))).collect();
        let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) };
        t.frame_corners = Some(Box::new(crate::LiveShape::Path { base, radii: vec![0.0; count], kinds: vec![], radii_relative: false }));
        let original = t.clone();
        let mut replacement = t.area_frame().unwrap();
        replacement.subpaths[0].anchors[3].p.x += 1.0;
        assert!(!t.set_anchor_path(&replacement));
        assert_eq!(t, original);
    }
}

#[test]
fn retracting_a_cut_endpoint_preserves_both_endpoints() {
    for corner in 0..4 {
        let shape = crate::LiveShape::Path {
            base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
            radii: (0..4).map(|i| if i == corner { 20.0 } else { 0.0 }).collect(),
            kinds: vec![],
            radii_relative: false,
        };
        let mut original = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        original.kind = TextKind::Area { frame: shape.to_path() };
        original.frame_corners = Some(Box::new(shape));
        let frame = original.area_frame().unwrap();
        let lc = crate::LiveCorners::new(&frame, original.frame_corners.as_deref()).unwrap();
        for (ai, source) in lc.sources()[0].iter().enumerate().filter(|(_, k)| **k == corner) {
            assert_eq!(*source, corner);
            let mut expected = frame.clone();
            expected.subpaths[0].anchors[ai].retract();
            let mut t = original.clone();
            assert!(t.set_anchor_path(&expected));
            let actual = t.area_frame().unwrap();
            assert_eq!(actual.anchor_count(), frame.anchor_count());
            for (i, anchor) in expected.subpaths[0].anchors.iter().enumerate() {
                let drawn = actual.subpaths[0].anchors[i];
                assert!(drawn.p.distance(anchor.p) < 1e-6 && drawn.h_in.distance(anchor.h_in) < 1e-6 && drawn.h_out.distance(anchor.h_out) < 1e-6);
            }
        }
    }
}

#[test]
fn translated_area_anchor_keeps_a_handle_target_at_its_old_coordinates() {
    let shape = crate::LiveShape::Path {
        base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
        radii: vec![0.0, 0.0, 20.0, 0.0],
        kinds: vec![],
        radii_relative: false,
    };
    for out in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        t.kind = TextKind::Area { frame: shape.to_path() };
        t.frame_corners = Some(Box::new(shape.clone()));
        let before = t.area_frame().unwrap().subpaths[0].anchors[0];
        let at = before.p + craft_geom::Vec2::new(5.0, 0.0);
        assert!(t.set_area_handle((0, 0), out, before.p, Some(at), true, false));
        let after = t.area_frame().unwrap().subpaths[0].anchors[0];
        assert!(after.p.distance(at) < 1e-6);
        assert!((if out { after.h_out } else { after.h_in }).distance(before.p) < 1e-6);
    }
}

#[test]
fn rounded_area_segment_edits_keep_both_endpoints_and_other_live_corners() {
    let shape = crate::LiveShape::Path {
        base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
        radii: vec![0.0, 20.0, 12.0, 0.0],
        kinds: vec![Default::default(); 4],
        radii_relative: false,
    };
    let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
    t.kind = TextKind::Area { frame: shape.to_path() };
    t.frame_corners = Some(Box::new(shape));
    let mut expected = t.area_frame().unwrap();
    assert!(expected.subpaths[0].bend_segment(1, 0.5, craft_geom::Vec2::new(3.0, 7.0)));
    let ends = [expected.subpaths[0].anchors[1], expected.subpaths[0].anchors[2]];
    let original_sources = crate::LiveCorners::new(&t.area_frame().unwrap(), t.frame_corners.as_deref()).unwrap().sources().to_vec();
    let mut mapping = None;
    assert!(t.set_anchor_path_with_mapping(&expected, &mut mapping));
    assert_eq!(mapping, Some(original_sources), "materialized endpoints retain their original corner identities");
    let actual = t.area_frame().unwrap();
    for end in ends {
        assert!(
            actual.anchors().any(|(_, _, a)| a.p.distance(end.p) < 1e-6 && a.h_in.distance(end.h_in) < 1e-6 && a.h_out.distance(end.h_out) < 1e-6),
            "both edited endpoints and their handles survive"
        );
    }
    let live = crate::LiveCorners::new(&actual, t.frame_corners.as_deref()).unwrap();
    assert!((0..live.base.anchor_count()).any(|i| live.radius(i) == 12.0), "unaffected corners remain live");
}

#[test]
fn symmetric_area_handle_edits_preserve_both_targets_or_fail_atomically() {
    for radii in [vec![20.0; 4], vec![0.0, 20.0, 0.0, 0.0]] {
        let shape = crate::LiveShape::Path {
            base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
            radii: radii.clone(),
            kinds: vec![Default::default(); 4],
            radii_relative: false,
        };
        let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        t.kind = TextKind::Area { frame: shape.to_path() };
        t.frame_corners = Some(Box::new(shape));
        let before = t.clone();
        let a = t.area_frame().unwrap().subpaths[0].anchors[2];
        let target = a.h_in + craft_geom::Vec2::new(3.0, 7.0);
        let success = t.set_area_handle((0, 2), false, target, None, false, true);
        if radii.iter().filter(|r| **r > 0.0).count() == 1 {
            assert!(success, "a symmetric edit with sharp neighbors must succeed");
        }
        if success {
            let path = t.area_frame().unwrap();
            let actual = path.anchors().find(|(_, _, b)| b.p.distance(a.p) < 1e-6).unwrap().2;
            assert!(actual.h_in.distance(target) < 1e-6);
            assert!(actual.h_out.distance(a.p - (target - a.p)) < 1e-6);
        } else {
            assert_eq!(t, before, "a rejected edit is atomic");
        }
    }
}

#[test]
fn editing_multiple_cuts_including_the_contour_start_keeps_all_endpoints() {
    for relative in [false, true] {
        let live = crate::LiveShape::Path {
            base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
            radii: vec![if relative { 0.2 } else { 20.0 }; 4],
            kinds: vec![],
            radii_relative: relative,
        };
        let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        t.kind = TextKind::Area { frame: live.to_path() };
        t.frame_corners = Some(Box::new(live));
        let mut expected = t.area_frame().unwrap();
        let sources = crate::LiveCorners::new(&expected, t.frame_corners.as_deref()).unwrap().sources().to_vec();
        assert_eq!(sources, [vec![0, 1, 1, 2, 2, 3, 3, 0]], "only the first source wraps the contour start");
        for ai in [0, 2, 3] {
            expected.subpaths[0].anchors[ai].h_out += craft_geom::Vec2::new(3.0, 7.0);
        }
        let mut mapping = None;
        assert!(t.set_anchor_path_with_mapping(&expected, &mut mapping));
        assert_eq!(mapping.as_ref(), Some(&sources));
        let actual = t.area_frame().unwrap();
        assert_eq!(actual.anchor_count(), expected.anchor_count());
        for (ai, ((_, _, a), (_, _, b))) in actual.anchors().zip(expected.anchors()).enumerate() {
            // A still-live relative corner refits against the newly materialized neighbors.
            // Every endpoint of the three materialized cuts must retain its exact geometry.
            if sources[0][ai] != 3 {
                assert!(
                    a.p.distance(b.p) < 1e-6 && a.h_in.distance(b.h_in) < 1e-6 && a.h_out.distance(b.h_out) < 1e-6,
                    "relative={relative}, anchor={ai}: {a:?} != {b:?}"
                );
            }
        }
        let lc = crate::LiveCorners::new(&actual, t.frame_corners.as_deref()).unwrap();
        assert!((0..lc.base.anchor_count()).any(|k| lc.radius(k) == if relative { 0.2 } else { 20.0 }), "the unedited cut keeps its stored radius");
    }
}

#[test]
fn baking_the_last_live_cut_discards_only_default_empty_metadata() {
    for dormant in [false, true] {
        let mut kinds = vec![craft_geom::shapes::CornerKind::Round; 4];
        if dormant {
            kinds[2] = craft_geom::shapes::CornerKind::Chamfer;
        }
        let live = crate::LiveShape::Path {
            base: craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 200.0, 140.0)),
            radii: vec![20.0, 0.0, 0.0, 0.0],
            kinds,
            radii_relative: false,
        };
        let mut t = TextObject::point(Point::ZERO, "Text", CharStyle::default());
        t.kind = TextKind::Area { frame: live.to_path() };
        t.frame_corners = Some(Box::new(live));
        let mut expected = t.area_frame().unwrap();
        expected.subpaths[0].anchors[0].h_out += craft_geom::Vec2::new(3.0, 7.0);
        assert!(t.set_anchor_path(&expected));
        assert_eq!(t.frame_corners.is_some(), dormant);
        let actual = t.area_frame().unwrap();
        assert_eq!(actual.subpaths.len(), 1);
        assert_eq!(actual.subpaths[0].anchors.len(), 5);
        assert!(actual.anchors().zip(expected.anchors()).all(|((_, _, a), (_, _, b))| a.p.distance(b.p) < 1e-6));
        assert_eq!(serde_json::from_str::<TextObject>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
        t.xf *= Affine::scale_non_uniform(2.0, 1.0);
        let original_frame = t.area_frame().unwrap();
        assert_eq!(t.scale_text_attributes(), !dormant, "only meaningful live corners prevent a nonuniform attribute bake");
        let frame = t.area_frame().unwrap();
        assert_eq!(frame.subpaths.len(), 1);
        assert_eq!(frame.subpaths[0].anchors.len(), 5);
        assert!(frame.anchors().zip(original_frame.anchors()).all(|((_, _, a), (_, _, b))| a.p.distance(b.p) < 1e-6));
    }
}

#[test]
fn baking_area_text_scale_preserves_a_stretched_live_rectangle_contour() {
    let live = crate::LiveShape::Rectangle {
        w: 160.0,
        h: 100.0,
        radii: [18.0; 4],
        kinds: [craft_geom::shapes::CornerKind::Round; 4],
        radii_relative: false,
        xf: Affine::scale_non_uniform(2.0, 1.0),
    };
    let mut t = TextObject::point(Point::ZERO, "Frame", CharStyle::default());
    t.kind = TextKind::Area { frame: live.to_path() };
    t.frame_corners = Some(Box::new(live));
    t.xf = Affine::scale(2.0);
    let before = t.area_frame().unwrap();
    assert!(t.scale_text_attributes());
    let after = t.area_frame().unwrap();
    assert_eq!(before.subpaths.len(), after.subpaths.len());
    assert!(
        before
            .anchors()
            .zip(after.anchors())
            .all(|((_, _, a), (_, _, b))| { a.p.distance(b.p) < 1e-7 && a.h_in.distance(b.h_in) < 1e-7 && a.h_out.distance(b.h_out) < 1e-7 })
    );
}

#[test]
fn translating_stretched_frame_keeps_its_cut_geometry() {
    let live = crate::LiveShape::Rectangle {
        w: 160.0,
        h: 100.0,
        radii: [18.0; 4],
        kinds: [craft_geom::shapes::CornerKind::Round; 4],
        radii_relative: false,
        xf: Affine::scale_non_uniform(2.0, 1.0),
    };
    let mut text = TextObject::point(Point::ZERO, "Frame", CharStyle::default());
    text.kind = TextKind::Area { frame: live.to_path() };
    text.frame_corners = Some(Box::new(live));
    let offset = Affine::translate((40.0, 25.0));
    let expected = text.area_frame().unwrap().transformed(offset);
    assert!(text.transform_area(offset));
    let actual = text.area_frame().unwrap();
    assert!(!expected.is_empty());
    assert_eq!(expected.anchor_count(), actual.anchor_count());
    for ((_, _, a), (_, _, b)) in expected.anchors().zip(actual.anchors()) {
        assert!(a.p.distance(b.p) < 1e-7 && a.h_in.distance(b.h_in) < 1e-7 && a.h_out.distance(b.h_out) < 1e-7);
    }
}

#[test]
fn closing_a_frame_rebases_only_newly_cuttable_relative_corners() {
    let mut base = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 100.0));
    base.subpaths[0].closed = false;
    let mut live = crate::LiveShape::Path { base, radii: vec![10.0, 0.0, 15.0, 0.0], kinds: vec![], radii_relative: false };
    crate::corners::convert_radii_relative(&mut live, true);
    let old_fraction = match &live {
        crate::LiveShape::Path { radii, .. } => radii[2],
        _ => panic!("expected path"),
    };
    let mut text = TextObject::point(Point::ZERO, "Frame", CharStyle::default());
    text.kind = TextKind::Area { frame: live.to_path() };
    text.frame_corners = Some(Box::new(live));
    text.close_area_frame();
    let live = text.frame_corners.as_deref().unwrap();
    let crate::LiveShape::Path { base, radii, .. } = live else { panic!("expected path") };
    let resolved = crate::resolve_stored_radii(base, radii, true);
    assert!((resolved[0] - 10.0).abs() < 1e-7);
    assert_eq!(radii[2], old_fraction);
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
