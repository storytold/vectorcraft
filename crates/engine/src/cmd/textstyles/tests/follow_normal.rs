//! Text in a named style follows a changed Normal style for the attributes the named style does not
//! set.

use vectorcraft_doc::Kinsoku;

use super::*;

/// The size, tracking and baseline shift of each run of type object `id`.
fn metrics(s: &Session, id: u64) -> Vec<(f64, f64, f64)> {
    runs(s, id).into_iter().map(|r| (r.style.size, r.style.tracking, r.style.baseline_shift)).collect()
}

/// Define style `name` (`[Normal …]` included) with `attrs`.
fn define_attrs(s: &mut Session, kind: &str, name: &str, attrs: Value) {
    s.execute(&format!("{kind}.setAttrs"), &json!({"name": name, "attrs": attrs})).unwrap();
}

/// "One" in character style Wide (tracking 50), "Two" too with a size of its own, and " three" in no
/// character style.
fn wide_session() -> (Session, u64) {
    let (mut s, id) = session_with_text("One Two three");
    s.execute("charStyle.new", &json!({"name": "Wide", "attrs": {"tracking": 50.0}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Wide", "id": id, "start": 0, "end": 7})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "size": 30.0})).unwrap();
    (s, id)
}

/// Text in a character style takes each change of the Normal style for what its style leaves out,
/// goes back when Normal no longer sets it, and keeps its style's attributes and its own. Each
/// change is one undo step.
#[test]
fn text_in_a_character_style_follows_normal() {
    let (mut s, id) = wide_session();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"size": 18.0, "tracking": 5.0, "baseline_shift": 2.0}));
    assert_eq!(metrics(&s, id), [(18.0, 50.0, 2.0), (30.0, 50.0, 2.0), (18.0, 5.0, 2.0)]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let after = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after);
    // Again, with an attribute that Normal no longer sets.
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"size": 20.0}));
    assert_eq!(metrics(&s, id), [(20.0, 50.0, 0.0), (30.0, 50.0, 0.0), (20.0, 0.0, 0.0)]);
    // An attribute taken out of the style shows the Normal style's.
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"size": 20.0, "tracking": 7.0}));
    define_attrs(&mut s, "charStyle", "Wide", json!({}));
    assert_eq!(metrics(&s, id), [(20.0, 7.0, 0.0), (30.0, 7.0, 0.0), (20.0, 7.0, 0.0)]);
}

/// A character style redefined after Normal keeps what the text has from Normal.
#[test]
fn a_style_changed_after_normal_keeps_the_normal_attributes() {
    let (mut s, id) = session_with_text("Text");
    s.execute("charStyle.new", &json!({"name": "Ink", "attrs": {"tracking": 10.0}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Ink", "id": id})).unwrap();
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"stroke_width": 3.0}));
    let red = json!(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    define_attrs(&mut s, "charStyle", "Ink", json!({"stroke": red}));
    let st = runs(&s, id)[0].style.clone();
    assert_eq!((st.stroke.is_none(), st.stroke_width, st.tracking), (false, 3.0, 0.0));
    // The style sets the weight, then leaves it to Normal again.
    define_attrs(&mut s, "charStyle", "Ink", json!({"stroke_width": 5.0}));
    assert_eq!(runs(&s, id)[0].style.stroke_width, 5.0);
    define_attrs(&mut s, "charStyle", "Ink", json!({}));
    assert_eq!(runs(&s, id)[0].style.stroke_width, 3.0);
}

/// Under a paragraph style with character attributes, a changed Normal character style reaches text
/// in a character style for what neither style sets.
#[test]
fn text_in_a_character_style_follows_normal_under_a_paragraph_style() {
    let (mut s, id) = wide_session();
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 24.0}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"size": 18.0, "tracking": 5.0, "baseline_shift": 2.0}));
    assert_eq!(metrics(&s, id), [(24.0, 50.0, 2.0), (30.0, 50.0, 2.0), (24.0, 5.0, 2.0)]);
}

/// The Normal style's font, with the settings Normal gives it, reaches text in a character style
/// without a font. Text in a style with a font of its own takes neither, and text whose file gives
/// its font keeps that font when another attribute changes.
#[test]
fn the_normal_font_reaches_styles_without_a_font() {
    let (mut s, id) = session_with_text("One Two");
    s.execute("charStyle.new", &json!({"name": "Wide", "attrs": {"tracking": 50.0}})).unwrap();
    s.execute("charStyle.new", &json!({"name": "Face", "attrs": {"font_family": "Other Serif"}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Wide", "id": id, "start": 0, "end": 4})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Face", "id": id, "start": 4, "end": 7})).unwrap();
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"font_family": "Under Sans", "fontAxes": {"wght": 300.0}}));
    let fonts: Vec<_> = runs(&s, id).into_iter().map(|r| (r.style.font_family, r.style.font_axes.len())).collect();
    assert_eq!(fonts, [("Under Sans".to_string(), 1), ("Other Serif".to_string(), 0)]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    text_mut(doc, NodeId(id)).unwrap().runs[0].style.file_font_id = Some(u32::MAX);
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"font_family": "Under Sans", "fontAxes": {"wght": 300.0}, "size": 20.0}));
    let first = runs(&s, id)[0].style.clone();
    assert_eq!((first.size, first.file_font_id), (20.0, Some(u32::MAX)));
    // Other settings are not those of the file's font.
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"font_family": "Under Sans", "fontAxes": {"wght": 500.0}, "size": 20.0}));
    let first = runs(&s, id)[0].style.clone();
    assert_eq!((first.font_axes.get("wght"), first.file_font_id), (Some(&500.0), None));
}

/// Settings that Normal gives its font do not reach text in a character style that is set in a font
/// of its own.
#[test]
fn normal_font_settings_leave_text_in_its_own_font_alone() {
    let (mut s, id) = wide_session();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 4, "font": "Other Serif"})).unwrap();
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"fontAxes": {"wght": 300.0}}));
    let axes: Vec<_> = runs(&s, id).into_iter().map(|r| r.style.font_axes.len()).collect();
    assert_eq!(axes, [0, 1, 1]);
}

/// Text in the document's language, which no style of it sets, follows a language that Normal gets
/// and returns to the document's when Normal omits it. An explicit English: USA is stored as
/// `None`. Text in another language keeps it.
#[test]
fn text_in_the_document_language_follows_normal() {
    let (mut s, _) = session_with_text("Text");
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "One Two three"})).unwrap()["id"].as_u64().unwrap();
    s.execute("charStyle.new", &json!({"name": "Wide", "attrs": {"tracking": 50.0}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Wide", "id": id, "start": 0, "end": 7})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "language": "tr"})).unwrap();
    let languages = |s: &Session| runs(s, id).into_iter().map(|r| r.style.language).collect::<Vec<_>>();
    let expected = |other: &str| [Some(other.to_string()), Some("tr".to_string()), Some(other.to_string())];
    assert_eq!(languages(&s), expected("de"));
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"language": null}));
    assert_eq!(languages(&s), expected("de"));
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({}));
    assert_eq!(languages(&s), expected("de"));
    define_attrs(&mut s, "charStyle", "Wide", json!({"tracking": 50.0, "language": null}));
    assert_eq!(languages(&s), [None, Some("tr".to_string()), Some("de".to_string())]);
    define_attrs(&mut s, "charStyle", "Wide", json!({"tracking": 50.0}));
    assert_eq!(languages(&s), expected("de"));
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"language": "fr"}));
    assert_eq!(languages(&s), expected("fr"));
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({}));
    assert_eq!(languages(&s), expected("de"));
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"language": "fr"}));
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"language": null}));
    assert_eq!(languages(&s), [None, Some("tr".to_string()), None]);
}

/// Correcting a malformed character style language leaves English text in that style unchanged.
#[test]
fn correcting_malformed_style_language_preserves_english() {
    let (mut s, id) = session_with_text("Text");
    s.execute("charStyle.new", &json!({"name": "Wide", "attrs": {}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Wide", "id": id})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let wide = doc.char_styles.iter_mut().find(|style| style.name == "Wide").unwrap();
    wide.attrs.insert("language".into(), json!(5));

    define_attrs(&mut s, "charStyle", "Wide", json!({"language": "fr"}));
    assert_eq!(runs(&s, id)[0].style.language, None);
}

#[test]
fn normal_preserves_explicit_english_when_it_still_inherits_the_document_language() {
    let (mut s, _) = session_with_text("Text");
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "One two"})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "language": "en-US"})).unwrap();

    let languages = |s: &Session| runs(s, id).into_iter().map(|r| r.style.language).collect::<Vec<_>>();
    let expected = [None, Some("de".to_string())];
    assert_eq!(languages(&s), expected);
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"language": null}));
    assert_eq!(languages(&s), expected);
    define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({}));
    assert_eq!(languages(&s), expected);
}

/// Paragraphs in a named style take a change of the Normal paragraph style for what their style
/// leaves out, and keep their style's attributes and their own. A Kinsoku Set that the style names
/// stays whole.
#[test]
fn paragraphs_in_a_style_follow_normal() {
    let (mut s, id) = session_with_text("One\nTwo\nThree");
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {"space_after": 6.0, "kinsoku": "soft"}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id], "start": 4, "end": 7, "leftIndent": 9.0})).unwrap();
    let look = |s: &Session| paras(s, id).into_iter().map(|p| (p.space_after, p.left_indent, p.kinsoku)).collect::<Vec<_>>();
    define_attrs(&mut s, "paraStyle", NORMAL_PARA, json!({"space_after": 2.0, "left_indent": 4.0, "kinsoku": "none"}));
    assert_eq!(look(&s), [(6.0, 4.0, Kinsoku::Soft), (6.0, 9.0, Kinsoku::Soft), (2.0, 4.0, Kinsoku::None)]);
    // Body changed after Normal: what it no longer sets is Normal's.
    define_attrs(&mut s, "paraStyle", "Body", json!({"space_before": 3.0}));
    assert_eq!(look(&s), [(2.0, 4.0, Kinsoku::None), (2.0, 9.0, Kinsoku::None), (2.0, 4.0, Kinsoku::None)]);
    define_attrs(&mut s, "paraStyle", NORMAL_PARA, json!({"left_indent": 5.0}));
    assert_eq!(look(&s), [(0.0, 5.0, Kinsoku::Hard), (0.0, 9.0, Kinsoku::Hard), (0.0, 5.0, Kinsoku::Hard)]);
}

/// Type in symbols, patterns, graph designs and brushes follows Normal in its character style, in one
/// pass over the document's type.
#[test]
fn type_in_embedded_art_follows_normal_in_its_style() {
    for container in ["symbol", "pattern", "graph", "brush"] {
        let mut s = embedded_style_session("char", container);
        define_attrs(&mut s, "charStyle", "Body", json!({"tracking": 10.0}));
        assert_eq!(embedded_style(&s, container), (Some("Body".to_string()), 12.0, None), "{container}");
        let passes = PASSES.with(std::cell::Cell::get);
        define_attrs(&mut s, "charStyle", NORMAL_CHAR, json!({"size": 18.0}));
        assert_eq!(PASSES.with(std::cell::Cell::get), passes + 1, "{container}");
        assert_eq!(embedded_style(&s, container), (Some("Body".to_string()), 18.0, None), "{container}");
    }
}
