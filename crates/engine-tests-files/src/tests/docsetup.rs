//! File → Document Setup (`document.setup`): validation, one undo step, round-trips, and the
//! options other commands read (typographer's quotes, superscript/subscript, SVG text export).

use serde_json::{Value, json};
use vectorcraft_doc::{CharPosition, DocSetup, ExportText, GridSize, NodeId, NodeKind, ScriptMetrics, TextObject, TextStyleDef, Unit};
use vectorcraft_tools::{PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn setup(s: &Session) -> &DocSetup {
    &s.doc().unwrap().doc.setup
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

fn create_text(s: &mut Session, t: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": t, "size": 20})).unwrap()["id"].as_u64().unwrap())
}

/// Click with the Type tool at (x, y) and type `keys` one at a time on the keyboard; returns the
/// new text object.
fn type_at(s: &mut Session, x: f64, y: f64, keys: &[&str]) -> NodeId {
    enter_at(s, x, y, keys, true)
}

/// Click with the Type tool at (x, y) and enter `texts` one at a time, typed on the keyboard
/// ([`Session::tool_typed_text`]) or inserted as the Glyphs panel and pastes do
/// ([`Session::tool_text`]); returns the new text object.
fn enter_at(s: &mut Session, x: f64, y: f64, texts: &[&str], keyboard: bool) -> NodeId {
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    for t in texts {
        if keyboard {
            s.tool_typed_text(t, v).unwrap();
        } else {
            s.tool_text(t, v).unwrap();
        }
    }
    s.tool_key(ToolKey::Escape, Default::default(), v).unwrap();
    id
}

#[test]
fn query_reports_the_defaults_and_accepts_them_back() {
    let mut s = session();
    let q = s.execute("document.setup", &json!({})).unwrap();
    assert_eq!(q["units"], "Points");
    assert_eq!(q["bleed"], json!([0.0, 0.0, 0.0, 0.0]));
    assert_eq!(q["gridColors"], json!(["#ffffff", "#cccccc"]));
    assert_eq!(q["gridColorsName"], "Light");
    assert_eq!(q["flattenerPreset"], "Medium Resolution");
    assert_eq!(q["backgroundContents"], "transparent");
    assert_eq!(q["quotes"], json!({"double": "“”", "single": "‘’"}));
    assert_eq!(q["typographersQuotes"], true);
    assert_eq!(q["superscript"], json!({"size": 58.3, "position": 33.3}));
    // Feeding the report back changes nothing (and records no undo step).
    assert_eq!(s.execute("document.setup", &q).unwrap(), q);
    assert!(s.doc().unwrap().history.undo.is_empty());
    assert_eq!(*setup(&s), DocSetup::default());
}

#[test]
fn many_settings_are_one_undo_step() {
    let mut s = session();
    let before = s.doc().unwrap().doc.clone();
    let r = s
        .execute(
            "document.setup",
            &json!({
                "units": "Millimeters", "bleed": {"top": 9, "right": 4.5}, "gridSize": "large", "gridColors": "Blue",
                "simulatePaper": true, "flattenerPreset": "high", "discardWhiteOverprint": false,
                "outlineImages": true, "highlightSubstitutedGlyphs": true, "exportText": "appearance",
                "superscript": {"size": 60}, "subscript": {"position": 20}, "smallCapsSize": 75,
            }),
        )
        .unwrap();
    assert_eq!(r["gridColorsName"], "Blue");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.units, Unit::Millimeters);
    let st = &d.setup;
    assert_eq!(st.bleed, [9.0, 0.0, 0.0, 4.5]);
    assert_eq!((st.grid_size, st.simulate_paper, st.outline_images, st.highlight_substituted_glyphs), (GridSize::Large, true, true, true));
    assert_eq!((st.flattener(), st.discard_white_overprint, st.export_text), ("High Resolution", false, ExportText::Appearance));
    assert_eq!((st.superscript, st.subscript), (ScriptMetrics { size: 60.0, position: 33.3 }, ScriptMetrics { size: 58.3, position: 20.0 }));
    assert_eq!(st.small_caps_size, 75.0);
    let undo: Vec<&str> = s.doc().unwrap().history.undo.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(undo, ["Document Setup"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before);
}

#[test]
fn bad_values_are_rejected_and_change_nothing() {
    let mut s = session();
    for p in [
        json!({"bleed": 73}),
        json!({"bleed": [1, 2, 3]}),
        json!({"bleed": {"middle": 2}}),
        json!({"bleed": -1}),
        json!({"gridSize": "huge"}),
        json!({"gridColors": ["#ffffff"]}),
        json!({"gridColors": "Plaid"}),
        json!({"language": "Klingon"}),
        json!({"quotes": {"double": "“"}}),
        json!({"quotes": {"triple": "“”"}}),
        json!({"superscript": {"size": 0}}),
        json!({"exportText": "pdf"}),
        json!({"flattenerPreset": "Ultra"}),
        json!({"backgroundContents": "grey"}),
        json!({"simulatePaper": "yes"}),
        json!({"dontFillOpenPaths": "yes"}),
        json!({"dontFillOpenPaths": 1}),
        json!({"dontFillOpenPaths": null}),
        json!({"units": "furlongs"}),
        json!({"bleed": 9, "nonsense": true}),
        json!([1, 2]),
    ] {
        assert!(s.execute("document.setup", &p).is_err(), "{p}");
    }
    assert_eq!(*setup(&s), DocSetup::default());
    assert!(s.doc().unwrap().history.undo.is_empty());
}

#[test]
fn set_units_is_an_alias() {
    let mut s = session();
    s.execute("document.setUnits", &json!({"units": "inches"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Inches);
    assert_eq!(s.execute("document.setup", &json!({})).unwrap()["units"], "Inches");
    assert!(s.execute("document.setUnits", &json!({"units": "parsecs"})).is_err());
}

/// Switch Units (Cmd+Alt+Shift+U) steps the document's units through every unit in the order a
/// right-click on a ruler lists them, Feet going back to Points, one undo step each.
#[test]
fn switch_units_steps_through_the_units_and_wraps() {
    let spec = command_specs().iter().find(|c| c.id == "document.switchUnits").expect("registered");
    assert_eq!((spec.label, spec.shortcut), ("Switch Units", Some("Cmd+Alt+Shift+U")));
    assert!(Session::new().execute("document.switchUnits", &json!({})).is_err(), "no document");
    let mut s = session();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Points);
    let order = ["Picas", "Inches", "Millimeters", "Centimeters", "Pixels", "Feet & Inches", "Meters", "Yards", "Feet", "Points"];
    for (i, label) in order.iter().enumerate() {
        assert_eq!(s.execute("document.switchUnits", &json!({})).unwrap(), json!({"units": label}));
        assert_eq!(s.doc().unwrap().doc.units.label(), *label);
        assert_eq!(s.doc().unwrap().history.undo.len(), i + 1, "one undo step each");
    }
    s.execute("document.setUnits", &json!({"units": "Feet"})).unwrap();
    s.execute("document.switchUnits", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Points, "after Feet comes Points");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Feet);
}

#[test]
fn language_picks_its_quotes_unless_quotes_are_given() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "german"})).unwrap();
    assert_eq!(setup(&s).language, "German");
    assert_eq!(setup(&s).quotes.double, ['„', '“']);
    s.execute("document.setup", &json!({"language": "French", "quotes": {"double": ["“", "”"]}})).unwrap();
    assert_eq!((setup(&s).quotes.double, setup(&s).quotes.single), (['“', '”'], ['‹', '›']));
}

/// Sanskrit, Nepali, Assamese, Konkani and Sindhi (#4943): each is a document language, new type
/// takes its tag, and each can be set on a text by name or tag.
#[test]
fn the_further_indian_languages_are_document_and_text_languages() {
    let mut s = session();
    let id = create_text(&mut s, "a");
    for (name, tag) in [("Sanskrit", "sa"), ("Nepali", "ne"), ("Assamese", "as"), ("Konkani", "kok"), ("Sindhi", "sd")] {
        s.execute("document.setup", &json!({"language": name.to_lowercase()})).unwrap();
        assert_eq!((setup(&s).language.as_str(), setup(&s).quotes.double), (name, ['“', '”']));
        let new = create_text(&mut s, "b");
        assert_eq!(text(&s, new).runs[0].style.language.as_deref(), Some(tag), "new type in {name}");
        s.execute("document.setup", &json!({"language": "English: USA"})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("text.setFormat", &json!({"language": name})).unwrap();
        assert_eq!(text(&s, id).runs[0].style.language.as_deref(), Some(tag), "{name} by name");
        s.execute("text.setFormat", &json!({"language": "English: USA"})).unwrap();
        s.execute("text.setFormat", &json!({"language": tag.to_uppercase()})).unwrap();
        assert_eq!(text(&s, id).runs[0].style.language.as_deref(), Some(tag), "{name} by tag");
    }
}

/// Icelandic, Estonian, Latvian, Lithuanian, Slovak, Slovenian, Hungarian, Romanian, Greek and
/// Ukrainian, and Canadian English and French, Brazilian Portuguese and Nynorsk: each is a document
/// language that types its own quotes, new type takes its tag, each can be set on a text by name or
/// tag, and a saved document keeps both.
#[test]
fn the_further_european_languages_are_document_and_text_languages() {
    let mut s = session();
    let id = create_text(&mut s, "a");
    for (name, tag, quoted) in [
        ("English: Canadian", "en-CA", "“a ‘b’”"),
        ("French: Canadian", "fr-CA", "«a “b”»"),
        ("Portuguese: Brazilian", "pt-BR", "“a ‘b’”"),
        ("Norwegian: Nynorsk", "nn", "«a ‘b’»"),
        ("Icelandic", "is", "„a ‚b‘“"),
        ("Estonian", "et", "„a ‚b‘“"),
        ("Latvian", "lv", "“a ‘b’”"),
        ("Lithuanian", "lt", "„a „b““"),
        ("Slovak", "sk", "„a ‚b‘“"),
        ("Slovenian", "sl", "„a ‚b‘“"),
        ("Hungarian", "hu", "„a »b«”"),
        ("Romanian", "ro", "„a «b»”"),
        ("Greek", "el", "«a “b”»"),
        ("Ukrainian", "uk", "«a „b“»"),
    ] {
        s.execute("document.setup", &json!({"language": name.to_lowercase()})).unwrap();
        assert_eq!(setup(&s).language, name);
        let typed = type_at(&mut s, 50.0, 50.0, &["\"", "a", " ", "'", "b", "'", "\""]);
        assert_eq!(text(&s, typed).plain_text(), quoted, "typed in {name}");
        assert_eq!(text(&s, typed).runs[0].style.language.as_deref(), Some(tag), "new type in {name}");
        let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
        let back = vectorcraft_format::load(&saved).unwrap();
        assert_eq!((back.setup.language.as_str(), &back.setup.quotes), (name, &setup(&s).quotes), "{name} saved");
        let NodeKind::Text(reopened) = &back.node(typed).unwrap().kind else { panic!("{name}: no text") };
        assert_eq!(reopened.runs[0].style.language.as_deref(), Some(tag), "{name} text saved");
        s.execute("select.set", &json!({"ids": [typed.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        s.execute("document.setup", &json!({"language": "English: USA"})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("text.setFormat", &json!({"language": name})).unwrap();
        assert_eq!(text(&s, id).runs[0].style.language.as_deref(), Some(tag), "{name} by name");
        s.execute("text.setFormat", &json!({"language": "English: USA"})).unwrap();
        s.execute("text.setFormat", &json!({"language": tag.to_uppercase()})).unwrap();
        assert_eq!(text(&s, id).runs[0].style.language.as_deref(), Some(tag), "{name} by tag");
    }
}

/// Maithili, Bhojpuri and Kashmiri in either script are document languages, and a text set to one by
/// name or tag breaks its Devanagari words between syllables. Kashmiri in Arabic letters does not.
#[test]
fn maithili_bhojpuri_and_kashmiri_can_be_set_and_hyphenate() {
    let mut s = session();
    let open = vectorcraft_doc::HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    for (name, tag, word, points) in [
        ("Maithili", "mai", "मैथिली", vec![2, 4]),
        ("Bhojpuri", "bho", "भोजपुरी", vec![2, 3, 5]),
        ("Kashmiri: Devanagari", "ks-Deva", "कॉशुर", vec![2, 4]),
        ("Kashmiri: Arabic", "ks", "کٲشُر", vec![]),
    ] {
        s.execute("document.setup", &json!({"language": name})).unwrap();
        assert_eq!((setup(&s).language.as_str(), setup(&s).quotes.double, setup(&s).quotes.single), (name, ['“', '”'], ['‘', '’']));
        s.execute("document.setup", &json!({"language": "English: USA"})).unwrap();
        for language in [name.to_string(), tag.to_uppercase()] {
            let id = create_text(&mut s, word);
            assert_eq!(text(&s, id).runs[0].style.language, None, "new type in the document's language");
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("text.setFormat", &json!({"language": language})).unwrap();
            let set = text(&s, id).runs[0].style.language.clone();
            assert_eq!(set.as_deref(), Some(tag), "{language}");
            assert_eq!(vectorcraft_text::hyphen::hyphen_points_for_language(word, &open, set.as_deref()), points, "{language}: {word}");
        }
    }
}

#[test]
fn typographers_quotes_setting_changes_typed_quotes() {
    let mut s = session();
    let id = type_at(&mut s, 50.0, 50.0, &["\"", "H", "i", "\"", " ", "i", "t", "'", "s"]);
    assert_eq!(text(&s, id).plain_text(), "“Hi” it’s");
    // The document's quote style.
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    let id = type_at(&mut s, 50.0, 150.0, &["\"", "a", "\""]);
    assert_eq!(text(&s, id).plain_text(), "„a“");
    // Straight quotes with the option off.
    s.execute("document.setup", &json!({"typographersQuotes": false})).unwrap();
    let id = type_at(&mut s, 50.0, 250.0, &["\"", "b", "'"]);
    assert_eq!(text(&s, id).plain_text(), "\"b'");
}

/// A lone typed `”` is set like a straight quote where a quote opens: the macOS Serbian Cyrillic
/// layout has no straight quote and types `”` on Shift+2 (#5247), so Serbian text still gets
/// „…”. Where a quote closes it stays `”`. `“ „` and the single quotes stay as typed, so `’90s`
/// keeps its apostrophe. Pasted text and the Glyphs panel keep their quotes, and with the option
/// off `”` stays as typed.
#[test]
fn a_typed_closing_double_quote_opens_where_a_quote_opens() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "Serbian: Cyrillic"})).unwrap();
    let id = type_at(&mut s, 50.0, 50.0, &["”", "П", "р", "о", "б", "а", "”"]);
    assert_eq!(text(&s, id).plain_text(), "„Проба”");
    // The other curly quotes stay as typed.
    let id = type_at(&mut s, 50.0, 100.0, &["„", "a", " ", "’", "b", "’", "“"]);
    assert_eq!(text(&s, id).plain_text(), "„a ’b’“");
    // In English a `”` that opens is `“`; the apostrophes stay.
    s.execute("document.setup", &json!({"language": "English: USA"})).unwrap();
    let id = type_at(&mut s, 50.0, 150.0, &["”", "i", "t", "’", "s", "”"]);
    assert_eq!(text(&s, id).plain_text(), "“it’s”");
    // An apostrophe after a space stays an apostrophe, and a typed `‘` stays `‘`.
    let id = type_at(&mut s, 50.0, 200.0, &["t", "h", "e", " ", "’", "9", "0", "s", " ", "‘", "a"]);
    assert_eq!(text(&s, id).plain_text(), "the ’90s ‘a");
    // Where a quote closes, `”` stays `”` even if the document's closing quote is another.
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    let id = type_at(&mut s, 50.0, 250.0, &["”", "a", "”"]);
    assert_eq!(text(&s, id).plain_text(), "„a”");
    // More than one character is pasted text, not a typed quote.
    let id = type_at(&mut s, 50.0, 300.0, &["”a”"]);
    assert_eq!(text(&s, id).plain_text(), "”a”");
    // A `”` inserted from the Glyphs panel or pasted alone stays as inserted.
    let id = enter_at(&mut s, 50.0, 325.0, &["”", "a"], false);
    assert_eq!(text(&s, id).plain_text(), "”a");
    // With the option off a typed `”` stays as typed.
    s.execute("document.setup", &json!({"typographersQuotes": false})).unwrap();
    let id = type_at(&mut s, 50.0, 350.0, &["”", "b", "”"]);
    assert_eq!(text(&s, id).plain_text(), "”b”");
}

#[test]
fn smart_punctuation_uses_the_document_quotes() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let id = create_text(&mut s, "\"oui\" 'non'");
    s.execute("type.smartPunctuation", &json!({"scope": "document"})).unwrap();
    assert_eq!(text(&s, id).plain_text(), "«oui» ‹non›");
}

/// An apostrophe between two letters, typed or converted by Smart Punctuation, is `’` in a language
/// whose closing single quote is another character, inside a single quotation and across runs too.
/// The quotation still closes with its own quote, and what was typed is one undo step.
#[test]
fn an_apostrophe_between_letters_is_set_as_one_in_every_document_language() {
    let mut s = session();
    // New type starts empty, so Undo of the typing leaves no text.
    s.prefs.placeholder_text = false;
    s.execute("document.setup", &json!({"language": "Ukrainian"})).unwrap();
    let id = type_at(&mut s, 50.0, 50.0, &["'", "б", "у", "р", "'", "я", "н", "'"]);
    assert_eq!(text(&s, id).plain_text(), "„бур’ян“");
    assert_eq!(text(&s, id).runs.len(), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none_or(|n| matches!(&n.kind, NodeKind::Text(t) if t.plain_text().is_empty())));
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let id = type_at(&mut s, 50.0, 100.0, &["l", "'", "e", "a", "u"]);
    assert_eq!(text(&s, id).plain_text(), "l’eau");
    // A letter composed as marked text (a dead key) counts once it is committed.
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 50.0, 200.0), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    s.tool_typed_text("l", v).unwrap();
    s.tool_typed_text("'", v).unwrap();
    s.tool_preedit("^", None, v).unwrap();
    s.tool_typed_text("î", v).unwrap();
    s.tool_key(ToolKey::Escape, Default::default(), v).unwrap();
    assert_eq!(text(&s, id).plain_text(), "l’î");
    // A letter from the Glyphs panel leaves the quote before it as it is.
    let id = enter_at(&mut s, 50.0, 150.0, &["l", "'", "e"], false);
    assert_eq!(text(&s, id).plain_text(), "l›e");
    // Inside a quotation, in a run of its own next to a letter of the following run.
    let id = create_text(&mut s, "'d'or'");
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 2, "end": 3, "size": 30})).unwrap();
    assert_eq!(text(&s, id).runs.len(), 3);
    s.execute("type.smartPunctuation", &json!({"scope": "document"})).unwrap();
    assert_eq!(text(&s, id).plain_text(), "‹d’or›");
    // Next to a ligature character that Smart Punctuation makes in the same pass.
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 90, "text": "d'fil", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap());
    s.execute("type.smartPunctuation", &json!({"scope": "document", "fiLigatures": true})).unwrap();
    assert_eq!(text(&s, id).plain_text(), "d’\u{fb01}l");
}

/// In a language whose closing single quote also closes double quotes, a typed quote stays one when
/// a letter follows it, and Smart Punctuation sets an apostrophe.
#[test]
fn a_typed_quote_that_also_closes_double_quotes_stays_a_quote() {
    for language in ["Bulgarian", "Lithuanian"] {
        let mut s = session();
        s.execute("document.setup", &json!({"language": language})).unwrap();
        let typed = type_at(&mut s, 50.0, 50.0, &["a", "'", "b"]);
        assert_eq!(text(&s, typed).plain_text(), "a“b", "typed in {language}");
        let id = create_text(&mut s, "a'b");
        s.execute("type.smartPunctuation", &json!({"scope": "document"})).unwrap();
        assert_eq!(text(&s, id).plain_text(), "a’b", "converted in {language}");
    }
}

/// Three quotes typed in a row open, and the three after the letter close, as Smart Punctuation has
/// them, also where the opening single quote is the character that closes double quotes.
#[test]
fn quotes_typed_in_a_row_open_and_close_as_smart_punctuation_has_them() {
    let mut s = session();
    s.execute("document.setup", &json!({"quotes": {"double": "„“", "single": "“”"}})).unwrap();
    let typed = type_at(&mut s, 50.0, 50.0, &["\"", "'", "\"", "a", "\"", "'", "\""]);
    assert_eq!(text(&s, typed).plain_text(), "„“„a“”“");
    let id = create_text(&mut s, "\"'\"a\"'\"");
    s.execute("type.smartPunctuation", &json!({"scope": "document"})).unwrap();
    assert_eq!(text(&s, id).plain_text(), "„“„a“”“");
}

/// A letter typed after a closing quote makes it an apostrophe also when the tool holds copied type
/// of that letter: only a paste takes the copied formatting.
#[test]
fn a_typed_letter_that_was_copied_is_no_paste() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let v = ViewInfo::default();
    let id = create_text(&mut s, "l›");
    let mut copied = text(&s, id).runs[0].clone();
    copied.text = "e".into();
    copied.style.size = 60.0;
    s.select_tool("type", v).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id.0, "start": "l›".len(), "end": "l›".len()}));
    s.set_tool_option("copy", &json!([copied]));
    s.tool_typed_text("e", v).unwrap();
    s.keep_typing().unwrap();
    let typed = text(&s, id);
    assert_eq!(typed.plain_text(), "l’e");
    assert_eq!(typed.runs.len(), 1, "the typed letter takes the look at the caret");
    // The same text pasted keeps its formatting.
    s.tool_text("e", v).unwrap();
    s.keep_typing().unwrap();
    let pasted = text(&s, id);
    assert_eq!(pasted.plain_text(), "l’ee");
    assert_eq!(pasted.runs.last().unwrap().style.size, 60.0);
}

/// A selection past the end of the text counts as one at the end: the letter typed there makes the
/// quote before it an apostrophe, and the quote is replaced.
#[test]
fn a_letter_typed_past_the_end_makes_the_quote_before_it_an_apostrophe() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let id = create_text(&mut s, "l›");
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id.0, "start": "l›".len() + 3, "end": "l›".len() + 3}));
    s.tool_typed_text("e", v).unwrap();
    s.keep_typing().unwrap();
    assert_eq!(text(&s, id).plain_text(), "l’e");
}

/// A letter typed at an offset inside the closing quote's bytes goes before the quote, and the text
/// before it stays.
#[test]
fn a_letter_typed_inside_the_bytes_of_a_quote_goes_before_it() {
    for inside in 1.."›".len() {
        let mut s = session();
        s.execute("document.setup", &json!({"language": "French"})).unwrap();
        let id = create_text(&mut s, "al›");
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        s.set_tool_option("textSelection", &json!({"id": id.0, "start": "al".len() + inside, "end": "al".len() + inside}));
        s.tool_typed_text("e", v).unwrap();
        s.keep_typing().unwrap();
        assert_eq!(text(&s, id).plain_text(), "ale›", "{inside} bytes into the quote");
    }
}

/// A selection end inside a character counts as one before it: a letter typed inside a closing quote
/// goes in before the quote and leaves it, and one typed inside the character after a quote makes the
/// quote an apostrophe and leaves that character.
#[test]
fn a_letter_typed_inside_a_character_goes_in_before_it() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let v = ViewInfo::default();
    for (before, start, end, after) in [
        ("l›", 2, 2, "le›"),
        ("l›", 3, 3, "le›"),
        // The selection starts before the quote and ends inside it.
        ("lx›", 1, 3, "le›"),
        ("l›é", 5, 5, "l’eé"),
        // `x` is selected, and half of `é`.
        ("l›xé", 4, 6, "l’eé"),
    ] {
        let id = create_text(&mut s, before);
        s.select_tool("type", v).unwrap();
        s.set_tool_option("textSelection", &json!({"id": id.0, "start": start, "end": end}));
        s.tool_typed_text("e", v).unwrap();
        s.keep_typing().unwrap();
        assert_eq!(text(&s, id).plain_text(), after, "{before}, bytes {start} to {end}");
    }
}

/// Ruby that ends with a closing quote stays on it when a letter typed after it makes the quote an
/// apostrophe, whatever the quote's length in bytes, and one undo step takes the typing back.
#[test]
fn ruby_before_a_typed_letter_does_not_grow_when_the_quote_becomes_an_apostrophe() {
    // `›` has as many bytes as `’`; `»` has fewer.
    for (language, quoted) in [("French", "l›"), ("Romanian", "l»")] {
        let mut s = session();
        s.execute("document.setup", &json!({"language": language})).unwrap();
        // The letter goes in at the caret, or over a selected character.
        for (after, over) in [("", 0), ("x", 1)] {
            let id = create_text(&mut s, &format!("{quoted}{after}z"));
            s.execute("type.ruby", &json!({"ids": [id.0], "text": "r", "start": 0, "end": quoted.len()})).unwrap();
            let before = text(&s, id);
            let v = ViewInfo::default();
            s.select_tool("type", v).unwrap();
            s.set_tool_option("textSelection", &json!({"id": id.0, "start": quoted.len(), "end": quoted.len() + over}));
            s.tool_typed_text("e", v).unwrap();
            s.keep_typing().unwrap();
            let typed = text(&s, id);
            assert_eq!(typed.plain_text(), "l’ez", "{language}, {over} selected");
            assert_eq!(typed.ruby.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), [(0, "l’".len())], "{language}, {over} selected");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(text(&s, id), before, "{language}, {over} selected");
        }
    }
}

/// A letter typed over a selection in another look makes the quote before it an apostrophe in the
/// quote's own look, and the letter takes the look of the selection. One undo step takes both back.
#[test]
fn a_letter_typed_over_another_look_makes_the_quote_before_it_an_apostrophe() {
    let mut s = session();
    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    let id = create_text(&mut s, "l›xz");
    let (start, end) = ("l›".len(), "l›x".len());
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": start, "end": end, "size": 60})).unwrap();
    let before = text(&s, id);
    let size = before.runs[0].style.size;
    assert_ne!(size, 60.0);
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id.0, "start": start, "end": end}));
    s.tool_typed_text("e", v).unwrap();
    s.keep_typing().unwrap();
    let typed = text(&s, id);
    let looks: Vec<(&str, f64)> = typed.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
    assert_eq!(looks, [("l’", size), ("e", 60.0), ("z", size)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), before);
}

#[test]
fn superscript_and_small_caps_use_and_follow_the_setup_sizes() {
    let mut s = session();
    let id = create_text(&mut s, "E=mc2");
    s.execute("document.setup", &json!({"superscript": {"size": 50, "position": 40}})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 4, "end": 5, "position": "superscript"})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id.0], "smallCaps": true})).unwrap();
    let t = text(&s, id);
    assert_eq!(t.runs.last().unwrap().style.position, CharPosition::Superscript(ScriptMetrics { size: 50.0, position: 40.0 }));
    assert!(t.runs.iter().all(|r| r.style.small_caps == Some(70.0)));
    let narrow = t.cached_bounds.unwrap();
    // A Document Setup change restyles the text in the same undo step.
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("document.setup", &json!({"superscript": {"size": 100}, "smallCapsSize": 100})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let t = text(&s, id);
    assert_eq!(t.runs.last().unwrap().style.position, CharPosition::Superscript(ScriptMetrics { size: 100.0, position: 40.0 }));
    assert!(t.runs.iter().all(|r| r.style.small_caps == Some(100.0)));
    assert!(t.cached_bounds.unwrap().width() > narrow.width(), "bounds follow the bigger glyphs");
    s.execute("text.setFormat", &json!({"ids": [id.0], "position": "normal", "smallCaps": false})).unwrap();
    assert!(text(&s, id).runs.iter().all(|r| r.style.position == CharPosition::Normal && r.style.small_caps.is_none()));
    assert!(s.execute("text.setFormat", &json!({"ids": [id.0], "position": "sideways"})).is_err());
}

#[test]
fn character_styles_follow_the_setup_sizes() {
    let mut s = session();
    let attrs = json!({"position": {"kind": "subscript", "size": 58.3, "position": 33.3}, "small_caps": 70.0});
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).char_styles.push(TextStyleDef::new("Note", attrs.as_object().unwrap().clone()));
    s.execute("document.setup", &json!({"subscript": {"size": 40}, "smallCapsSize": 80})).unwrap();
    let def = &s.doc().unwrap().doc.char_styles[0];
    assert_eq!(def.attrs["position"], json!({"kind": "subscript", "size": 40.0, "position": 33.3}));
    assert_eq!(def.attrs["small_caps"], json!(80.0));
}

/// New superscript and small caps proportions reach the type in symbols, patterns and graph designs,
/// whose bounds follow, and the character attributes a graph keeps for its labels.
#[test]
fn embedded_type_and_graph_labels_follow_the_setup_sizes() {
    let mut s = session();
    let formula = |s: &mut Session| {
        let id = create_text(s, "E=mc2");
        s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 4, "end": 5, "position": "superscript"})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id.0], "smallCaps": true})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    };
    formula(&mut s);
    s.execute("symbol.new", &json!({"name": "Formula"})).unwrap();
    formula(&mut s);
    s.execute("object.pattern.make", &json!({"name": "Formula", "edit": false})).unwrap();
    formula(&mut s);
    s.execute("graph.design", &json!({"new": "Formula"})).unwrap();
    let csv = ",2024\nQ1,3\nQ2,5";
    let graph = s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 150, "width": 200, "height": 100, "csv": csv})).unwrap();
    let graph = NodeId(graph["id"].as_u64().unwrap());
    let label = vectorcraft_doc::CharStyle { small_caps: Some(70.0), ..vectorcraft_doc::CharStyle::default() };
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(graph).and_then(|n| n.extras_if_any()).and_then(|e| e.graph.as_deref_mut()).unwrap().label_styles.legend = Some(label);
    let embedded = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let roots = [&d.symbols[0].art, &d.patterns[0].art[0], &d.graph_designs[0].art];
        roots.map(|root| {
            let mut found = None;
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    found = Some((**t).clone());
                }
            });
            found.unwrap()
        })
    };
    let width = |t: &TextObject| t.cached_bounds.map(|b| b.width());
    let before = embedded(&s);
    s.execute("document.setup", &json!({"superscript": {"size": 100, "position": 40}, "smallCapsSize": 100})).unwrap();
    for (t, old) in embedded(&s).iter().zip(&before) {
        assert_eq!(t.runs.last().unwrap().style.position, CharPosition::Superscript(ScriptMetrics { size: 100.0, position: 40.0 }));
        assert!(t.runs.iter().all(|r| r.style.small_caps == Some(100.0)));
        assert!(width(t) > width(old), "bounds follow the bigger glyphs");
    }
    let kept = &s.doc().unwrap().doc.node(graph).unwrap().extras().graph.as_deref().unwrap().label_styles.legend;
    assert_eq!(kept.as_ref().and_then(|st| st.small_caps), Some(100.0));
}

/// A file whose type, symbols, graph label styles, character styles or pattern definition saved in
/// pattern editing mode hold superscript, subscript or small caps proportions outside the ranges
/// `document.setup` takes opens with each at the nearer end of its range; the other character
/// attributes open as saved.
#[test]
fn a_file_with_script_proportions_out_of_range_opens_with_them_in_range() {
    let mut s = session();
    let id = create_text(&mut s, "E=mc2");
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 4, "end": 5, "position": "superscript"})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id.0], "smallCaps": true})).unwrap();
    let water = create_text(&mut s, "H2O");
    s.execute("text.setRangeStyle", &json!({"id": water.0, "start": 1, "end": 2, "position": "subscript"})).unwrap();
    let csv = ",2024\nQ1,3\nQ2,5";
    let graph = s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 150, "width": 200, "height": 100, "csv": csv})).unwrap();
    let graph = NodeId(graph["id"].as_u64().unwrap());
    let exponent = create_text(&mut s, "x2");
    s.execute("text.setRangeStyle", &json!({"id": exponent.0, "start": 1, "end": 2, "position": "superscript"})).unwrap();
    s.execute("select.set", &json!({"ids": [exponent.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Exponent", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    // Saved in pattern editing mode: Cancel puts back the definition from before the edit.
    s.execute("object.pattern.edit", &json!({"name": "Exponent"})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.runs[0].style.small_caps = Some(-5.0);
        let two = &mut t.runs[1].style;
        two.position = CharPosition::Superscript(ScriptMetrics { size: 0.0, position: f64::MAX });
        two.small_caps = Some(f64::MAX);
    }
    if let Some(NodeKind::Text(t)) = d.node_mut(water).map(|n| &mut n.kind) {
        t.runs[1].style.position = CharPosition::Subscript(ScriptMetrics { size: f64::MAX, position: -1000.0 });
        t.runs[1].style.tracking = -5000.0;
    }
    let mut art = d.node(id).unwrap().clone();
    art.id = NodeId(9000);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Formula".into(), art: Arc::new(art) });
    if let Some(g) = d.node_mut(graph).and_then(|n| n.extras_if_any()).and_then(|e| e.graph.as_deref_mut()) {
        let position = CharPosition::Subscript(ScriptMetrics { size: 0.0, position: 1000.0 });
        g.label_styles.legend = Some(vectorcraft_doc::CharStyle { position, small_caps: Some(0.0), ..vectorcraft_doc::CharStyle::default() });
    }
    let original = d.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()).and_then(|p| p.art.first_mut());
    if let Some(NodeKind::Text(t)) = original.map(|a| &mut Arc::make_mut(a).kind) {
        t.runs[1].style.position = CharPosition::Superscript(ScriptMetrics { size: 0.0, position: f64::MAX });
    }
    let attrs = json!({"position": {"kind": "superscript", "size": 1000.0, "position": -1000.0}, "small_caps": 0.0, "tracking": -5000.0});
    d.char_styles.push(TextStyleDef::new("Note", attrs.as_object().unwrap().clone()));
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    s.execute("document.open", &json!({"name": "scripts.vectorcraft", "dataBase64": data})).unwrap();
    let raised = CharPosition::Superscript(ScriptMetrics { size: 1.0, position: 500.0 });
    let t = text(&s, id);
    assert_eq!((t.runs[0].style.small_caps, t.runs[1].style.small_caps), (Some(1.0), Some(200.0)));
    assert_eq!(t.runs[1].style.position, raised);
    let t = text(&s, water);
    assert_eq!(t.runs[1].style.position, CharPosition::Subscript(ScriptMetrics { size: 500.0, position: -500.0 }));
    assert_eq!(t.runs[1].style.tracking, -5000.0, "other attributes open as saved");
    let doc = &s.doc().unwrap().doc;
    match &doc.symbols.iter().find(|s| s.name == "Formula").unwrap().art.kind {
        NodeKind::Text(t) => assert_eq!(t.runs[1].style.position, raised),
        _ => panic!("the symbol's art is not text"),
    }
    let legend = doc.node(graph).unwrap().extras().graph.as_ref().unwrap().label_styles.legend.clone().unwrap();
    assert_eq!((legend.position, legend.small_caps), (CharPosition::Subscript(ScriptMetrics { size: 1.0, position: 500.0 }), Some(1.0)));
    let def = doc.char_styles.iter().find(|d| d.name == "Note").unwrap();
    assert_eq!(def.attrs["position"], json!({"kind": "superscript", "size": 500.0, "position": -500.0}));
    assert_eq!((&def.attrs["small_caps"], &def.attrs["tracking"]), (&json!(1.0), &json!(-5000.0)));
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    match &s.doc().unwrap().doc.pattern("Exponent").unwrap().art[0].kind {
        NodeKind::Text(t) => assert_eq!(t.runs[1].style.position, raised),
        _ => panic!("the pattern's art is not text"),
    }
    // With the file's proportions kept as saved, the move failed with "result would exceed the canvas".
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
}

#[test]
fn setup_survives_save_and_load() {
    let mut s = session();
    s.execute(
        "document.setup",
        &json!({"bleed": [9, 9, 18, 18], "gridColors": ["#ff0000", "#00ff00"], "language": "Japanese", "exportText": "appearance"}),
    )
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(d)).unwrap();
    assert_eq!(back.setup, d.setup);
    assert_eq!(back.setup.grid_colors_name(), "Custom");
}

/// Highlight Substituted Fonts is a preference (Preferences › Type): `document.setup` does not
/// report it, and ignores it with a warning that names `prefs.set`, so an older build's reply
/// passed back still applies its other keys. The document's stored value and the preference stay.
#[test]
fn highlight_substituted_fonts_is_ignored_with_a_pointer_to_the_preference() {
    let mut s = session();
    let q = s.execute("document.setup", &json!({})).unwrap();
    assert!(q.get("highlightSubstitutedFonts").is_none() && q.get("warnings").is_none(), "{q}");
    let r = s.execute("document.setup", &json!({"highlightSubstitutedFonts": false, "bleed": 9})).unwrap();
    let w = r["warnings"][0].as_str().unwrap_or_default();
    assert!(w.contains("prefs.set") && w.contains("highlightSubstitutedFonts"), "{r}");
    assert_eq!(setup(&s).bleed, [9.0; 4]);
    assert!(setup(&s).highlight_substituted_fonts, "the stored value is not changed");
    assert!(s.prefs.highlight_substituted_fonts, "nor is the preference");
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
    // The reply, warning included, can be passed back; alone, the key changes nothing.
    let mut plain = r.clone();
    plain.as_object_mut().unwrap().remove("warnings");
    assert_eq!(s.execute("document.setup", &r).unwrap(), plain);
    assert_eq!(s.execute("document.setup", &json!({"highlightSubstitutedFonts": true})).unwrap()["warnings"], r["warnings"]);
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
    let e = s.execute("document.setup", &json!({"highlightSubstitutedFonts": 1})).unwrap_err().to_string();
    assert!(e.contains("true or false"), "{e}");
}

/// A file saved with Document Setup's old Highlight Substituted Fonts value opens, keeps that
/// value when saved again, and leaves the preference as it was.
#[test]
fn a_file_with_the_old_highlight_substituted_fonts_value_opens_and_keeps_it() {
    let mut s = session();
    let mut d = (*s.doc().unwrap().doc).clone();
    d.setup.highlight_substituted_fonts = false;
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    s.execute("document.open", &json!({"name": "old.vectorcraft", "dataBase64": data})).unwrap();
    assert!(!setup(&s).highlight_substituted_fonts);
    assert!(s.prefs.highlight_substituted_fonts, "the preference decides the screen");
    let again = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    assert!(!again.setup.highlight_substituted_fonts);
    let q = s.execute("document.setup", &json!({})).unwrap();
    assert_eq!(s.execute("document.setup", &q).unwrap(), q);
}

/// A file whose bleed, superscript, subscript or small caps size lies outside the range
/// `document.setup` takes opens with it at the nearer end of that range, and the setup it reports
/// can be fed back.
#[test]
fn a_file_with_setup_values_out_of_range_opens_with_them_in_range() {
    let mut s = session();
    let mut d = (*s.doc().unwrap().doc).clone();
    d.setup.bleed = [-5.0, 100.0, f64::MAX, 9.0];
    d.setup.superscript = ScriptMetrics { size: 0.0, position: f64::MAX };
    d.setup.subscript = ScriptMetrics { size: f64::MAX, position: -1000.0 };
    d.setup.small_caps_size = -5.0;
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    s.execute("document.open", &json!({"name": "setup.vectorcraft", "dataBase64": data})).unwrap();
    let st = setup(&s);
    assert_eq!(st.bleed, [0.0, 72.0, 72.0, 9.0]);
    assert_eq!(st.superscript, ScriptMetrics { size: 1.0, position: 500.0 });
    assert_eq!(st.subscript, ScriptMetrics { size: 500.0, position: -500.0 });
    assert_eq!(st.small_caps_size, 1.0);
    let q = s.execute("document.setup", &json!({})).unwrap();
    assert_eq!(s.execute("document.setup", &q).unwrap(), q);
}

#[test]
fn svg_text_export_follows_the_export_text_setting() {
    let mut s = session();
    create_text(&mut s, "Hello");
    let svg = |s: &mut Session, p: Value| {
        let mut p = p;
        p["format"] = json!("svg");
        let r = s.execute("document.export", &p).unwrap();
        String::from_utf8(vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()).unwrap()
    };
    assert!(svg(&mut s, json!({})).contains("<text"));
    s.execute("document.setup", &json!({"exportText": "appearance"})).unwrap();
    assert!(!svg(&mut s, json!({})).contains("<text"));
    // An explicit option still wins.
    assert!(svg(&mut s, json!({"outlineText": false})).contains("<text"));
}

#[test]
fn discard_white_overprint_keeps_white_overprints_in_overprint_preview() {
    let mut s = session();
    let rect = |s: &mut Session, color: &str| {
        let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        id
    };
    rect(&mut s, "#ff0000");
    let white = rect(&mut s, "#ffffff");
    s.execute("object.setOverprint", &json!({"fill": true, "ids": [white]})).unwrap();
    let centre = |s: &Session| {
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), overprint_preview: true, ..Default::default() };
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 40, 40, craft_geom::Affine::IDENTITY, &opts).pixel(20, 20)
    };
    // On by default: the white knocks out as it will print.
    assert_eq!(centre(&s), [255, 255, 255, 255]);
    s.execute("document.setup", &json!({"discardWhiteOverprint": false})).unwrap();
    let [r, g, b, _] = centre(&s);
    assert!(r > 200 && g < 60 && b < 60, "a white overprint vanishes: {:?}", [r, g, b]);
    // A white spot ink is an ink: it overprints with the option on too.
    s.execute("document.setup", &json!({"discardWhiteOverprint": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Opaque White", "color": {"c": 0, "m": 0, "y": 0, "k": 0}, "spot": true})).unwrap();
    s.execute("select.set", &json!({"ids": [white]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Opaque White"})).unwrap();
    let [r, g, b, _] = centre(&s);
    assert!(r > 200 && g < 60 && b < 60, "the spot white overprints: {:?}", [r, g, b]);
}

#[test]
fn saved_flattener_presets_and_background_contents() {
    let mut s = session();
    s.execute("flattener.presets.save", &json!({"name": "Proofs", "preset": "high"})).unwrap();
    assert_eq!(s.execute("document.setup", &json!({"flattenerPreset": "proofs"})).unwrap()["flattenerPreset"], "Proofs");
    assert_eq!(s.execute("document.setup", &json!({"flattenerPreset": "Medium Resolution"})).unwrap()["flattenerPreset"], "Medium Resolution");
    assert_eq!(setup(&s).flattener_preset, None, "the default is not stored");
    let r = s.execute("document.setup", &json!({"backgroundContents": "white"})).unwrap();
    assert_eq!(r["backgroundContents"], "white");
    assert_eq!(setup(&s).background, vectorcraft_doc::Background::White);
}
