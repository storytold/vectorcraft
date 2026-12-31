//! The character attributes a paragraph style gives its paragraphs' characters (`charAttrs`): over
//! `[Normal Character Style]`, under a character's own style and its overrides.

use super::*;

/// Each run of type object `id`: its text, size and tracking.
fn looks(s: &Session, id: u64) -> Vec<(String, f64, f64)> {
    runs(s, id).into_iter().map(|r| (r.text, r.style.size, r.style.tracking)).collect()
}

/// [`looks`] as a test writes them.
fn look(runs: &[(&str, f64, f64)]) -> Vec<(String, f64, f64)> {
    runs.iter().map(|(text, size, tracking)| (text.to_string(), *size, *tracking)).collect()
}

/// The character attributes paragraph style `name` gives.
fn given(s: &Session, name: &str) -> Value {
    s.doc().unwrap().doc.para_styles.iter().find(|d| d.name == name).map(|d| json!(d.char_attrs)).unwrap_or_default()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// "One" in character style Emphasis (tracking 50), "Two" set in 30 pt, and "Three", with
/// paragraph style Body (24 pt, tracking 20, Turkish) not applied yet.
fn styled_session() -> (Session, u64) {
    let (mut s, id) = session_with_text("One\nTwo\nThree");
    s.execute("charStyle.new", &json!({"name": "Emphasis", "attrs": {"tracking": 50.0}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Emphasis", "id": id, "start": 0, "end": 3})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "size": 30.0})).unwrap();
    let chars = json!({"size": 24.0, "tracking": 20.0, "language": "Turkish"});
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {"space_after": 6.0}, "charAttrs": chars})).unwrap();
    (s, id)
}

/// Type whose leading differs from its style's only in the last bits, as Dynamic Text's Block can
/// leave it, follows a change of the style, and `[Normal Paragraph Style]` redefined from it does not
/// take that leading. Compared exactly, the type stays at its own leading and the style takes it.
#[test]
fn a_leading_off_by_rounding_follows_its_style() {
    for (kind, attrs) in [("paraStyle", "charAttrs"), ("charStyle", "attrs")] {
        let (mut s, id) = session_with_text("One");
        let leading = |s: &Session| runs(s, id)[0].style.leading;
        s.execute(&format!("{kind}.new"), &json!({"name": "Lead", "attrs": {}, attrs: {"leading": 30.0}})).unwrap();
        s.execute(&format!("{kind}.apply"), &json!({"name": "Lead", "id": id})).unwrap();
        for (own, style, expected) in [(30.0_f64.next_up(), 36.0, 36.0), (36.01, 40.0, 36.01)] {
            s.execute("text.setRangeStyle", &json!({"id": id, "leading": own})).unwrap();
            assert_eq!(leading(&s), Some(own), "{kind}: the leading is stored as given");
            s.execute(&format!("{kind}.setAttrs"), &json!({"name": "Lead", attrs: {"leading": style}})).unwrap();
            assert_eq!(leading(&s), Some(expected), "{kind}: from {own}");
        }
    }
    let (mut s, id) = session_with_text("One");
    s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": {"leading": 30.0}})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "leading": 30.0_f64.next_up()})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA).get("leading"), None);
}

/// Applying a paragraph style gives the characters of its paragraphs its character attributes, but
/// those a character's own style sets and those set on the character stay. It is one undo step, and
/// the other paragraphs keep their look.
#[test]
fn applying_a_paragraph_style_sets_its_characters_under_their_styles_and_overrides() {
    let (mut s, id) = styled_session();
    assert_eq!(given(&s, "Body"), json!({"size": 24.0, "tracking": 20.0, "language": "tr"}), "the language is stored by its tag");
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7})).unwrap();
    let expected = look(&[("One", 24.0, 50.0), ("\n", 24.0, 20.0), ("Two", 30.0, 20.0), ("\n", 24.0, 20.0), ("Three", 12.0, 0.0)]);
    assert_eq!(looks(&s, id), expected);
    let r = runs(&s, id);
    assert_eq!(r[0].style.style_name.as_deref(), Some("Emphasis"), "the character style stays");
    let languages: Vec<_> = r.iter().map(|r| r.style.language.as_deref()).collect();
    assert_eq!(languages, [Some("tr"), Some("tr"), Some("tr"), Some("tr"), None]);
    let names: Vec<_> = paras(&s, id).into_iter().map(|p| (p.style_name, p.space_after)).collect();
    assert_eq!(names, [(Some("Body".to_string()), 6.0), (Some("Body".to_string()), 6.0), (None, 0.0)]);
    assert_eq!(undo_len(&s), undo + 1);
    let after = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after);
    // Back in the Normal style, the characters that followed Body have Normal's look again.
    s.execute("paraStyle.apply", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(looks(&s, id), look(&[("One", 12.0, 50.0), ("\n", 12.0, 0.0), ("Two", 30.0, 0.0), ("\nThree", 12.0, 0.0)]));
}

/// Clear Overrides takes back the character attributes that the old or the new paragraph style
/// sets, not the character style's and not one that neither style sets.
#[test]
fn clearing_overrides_with_a_paragraph_style_keeps_character_styles_and_other_attributes() {
    let (mut s, id) = styled_session();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "baselineShift": 3.0})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7, "clearOverrides": true})).unwrap();
    let expected = look(&[("One", 24.0, 50.0), ("\n", 24.0, 20.0), ("Two", 24.0, 20.0), ("\n", 24.0, 20.0), ("Three", 12.0, 0.0)]);
    assert_eq!(looks(&s, id), expected);
    let r = runs(&s, id);
    assert_eq!((r[0].style.style_name.as_deref(), r[2].style.baseline_shift), (Some("Emphasis"), 3.0));
    // Clearing an override in the paragraph's own style.
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "size": 40.0})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 0, "clearOverrides": true})).unwrap();
    assert_eq!(looks(&s, id), expected);
    // Clearing to Normal: Body's attributes go back to Normal's.
    s.execute("paraStyle.apply", &json!({"name": NORMAL_PARA, "id": id, "clearOverrides": true})).unwrap();
    assert_eq!(looks(&s, id), look(&[("One", 12.0, 50.0), ("\n", 12.0, 0.0), ("Two", 12.0, 0.0), ("\nThree", 12.0, 0.0)]));
}

/// Changing a paragraph style's character attributes updates the characters that follow it and
/// keeps overrides and character styles. `charAttrs` left out keeps what the style has, and an
/// attribute taken out of the style returns to the Normal character style's.
#[test]
fn changing_a_paragraph_style_updates_the_characters_that_follow_it() {
    for command in ["paraStyle.setAttrs", "paraStyle.edit"] {
        let (mut s, id) = styled_session();
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7})).unwrap();
        let undo = undo_len(&s);
        let change = |s: &mut Session, mut p: Value| {
            p["name"] = json!("Body");
            // Only Edit renames.
            if command == "paraStyle.edit" {
                p["to"] = json!("Body");
            }
            s.execute(command, &p).unwrap();
        };
        change(&mut s, json!({"charAttrs": {"size": 18.0, "tracking": 80.0}}));
        assert_eq!(undo_len(&s), undo + 1, "{command}");
        let expected = look(&[("One", 18.0, 50.0), ("\n", 18.0, 80.0), ("Two", 30.0, 80.0), ("\n", 18.0, 80.0), ("Three", 12.0, 0.0)]);
        assert_eq!(looks(&s, id), expected, "{command}");
        assert_eq!(runs(&s, id)[1].style.language, None, "{command}: the language left the style");
        assert_eq!(paras(&s, id)[0].space_after, 6.0, "{command}: the paragraph attributes stay");
        // Paragraph attributes alone.
        change(&mut s, json!({"attrs": {"space_after": 9.0}}));
        assert_eq!(given(&s, "Body"), json!({"size": 18.0, "tracking": 80.0}), "{command}");
        assert_eq!((looks(&s, id), paras(&s, id)[1].space_after), (expected, 9.0), "{command}");
        // The same definition again records nothing.
        let undo = undo_len(&s);
        change(&mut s, json!({"attrs": {"space_after": 9.0}, "charAttrs": {"size": 18.0, "tracking": 80.0}}));
        assert_eq!(undo_len(&s), undo, "{command}");
        change(&mut s, json!({"charAttrs": {}}));
        assert_eq!(looks(&s, id), look(&[("One", 12.0, 50.0), ("\n", 12.0, 0.0), ("Two", 30.0, 0.0), ("\nThree", 12.0, 0.0)]), "{command}");
    }
}

/// A character style redefined under a paragraph style: an attribute it no longer sets is the
/// paragraph style's, one it now sets lies over it, and `[Normal Character Style]` changes only
/// what the paragraph style leaves alone.
#[test]
fn redefining_a_character_style_shows_the_paragraph_style_under_it() {
    let (mut s, id) = styled_session();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7})).unwrap();
    s.execute("charStyle.setAttrs", &json!({"name": "Emphasis", "attrs": {"size": 36.0}})).unwrap();
    assert_eq!(looks(&s, id)[0], ("One".to_string(), 36.0, 20.0));
    s.execute("charStyle.setAttrs", &json!({"name": "Emphasis", "attrs": {}})).unwrap();
    assert_eq!(looks(&s, id)[0], ("One".to_string(), 24.0, 20.0));
    s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": {"size": 9.0, "baseline_shift": 2.0}})).unwrap();
    let sizes: Vec<_> = runs(&s, id).into_iter().map(|r| (r.text, r.style.size, r.style.baseline_shift)).collect();
    // "One" is in Emphasis, which does not set the baseline shift either.
    let expected = [("One", 24.0, 2.0), ("\n", 24.0, 2.0), ("Two", 30.0, 2.0), ("\n", 24.0, 2.0), ("Three", 9.0, 2.0)];
    assert_eq!(sizes, look(&expected));
    // Taken out of Body, the size is the redefined Normal's.
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "charAttrs": {"tracking": 20.0}})).unwrap();
    assert_eq!(looks(&s, id)[1], ("\n".to_string(), 9.0, 20.0));
}

/// Applying a character style lays it over the paragraph style's attributes, and clearing
/// overrides with the Normal character style leaves what the paragraph style gives.
#[test]
fn a_character_style_applies_over_the_paragraph_style() {
    let (mut s, id) = styled_session();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Emphasis", "id": id, "start": 4, "end": 7, "clearOverrides": true})).unwrap();
    assert_eq!(looks(&s, id)[2], ("Two".to_string(), 24.0, 50.0));
    s.execute("charStyle.apply", &json!({"name": NORMAL_CHAR, "id": id, "clearOverrides": true})).unwrap();
    assert_eq!(looks(&s, id), look(&[("One\nTwo\n", 24.0, 20.0), ("Three", 12.0, 0.0)]));
}

/// Every paragraph is in the Normal paragraph style by default: its character attributes reach the
/// type set in it, new type, and the paragraph styles that do not set them.
#[test]
fn the_normal_paragraph_style_gives_new_type_its_character_attributes() {
    let (mut s, id) = styled_session();
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "charAttrs": {"tracking": 20.0}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 0, "end": 7})).unwrap();
    s.execute("paraStyle.edit", &json!({"name": NORMAL_PARA, "to": NORMAL_PARA, "charAttrs": {"size": 16.0, "tracking": 5.0}})).unwrap();
    assert_eq!(looks(&s, id), look(&[("One", 16.0, 50.0), ("\n", 16.0, 20.0), ("Two", 30.0, 20.0), ("\n", 16.0, 20.0), ("Three", 16.0, 5.0)]));
    let new = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "New"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(looks(&s, new), look(&[("New", 16.0, 5.0)]));
}

/// A paragraph joined to one in another style, and one split off, follow the paragraph style they
/// end up in; text typed at the start of a paragraph is in that paragraph's style. Overrides stay.
#[test]
fn split_and_joined_paragraphs_follow_their_paragraph_style() {
    let (mut s, id) = styled_session();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 4, "end": 11})).unwrap();
    let start = look(&[("One", 12.0, 50.0), ("\n", 12.0, 0.0), ("Two", 30.0, 20.0), ("\nThree", 24.0, 20.0)]);
    assert_eq!(looks(&s, id), start);
    let edit = |s: &mut Session, start: usize, end: usize, insert: &str| {
        s.execute("text.editRange", &json!({"id": id, "start": start, "end": end, "insert": insert})).unwrap();
    };
    // Typed after the break of the paragraph above, which is in Normal.
    edit(&mut s, 8, 8, "Up ");
    assert_eq!(looks(&s, id)[3], ("\nUp Three".to_string(), 24.0, 20.0));
    edit(&mut s, 8, 11, "");
    edit(&mut s, 4, 4, "No ");
    assert_eq!(looks(&s, id)[2..], look(&[("No ", 24.0, 20.0), ("Two", 30.0, 20.0), ("\nThree", 24.0, 20.0)]));
    edit(&mut s, 4, 7, "");
    // Joined to "One", "Two" is in Normal and keeps its own size.
    let undo = undo_len(&s);
    edit(&mut s, 3, 4, "");
    assert_eq!(looks(&s, id), look(&[("One", 12.0, 50.0), ("Two", 30.0, 0.0), ("\n", 12.0, 0.0), ("Three", 24.0, 20.0)]));
    assert_eq!(undo_len(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(looks(&s, id), start);
    // Joined to "Two", "Three" stays in Body, and a break inside it makes two paragraphs in Body.
    edit(&mut s, 7, 8, "");
    edit(&mut s, 9, 9, "\n");
    assert_eq!(looks(&s, id)[2..], look(&[("Two", 30.0, 20.0), ("Th\nree", 24.0, 20.0)]));
    let names: Vec<_> = paras(&s, id).into_iter().map(|p| p.style_name).collect();
    assert_eq!(names, [None, Some("Body".to_string()), Some("Body".to_string())]);
}

/// Several paragraphs joined by one command go straight to the style of the first: an override in the
/// last one stays, though a paragraph style between them has the same value. Joined from the last
/// break back, "Three" would follow Body and end at 12 pt.
#[test]
fn an_override_stays_when_one_command_joins_several_paragraphs() {
    let commands = [("addon.cleanup.removeBreaks", json!({"kind": "paragraph"})), ("edit.findReplace", json!({"find": "\n", "replace": " "}))];
    for (command, mut p) in commands {
        let (mut s, id) = session_with_text("One\nTwo\nThree");
        for (name, size, start, end) in [("Body", 24.0, 4, 7), ("Big", 36.0, 8, 13)] {
            s.execute("paraStyle.new", &json!({"name": name, "attrs": {}, "charAttrs": {"size": size}})).unwrap();
            s.execute("paraStyle.apply", &json!({"name": name, "id": id, "start": start, "end": end})).unwrap();
        }
        s.execute("text.setRangeStyle", &json!({"id": id, "start": 8, "end": 13, "size": 24.0})).unwrap();
        assert_eq!(looks(&s, id), look(&[("One\n", 12.0, 0.0), ("Two\nThree", 24.0, 0.0)]));
        p["ids"] = json!([id]);
        s.execute(command, &p).unwrap();
        assert_eq!(looks(&s, id), look(&[("One Two ", 12.0, 0.0), ("Three", 24.0, 0.0)]), "{command}");
    }
}

/// Replace All that puts a break in for each break it takes out gives a paragraph the style of the one
/// before it. Replaced from the first match on, all three paragraphs would end in Head.
#[test]
fn replacing_breaks_with_breaks_keeps_the_first_style_from_spreading() {
    let (mut s, id) = session_with_text("A\n\nB\n\nC");
    for (name, start, end) in [("Head", 0, 1), ("Body", 2, 7)] {
        s.execute("paraStyle.new", &json!({"name": name, "attrs": {}, "charAttrs": {"size": 12.0}})).unwrap();
        s.execute("paraStyle.apply", &json!({"name": name, "id": id, "start": start, "end": end})).unwrap();
    }
    s.execute("edit.findReplace", &json!({"find": "\n\n", "replace": "\n", "ids": [id]})).unwrap();
    assert_eq!(looks(&s, id), look(&[("A\nB\nC", 12.0, 0.0)]));
    let names: Vec<_> = paras(&s, id).into_iter().map(|p| p.style_name.unwrap()).collect();
    assert_eq!(names, ["Head", "Head", "Body"]);
}

/// `type.insert` puts text at the start of a paragraph in that paragraph's style, in a font of its
/// own too, at the Type tool's caret and after a last paragraph break. The text around it stays.
#[test]
fn inserted_characters_follow_the_paragraph_style_where_they_go() {
    const FONT: &str = "Inserted Test Family";
    for font in [None, Some(FONT)] {
        let insert = |s: &mut Session, mut p: Value| {
            p["text"] = json!("x");
            if let Some(font) = font {
                p["font"] = json!(font);
            }
            s.execute("type.insert", &p).unwrap();
        };
        // Each character with its size and whether it is in the font given.
        let chars = |s: &Session, id: u64| -> Vec<(char, f64, bool)> {
            let of = |r: vectorcraft_doc::TextRun| r.text.chars().map(|c| (c, r.style.size, r.style.font_family == FONT)).collect::<Vec<_>>();
            runs(s, id).into_iter().flat_map(of).collect()
        };
        let own = font.is_some();
        // "One" and the empty last paragraph in Normal, "Two" in Body.
        let (mut s, id) = session_with_text("One\nTwo\n");
        s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 36.0}})).unwrap();
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 4, "end": 7})).unwrap();
        let around = chars(&s, id);
        assert_eq!((around[3], around[4], around[7]), (('\n', 12.0, false), ('T', 36.0, false), ('\n', 36.0, false)));

        insert(&mut s, json!({"ids": [id]}));
        assert_eq!(chars(&s, id), [&around[..], &[('x', 12.0, own)]].concat(), "{font:?}: after the last break");
        s.execute("edit.undo", &json!({})).unwrap();

        s.select_tool("type", Default::default()).unwrap();
        s.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        s.set_tool_option("select", &json!({"start": 4, "end": 4}));
        insert(&mut s, json!({}));
        assert_eq!(chars(&s, id), [&around[..4], &[('x', 36.0, own)], &around[4..]].concat(), "{font:?}: at the caret");
    }
}

/// Type whose text is all taken out while its paragraph goes to another style is typed again in the
/// look of that style.
#[test]
fn emptied_type_is_typed_again_in_its_new_paragraph_style() {
    for runs in [Value::Null, json!([])] {
        let (mut s, id) = styled_session();
        let mut p = json!({"id": id, "start": 0, "end": 13, "insert": "", "paras": [{"style_name": "Body"}]});
        if !runs.is_null() {
            p["runs"] = runs.clone();
        }
        s.execute("charStyle.apply", &json!({"name": NORMAL_CHAR, "id": id, "clearOverrides": true})).unwrap();
        s.execute("text.editRange", &p).unwrap();
        s.execute("text.editRange", &json!({"id": id, "start": 0, "end": 0, "insert": "New"})).unwrap();
        assert_eq!(looks(&s, id), look(&[("New", 24.0, 20.0)]), "runs: {runs}");
    }
}

/// The characters of a paragraph that two threaded frames share take the paragraph style given to
/// the part in the second frame, in both frames.
#[test]
fn a_paragraph_shared_by_threaded_frames_follows_one_style() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running. ".repeat(3) + "\nSecond.";
    let area = json!({"width": 150, "height": 60});
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": area})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Body", "charAttrs": {"language": "tr"}, "attrs": {}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": b, "start": 0, "end": 0})).unwrap();
    let languages = |s: &Session, id| runs(s, id).into_iter().map(|r| (r.style.language, r.text.contains("Second"))).collect::<Vec<_>>();
    assert_eq!(languages(&s, a), [(Some("tr".to_string()), false)]);
    assert_eq!(languages(&s, b), [(Some("tr".to_string()), false), (None, true)]);
}

/// Clear Overrides on a paragraph that two threaded frames share clears the part in the other frame
/// too, but not that frame's other paragraphs.
#[test]
fn clearing_overrides_reaches_the_rest_of_a_paragraph_in_another_frame() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story = "First.\n".to_string() + &"The quick brown fox jumps over the lazy dog and keeps running. ".repeat(3);
    let area = json!({"width": 150, "height": 60});
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": area})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Body", "charAttrs": {"language": "tr"}, "attrs": {}})).unwrap();
    // "First." and "The", both in the first frame.
    for (start, end) in [(0, 6), (7, 10)] {
        s.execute("text.setRangeStyle", &json!({"id": a, "start": start, "end": end, "language": "de"})).unwrap();
    }
    let languages =
        |s: &Session, id| runs(s, id).into_iter().map(|r| (r.text.chars().take(3).collect(), r.style.language)).collect::<Vec<(String, _)>>();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": b, "clearOverrides": true})).unwrap();
    let of = |v: &[(&str, Option<&str>)]| v.iter().map(|(t, l)| (t.to_string(), l.map(str::to_string))).collect::<Vec<_>>();
    assert_eq!(languages(&s, a), of(&[("Fir", Some("de")), ("\n", None), ("The", Some("tr"))]));
    let rest = languages(&s, b);
    assert_eq!(rest.iter().map(|(_, l)| l.as_deref()).collect::<Vec<_>>(), [Some("tr")]);
}

/// The part of a shared paragraph that Clear Overrides restyles in the other frame is measured again,
/// also when the paragraph was in the style already and its text does not move between the frames.
#[test]
fn clearing_overrides_measures_the_other_frame_of_a_shared_paragraph() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running. ".repeat(3);
    let area = json!({"width": 150, "height": 60});
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": area})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Body", "charAttrs": {"baseline_shift": 2.0}, "attrs": {}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": a})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": b, "start": 0, "end": 3, "baselineShift": 40.0})).unwrap();
    let shifts = |s: &Session| runs(s, b).into_iter().map(|r| r.style.baseline_shift).collect::<Vec<_>>();
    assert_eq!(shifts(&s), [40.0, 2.0]);
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": a, "clearOverrides": true})).unwrap();
    assert_eq!(shifts(&s), [2.0]);
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(b)).unwrap().kind else { panic!("not text") };
    let mut measured = t.clone();
    refresh_bounds(&mut measured);
    assert!(measured.cached_ink.is_some());
    assert_eq!(t.cached_ink, measured.cached_ink);
}

/// Redefining the Normal paragraph style from type leaves it only the character attributes that
/// differ from what the Normal character style gives, which goes on to set the others. A font of
/// its own comes with its style and settings.
#[test]
fn a_redefined_normal_paragraph_style_leaves_the_rest_to_the_normal_character_style() {
    let (mut s, id) = session_with_text("One two");
    s.execute("paraStyle.new", &json!({"name": "Centered", "attrs": {"justify": "Center"}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Centered", "id": id})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA), json!({}));
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 7, "size": 20.0})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA), json!({"size": 20.0}));
    s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": {"size": 9.0, "tracking": 30.0}})).unwrap();
    assert_eq!(looks(&s, id), look(&[("One two", 20.0, 30.0)]));
    let new = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "New"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(looks(&s, new), look(&[("New", 20.0, 30.0)]));

    let family = CharStyle { font_family: "Other Family".into(), ..CharStyle::default() };
    let axes = CharStyle { font_axes: [("wght".to_string(), 700.0)].into_iter().collect(), ..CharStyle::default() };
    for other in [family, axes] {
        let kept = differing_chars(char_attrs(&other), &char_attrs(&CharStyle::default()));
        let keys: std::collections::BTreeSet<_> = kept.keys().map(String::as_str).collect();
        assert_eq!(keys, std::collections::BTreeSet::from(["fontAxes", "font_family", "font_style", "font_version"]));
    }
}

/// The language and the Character Alignment that new type gets without a style, from the document,
/// the preferences or the interface, are not the type's own: a redefined Normal paragraph style
/// leaves them out, and one made from type in a character style that sets a language gives the
/// document's.
#[test]
fn a_redefined_normal_paragraph_style_leaves_out_what_new_type_gets_without_a_style() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.prefs.hyphenation_language = "German".into();
    s.ui_language = Some("ja".into());
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "One two"})).unwrap()["id"].as_u64().unwrap();
    let style = runs(&s, id)[0].style.clone();
    assert_eq!((style.language.as_deref(), style.char_align), (Some("de"), vectorcraft_doc::CharAlign::EmBoxCenter));
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA), json!({}));
    // Type set otherwise gives the style its own, in which new type then is.
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 7, "charAlign": "romanBaseline", "language": "en-US"})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA), json!({"charAlign": "romanBaseline", "language": null}));
    let new = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "New"})).unwrap()["id"].as_u64().unwrap();
    let style = runs(&s, new)[0].style.clone();
    assert_eq!((style.language, style.char_align), (None, vectorcraft_doc::CharAlign::RomanBaseline));

    let (mut s, id) = session_with_text("One two");
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    s.execute("charStyle.new", &json!({"name": "French", "attrs": {"language": "fr"}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "French", "id": id})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA), json!({}));
    s.execute("paraStyle.new", &json!({"name": "Body", "id": id})).unwrap();
    assert_eq!(given(&s, "Body")["language"], json!("de"));
}

/// The language and Character Alignment of the first run of type object `id`.
fn language_and_align(s: &Session, id: u64) -> (Option<String>, vectorcraft_doc::CharAlign) {
    let style = runs(s, id)[0].style.clone();
    (style.language, style.char_align)
}

/// A document made with German as the default language in a Japanese interface: new type "One two",
/// and paragraph style Body (French, aligned to the ICF box top).
fn german_japanese_session() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.prefs.hyphenation_language = "German".into();
    s.ui_language = Some("ja".into());
    let body = json!({"name": "Body", "attrs": {}, "charAttrs": {"language": "fr", "charAlign": "icfTop"}});
    s.execute("paraStyle.new", &body).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "One two"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(language_and_align(&s, id), made_with());
    (s, id)
}

/// What new type of [`german_japanese_session`] has.
fn made_with() -> (Option<String>, vectorcraft_doc::CharAlign) {
    (Some("de".into()), vectorcraft_doc::CharAlign::EmBoxCenter)
}

/// What Body of [`german_japanese_session`] gives.
fn body_gives() -> (Option<String>, vectorcraft_doc::CharAlign) {
    (Some("fr".into()), vectorcraft_doc::CharAlign::IcfTop)
}

/// The default language of the preferences and the alignment of a Japanese interface are not
/// overrides: a paragraph style's replace them, on type on a path too, and a style without them gives
/// them back, also after the preference and the interface changed. Undo restores them.
#[test]
fn a_paragraph_style_replaces_the_language_and_alignment_nobody_set() {
    let (mut s, id) = german_japanese_session();
    let path = s.execute("path.create", &json!({"d": "M 10 200 L 400 200"})).unwrap()["id"].clone();
    let on_path = json!({"path": path, "mode": "onPath", "text": "Along"});
    let on_path = s.execute("text.createInPath", &on_path).unwrap()["id"].as_u64().unwrap();
    for id in [id, on_path] {
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
        assert_eq!(language_and_align(&s, id), body_gives());
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(language_and_align(&s, on_path), made_with());
    s.prefs.hyphenation_language = "Turkish".into();
    s.ui_language = Some("en".into());
    s.execute("paraStyle.apply", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(language_and_align(&s, id), made_with());
}

/// A language and an alignment set by hand stay when a paragraph style is applied, also when they are
/// the ones that the type was made with. Clear Overrides gives the style's.
#[test]
fn a_language_and_alignment_set_by_hand_are_overrides() {
    for (language, align) in [("de", vectorcraft_doc::CharAlign::EmBoxCenter), ("tr", vectorcraft_doc::CharAlign::EmBoxTop)] {
        for ranged in [false, true] {
            let (mut s, id) = german_japanese_session();
            if ranged {
                let set = json!({"id": id, "start": 0, "end": 7, "language": language, "charAlign": align});
                s.execute("text.setRangeStyle", &set).unwrap();
            } else {
                s.execute("text.setFormat", &json!({"ids": [id], "language": language, "charAlign": align})).unwrap();
            }
            s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
            assert_eq!(language_and_align(&s, id), (Some(language.to_string()), align), "ranged: {ranged}");
            s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "clearOverrides": true})).unwrap();
            assert_eq!(language_and_align(&s, id), body_gives(), "ranged: {ranged}");
        }
    }
}

/// The language and the alignment chosen for new type with no type selected are overrides, also when
/// new type has the same ones from the preferences and the interface. They stay when another setting
/// is chosen. A setting chosen alone leaves them to the styles, and `reset` does again.
#[test]
fn a_language_and_alignment_chosen_for_new_type_are_overrides() {
    let (mut s, _) = german_japanese_session();
    let choose = |s: &mut Session, p: Value| s.execute("text.newTypeStyle", &p).unwrap()["attrs"].clone();
    // New type on a path and as point type, made with `attrs`, once Body is applied to it.
    let styled = |s: &mut Session, attrs: &Value, clear: bool| {
        let path = s.execute("path.create", &json!({"d": "M 10 200 L 400 200"})).unwrap()["id"].clone();
        let on_path = json!({"path": path, "mode": "onPath", "text": "Along", "attrs": attrs});
        let point = json!({"x": 10, "y": 90, "text": "Point", "attrs": attrs});
        [("text.createInPath", on_path), ("text.create", point)].map(|(command, p)| {
            let id = s.execute(command, &p).unwrap()["id"].as_u64().unwrap();
            assert_eq!(language_and_align(s, id), made_with(), "{command}");
            s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "clearOverrides": clear})).unwrap();
            language_and_align(s, id)
        })
    };
    let tracking = choose(&mut s, json!({"tracking": 50}));
    assert_eq!(tracking, json!({"tracking": 50.0}));
    assert_eq!(styled(&mut s, &tracking, false), [body_gives(), body_gives()]);

    let chosen = json!({"language": "de", "charAlign": "emBoxCenter"});
    assert_eq!(choose(&mut s, json!({"reset": true, "language": "German", "charAlign": "emBoxCenter"})), chosen);
    assert_eq!(choose(&mut s, json!({"tracking": 50})), json!({"language": "de", "charAlign": "emBoxCenter", "tracking": 50.0}));
    assert_eq!(styled(&mut s, &chosen, false), [made_with(), made_with()]);
    assert_eq!(styled(&mut s, &chosen, true), [body_gives(), body_gives()]);
    // One of them alone leaves the other to the style.
    let language = choose(&mut s, json!({"reset": true, "language": "de"}));
    assert_eq!(language, json!({"language": "de"}));
    let mixed = (made_with().0, body_gives().1);
    assert_eq!(styled(&mut s, &language, false), [mixed.clone(), mixed]);
    assert_eq!(choose(&mut s, json!({"reset": true})), json!({}));

    // What [Normal Paragraph Style] gives is a style's own, so choosing it keeps nothing.
    s.execute("paraStyle.setAttrs", &json!({"name": NORMAL_PARA, "charAttrs": chosen})).unwrap();
    assert_eq!(choose(&mut s, chosen), json!({}));
}

/// English: USA is the default language, so it follows a style like any attribute at its default,
/// also when it was chosen for new type or set on the type.
#[test]
fn english_usa_follows_a_style_whoever_set_it() {
    let (mut s, _) = german_japanese_session();
    s.prefs.hyphenation_language = "English: USA".into();
    let chosen = s.execute("text.newTypeStyle", &json!({"language": "en-US"})).unwrap()["attrs"].clone();
    assert_eq!(chosen, json!({}));
    for set in [false, true] {
        let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Three", "attrs": chosen})).unwrap()["id"].as_u64().unwrap();
        if set {
            s.execute("text.setFormat", &json!({"ids": [id], "language": "en-US"})).unwrap();
        }
        assert_eq!(language_and_align(&s, id).0, None, "set: {set}");
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
        assert_eq!(language_and_align(&s, id).0, body_gives().0, "set: {set}");
    }
}

/// A language set on a part of the type, then on all of it, leaves one run: nothing keeps the parts
/// apart anymore. So does a size set on all of the type. Setting on all of it what it has joins
/// nothing and is no undo step.
#[test]
fn setting_all_of_the_type_joins_the_runs_it_makes_equal() {
    let texts = |s: &Session, id: u64| runs(s, id).into_iter().map(|r| r.text).collect::<Vec<_>>();
    for (part, command, whole) in
        [(json!({"language": "de"}), "text.setFormat", json!({"language": "de"})), (json!({"size": 30.0}), "text.setStyle", json!({"size": 20.0}))]
    {
        let (mut s, id) = german_japanese_session();
        let mut set = json!({"id": id, "start": 0, "end": 3});
        set.as_object_mut().unwrap().extend(part.as_object().unwrap().clone());
        s.execute("text.setRangeStyle", &set).unwrap();
        assert_eq!(texts(&s, id), ["One", " two"], "{part}");
        let mut all = json!({"ids": [id]});
        all.as_object_mut().unwrap().extend(whole.as_object().unwrap().clone());
        s.execute(command, &all).unwrap();
        assert_eq!(texts(&s, id), ["One two"], "{whole}");
        // Two equal runs, as a file can have them.
        let first = runs(&s, id)[0].clone();
        let two = ["One", " two"].map(|text| vectorcraft_doc::TextRun { text: text.into(), ..first.clone() });
        let t = text_mut(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), NodeId(id)).unwrap();
        t.runs = two.to_vec();
        refresh_bounds(t);
        let steps = undo_len(&s);
        s.execute(command, &all).unwrap();
        assert_eq!((texts(&s, id), undo_len(&s)), (vec!["One".to_string(), " two".into()], steps), "{whole}");
    }
}

/// A saved file keeps which type has values that nobody set. In a file without that record, a
/// language that is not the document's is an override.
#[test]
fn a_reopened_document_keeps_what_nobody_set() {
    let (mut s, made) = german_japanese_session();
    let by_hand = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "By hand"})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [by_hand], "language": "de", "charAlign": "emBoxCenter"})).unwrap();
    let saved = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    let mut unmarked = Document::clone(&s.doc().unwrap().doc);
    for r in &mut text_mut(&mut unmarked, NodeId(made)).unwrap().runs {
        r.style.new_type = Default::default();
    }
    for (file, of_made) in [(saved, body_gives()), (vectorcraft_format::save_file(&unmarked), made_with())] {
        let mut s = Session::new();
        s.add_document(vectorcraft_format::load(&file).unwrap(), None);
        s.execute("paraStyle.apply", &json!({"name": "Body", "ids": [made, by_hand]})).unwrap();
        assert_eq!([made, by_hand].map(|id| language_and_align(&s, id)), [of_made, made_with()]);
    }
}

/// A character style, applied or redefined, and a redefined Normal style replace the language and
/// alignment that nobody set. They come back when a redefined style no longer sets them, and with
/// Clear Overrides. A style applied without it leaves them as the other attributes it does not set.
#[test]
fn a_character_style_replaces_the_language_and_alignment_nobody_set() {
    let (mut s, id) = german_japanese_session();
    let given = json!({"language": "fr", "charAlign": "icfTop"});
    let define = |s: &mut Session, name: &str, attrs: Value| {
        s.execute("charStyle.setAttrs", &json!({"name": name, "attrs": attrs})).unwrap();
        language_and_align(s, id)
    };
    assert_eq!(define(&mut s, NORMAL_CHAR, given.clone()), body_gives());
    assert_eq!(define(&mut s, NORMAL_CHAR, json!({})), made_with());
    s.execute("charStyle.new", &json!({"name": "Emphasis", "attrs": {"tracking": 50.0}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Emphasis", "id": id})).unwrap();
    assert_eq!(language_and_align(&s, id), made_with());
    assert_eq!(define(&mut s, "Emphasis", given.clone()), body_gives());
    assert_eq!(define(&mut s, "Emphasis", json!({"tracking": 20.0})), made_with());
    s.execute("text.setStyle", &json!({"ids": [id], "tracking": 70.0})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Emphasis", "id": id, "clearOverrides": true})).unwrap();
    assert_eq!(language_and_align(&s, id), made_with());
    assert_eq!(runs(&s, id)[0].style.tracking, 20.0);
    assert_eq!(define(&mut s, "Emphasis", given), body_gives());
    for (clear, look) in [(false, body_gives()), (true, made_with())] {
        s.execute("charStyle.apply", &json!({"name": NORMAL_CHAR, "id": id, "clearOverrides": clear})).unwrap();
        assert_eq!(language_and_align(&s, id), look, "clear: {clear}");
    }
}

/// A redefined character style or Normal style that sets a language reaches type in the document's
/// language, and gives that language back when it no longer sets one.
#[test]
fn a_redefined_character_style_reaches_type_in_the_documents_language() {
    for name in [NORMAL_CHAR, "Emphasis"] {
        let (mut s, id) = session_with_text("One two");
        s.execute("document.setup", &json!({"language": "German"})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id], "language": "de"})).unwrap();
        s.execute("charStyle.new", &json!({"name": "Emphasis", "attrs": {"tracking": 50.0}})).unwrap();
        s.execute("charStyle.apply", &json!({"name": name, "id": id})).unwrap();
        for (attrs, language) in [(json!({"language": "fr"}), "fr"), (json!({"tracking": 20.0}), "de")] {
            s.execute("charStyle.setAttrs", &json!({"name": name, "attrs": attrs})).unwrap();
            assert_eq!(language_and_align(&s, id).0.as_deref(), Some(language), "{name}");
        }
    }
}

/// Clear Overrides leaves type in the document's language where no style sets one.
#[test]
fn clearing_character_overrides_keeps_the_documents_language() {
    let (mut s, id) = session_with_text("One two");
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "de"})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "tracking": 70.0})).unwrap();
    s.execute("charStyle.apply", &json!({"name": NORMAL_CHAR, "id": id, "clearOverrides": true})).unwrap();
    let style = runs(&s, id)[0].style.clone();
    assert_eq!((style.language.as_deref(), style.tracking), (Some("de"), 0.0));
}

/// Clear Overrides leaves type in English: USA in a German document as it is, for a character style
/// as for a paragraph style. Type that a style put in English: USA takes the document's language.
#[test]
fn clearing_overrides_keeps_the_default_language() {
    for (command, name) in [("charStyle.apply", NORMAL_CHAR), ("charStyle.apply", "Emphasis"), ("paraStyle.apply", NORMAL_PARA)] {
        let (mut s, id) = session_with_text("One two");
        s.execute("document.setup", &json!({"language": "German"})).unwrap();
        s.execute("charStyle.new", &json!({"name": "Emphasis", "attrs": {"tracking": 50.0}})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id], "language": "en-US"})).unwrap();
        s.execute("text.setStyle", &json!({"ids": [id], "tracking": 70.0})).unwrap();
        s.execute(command, &json!({"name": name, "id": id, "clearOverrides": true})).unwrap();
        assert_eq!(language_and_align(&s, id).0, None, "{command} {name}");
    }
    let (mut s, id) = session_with_text("One two");
    s.execute("document.setup", &json!({"language": "German"})).unwrap();
    s.execute("charStyle.new", &json!({"name": "American", "attrs": {"language": null}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "American", "id": id})).unwrap();
    assert_eq!(language_and_align(&s, id).0, None);
    s.execute("charStyle.apply", &json!({"name": NORMAL_CHAR, "id": id, "clearOverrides": true})).unwrap();
    assert_eq!(language_and_align(&s, id).0.as_deref(), Some("de"));
}

/// The alignment that a journal notes for new type is still the interface's in a replay, whatever
/// the interface there; one that the command gave is the type's own. No style sets the record itself.
#[test]
fn a_noted_alignment_follows_a_style_in_a_replay() {
    use vectorcraft_doc::CharAlign::{EmBoxCenter, IcfTop};
    for (noted, after) in [(true, IcfTop), (false, EmBoxCenter)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": {"charAlign": "icfTop"}})).unwrap();
        let mut p = json!({"x": 10, "y": 50, "text": "One two", "charAlign": "emBoxCenter"});
        if noted {
            p["charAlignFromInterface"] = json!(true);
        }
        let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
        assert_eq!(language_and_align(&s, id).1, EmBoxCenter);
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
        assert_eq!(language_and_align(&s, id).1, after, "noted: {noted}");
        let refused = s.execute("charStyle.new", &json!({"name": "Mark", "attrs": {"newType": {"language": "de"}}}));
        assert!(refused.unwrap_err().to_string().contains("unknown attribute `newType`"));
    }
}

/// `charAlignFromInterface: false` makes the alignment of a Japanese interface the type's own, also
/// in a replay of the journal's entry in another interface language. Left out, it follows a style.
#[test]
fn the_alignment_of_the_interface_can_be_the_types_own() {
    use vectorcraft_doc::CharAlign::{EmBoxCenter, IcfTop};
    for (own, after) in [(false, IcfTop), (true, EmBoxCenter)] {
        let mut p = json!({"x": 10, "y": 90, "text": "Three"});
        if own {
            p["charAlignFromInterface"] = json!(false);
        }
        for interface in ["ja", "en"] {
            let (mut s, _) = german_japanese_session();
            s.ui_language = Some(interface.into());
            let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
            p = s.journal.last().unwrap().1.clone();
            assert_eq!(language_and_align(&s, id).1, EmBoxCenter, "{interface}");
            s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
            assert_eq!(language_and_align(&s, id).1, after, "own: {own}, {interface}");
        }
    }
}

/// The Roman baseline is the default alignment, so it follows a style also when it was given and
/// when `charAlignFromInterface` is false.
#[test]
fn a_roman_baseline_follows_a_style_whoever_set_it() {
    use vectorcraft_doc::CharAlign::{IcfTop, RomanBaseline};
    for set in [json!({}), json!({"charAlignFromInterface": false}), json!({"charAlign": "romanBaseline"})] {
        let (mut s, _) = german_japanese_session();
        s.ui_language = Some("en".into());
        let mut p = json!({"x": 10, "y": 90, "text": "Three"});
        p.as_object_mut().unwrap().extend(set.as_object().unwrap().clone());
        let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
        assert_eq!(language_and_align(&s, id).1, RomanBaseline, "{set}");
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
        assert_eq!(language_and_align(&s, id).1, IcfTop, "{set}");
    }
}

/// New type gets the Roman baseline it is given, not the alignment of a redefined Normal style. It is
/// then an override: another paragraph style leaves it, and Clear Overrides gives the style's.
#[test]
fn a_given_roman_baseline_wins_over_the_normal_style() {
    use vectorcraft_doc::CharAlign::{EmBoxTop, IcfTop, RomanBaseline};
    let (mut s, _) = german_japanese_session();
    s.execute("paraStyle.edit", &json!({"name": NORMAL_PARA, "to": NORMAL_PARA, "charAttrs": {"charAlign": "emBoxTop"}})).unwrap();
    let create = |s: &mut Session, set: Value| {
        let mut p = json!({"x": 10, "y": 90, "text": "Three"});
        p.as_object_mut().unwrap().extend(set.as_object().unwrap().clone());
        s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap()
    };
    let left_out = create(&mut s, json!({}));
    assert_eq!(language_and_align(&s, left_out).1, EmBoxTop);
    let id = create(&mut s, json!({"charAlign": "romanBaseline"}));
    assert_eq!(language_and_align(&s, id).1, RomanBaseline);
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    assert_eq!(language_and_align(&s, id).1, RomanBaseline);
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "clearOverrides": true})).unwrap();
    assert_eq!(language_and_align(&s, id).1, IcfTop);
}

/// Type in a character style that sets a language and a Character Alignment gives a paragraph style
/// what new type has without that style, from the preferences and the interface too, unless a
/// paragraph style sets them.
#[test]
fn a_paragraph_style_made_from_styled_type_takes_the_preferences_language() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.prefs.hyphenation_language = "German".into();
    s.ui_language = Some("ja".into());
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "One two"})).unwrap()["id"].as_u64().unwrap();
    s.execute("charStyle.new", &json!({"name": "French", "attrs": {"language": "fr", "charAlign": "romanBaseline"}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "French", "id": id})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": NORMAL_PARA, "id": id})).unwrap();
    assert_eq!(given(&s, NORMAL_PARA), json!({}));
    s.execute("paraStyle.new", &json!({"name": "Body", "id": id})).unwrap();
    assert_eq!(given(&s, "Body")["language"], json!("de"));
    assert_eq!(given(&s, "Body")["charAlign"], json!("emBoxCenter"));
    // The default language that a paragraph style sets is that style's.
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "charAttrs": {"language": null}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Copy", "id": id})).unwrap();
    assert_eq!(given(&s, "Copy")["language"], Value::Null);
}

/// The Eyedropper, picking paragraph attributes only, puts type in the picked paragraph style with
/// its character attributes; overrides stay.
#[test]
fn an_eyedropper_pick_of_a_paragraph_style_brings_its_character_attributes() {
    for highlighted in [false, true] {
        let (mut s, id) = styled_session();
        let source = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "Source"})).unwrap()["id"].as_u64().unwrap();
        s.execute("paraStyle.apply", &json!({"name": "Body", "id": source})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        if highlighted {
            // "One", in the first paragraph.
            s.select_tool("type", Default::default()).unwrap();
            s.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
            s.set_tool_option("select", &json!({"start": 0, "end": 3}));
        }
        let picks = json!({"appearance": false, "character": false, "paragraph": true});
        s.execute("appearance.copyFrom", &json!({"source": source, "apply": picks})).unwrap();
        let mut expected = vec![("One", 24.0, 50.0), ("\n", 24.0, 20.0), ("Two", 30.0, 20.0), ("\nThree", 24.0, 20.0)];
        if highlighted {
            expected.truncate(2);
            expected.extend([("Two", 30.0, 0.0), ("\nThree", 12.0, 0.0)]);
        }
        assert_eq!(looks(&s, id), look(&expected), "highlighted: {highlighted}");
        let names: Vec<_> = paras(&s, id).into_iter().map(|p| p.style_name).collect();
        let body = Some("Body".to_string());
        assert_eq!(names, if highlighted { vec![body, None, None] } else { vec![body; 3] });
    }
}

/// Text whose character style no longer sets a font goes back to the paragraph style's font with
/// that font's Variable Font settings.
#[test]
fn text_back_in_its_paragraph_styles_font_has_that_fonts_settings() {
    let (mut s, id) = session_with_text("One two");
    let chars = json!({"font_family": "Paragraph Sans", "font_style": "Regular", "fontAxes": {"wght": 500.0}});
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": chars})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    s.execute("charStyle.new", &json!({"name": "Emphasis", "attrs": {"font_family": "Emphasis Serif"}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Emphasis", "id": id, "start": 0, "end": 3})).unwrap();
    let fonts = |s: &Session| runs(s, id).into_iter().map(|r| (r.text, r.style.font_family, r.style.font_axes.len())).collect::<Vec<_>>();
    let of = |v: &[(&str, &str, usize)]| v.iter().map(|(t, f, n)| (t.to_string(), f.to_string(), *n)).collect::<Vec<_>>();
    assert_eq!(fonts(&s), of(&[("One", "Emphasis Serif", 0), (" two", "Paragraph Sans", 1)]));
    s.execute("charStyle.setAttrs", &json!({"name": "Emphasis", "attrs": {}})).unwrap();
    assert_eq!(fonts(&s), of(&[("One", "Paragraph Sans", 1), (" two", "Paragraph Sans", 1)]));
    // Settings the Normal style gives its own font are not for this one.
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "charAttrs": {"font_family": "Paragraph Sans"}})).unwrap();
    assert_eq!(fonts(&s), of(&[("One", "Paragraph Sans", 0), (" two", "Paragraph Sans", 0)]));
    s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": {"fontAxes": {"wght": 300.0}}})).unwrap();
    assert_eq!(fonts(&s), of(&[("One", "Paragraph Sans", 0), (" two", "Paragraph Sans", 0)]));
}

/// The Variable Font settings of [Normal Paragraph Style] are for the font [Normal Character Style]
/// gives: a paragraph style that names a font itself has them while the two are the same, also when
/// a new definition of the Normal character style changes that. Without the change to the settings
/// in `update_users` the type keeps those it had.
#[test]
fn redefining_the_normal_font_moves_the_settings_of_paragraph_styles_that_name_it() {
    let (mut s, id) = session_with_text("One");
    let normal = |s: &mut Session, family: &str| {
        s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": {"font_family": family}})).unwrap();
        runs(s, id)[0].style.font_axes.get("wght").copied()
    };
    normal(&mut s, "Lead");
    s.execute("paraStyle.setAttrs", &json!({"name": NORMAL_PARA, "charAttrs": {"fontAxes": {"wght": 500.0}}})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Same", "attrs": {}, "charAttrs": {"font_family": "Lead"}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Same", "id": id})).unwrap();
    assert_eq!(runs(&s, id)[0].style.font_axes.get("wght"), Some(&500.0));
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 1, "end": 3, "font": "Third"})).unwrap();
    let third = runs(&s, id)[1].style.clone();
    assert_eq!(third.font_family, "Third");
    assert_eq!(normal(&mut s, "Other"), None);
    assert_eq!(normal(&mut s, "Lead"), Some(500.0));
    assert_eq!(runs(&s, id)[1].style, third, "type in a font of its own keeps what it has");
}

/// A character style that names the font of the paragraph style, or of the Normal character style
/// where no paragraph style sets a font, brings text set in another font back to it with that
/// font's Variable Font settings, version and PostScript name, without Clear Overrides too. Settings
/// it sets itself and those of text already in the font stay.
#[test]
fn a_character_style_brings_text_back_to_the_font_under_it_with_its_settings() {
    let font = json!({"font_family": "Under Sans", "fontAxes": {"wght": 300.0}, "font_version": "1.0", "font_postscript": "UnderSans-Custom"});
    for paragraph in [false, true] {
        for clear in [false, true] {
            let (mut s, id) = session_with_text("One two");
            if paragraph {
                s.execute("paraStyle.setAttrs", &json!({"name": NORMAL_PARA, "charAttrs": font})).unwrap();
            } else {
                s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": font})).unwrap();
            }
            s.execute("charStyle.new", &json!({"name": "Back", "attrs": {"font_family": "Under Sans"}})).unwrap();
            s.execute("charStyle.new", &json!({"name": "Heavy", "attrs": {"font_family": "Under Sans", "fontAxes": {"wght": 800.0}}})).unwrap();
            let mut apply = |name: &str, family: &str| {
                let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("text") };
                for r in &mut t.runs {
                    r.style.font_family = family.into();
                    r.style.font_axes = [("wght".to_string(), 650.0)].into();
                    (r.style.font_version, r.style.font_postscript) = (Some("9.0".into()), None);
                }
                s.execute("charStyle.apply", &json!({"name": name, "id": id, "clearOverrides": clear})).unwrap();
                let st = runs(&s, id)[0].style.clone();
                (st.font_family, st.font_axes.get("wght").copied(), st.font_version, st.font_postscript)
            };
            let of =
                |wght, version: &str, name: Option<&str>| ("Under Sans".to_string(), Some(wght), Some(version.to_string()), name.map(str::to_string));
            let case = format!("paragraph: {paragraph}, clear: {clear}");
            assert_eq!(apply("Back", "Other Serif"), of(300.0, "1.0", Some("UnderSans-Custom")), "{case}");
            assert_eq!(apply("Heavy", "Other Serif"), of(800.0, "1.0", Some("UnderSans-Custom")), "{case}");
            if !clear {
                assert_eq!(apply("Back", "Under Sans"), of(650.0, "9.0", None), "{case}");
            }
        }
    }
}

/// Applying the Normal style brings text to its paragraph style's font with that font's settings,
/// never with those Normal gives its own font.
#[test]
fn the_normal_style_leaves_a_paragraph_styles_font_its_own_settings() {
    for clear in [false, true] {
        let (mut s, id) = session_with_text("One two");
        let normal = json!({"font_family": "Under Sans", "fontAxes": {"wght": 300.0}, "font_postscript": "UnderSans-Custom"});
        s.execute("charStyle.setAttrs", &json!({"name": NORMAL_CHAR, "attrs": normal})).unwrap();
        let mut apply = |chars: Value| {
            s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": chars})).unwrap();
            s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "clearOverrides": true})).unwrap();
            s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "font": "Other Serif"})).unwrap();
            s.execute("charStyle.apply", &json!({"name": NORMAL_CHAR, "id": id, "clearOverrides": clear})).unwrap();
            let mut v: Vec<_> = runs(&s, id).into_iter().map(|r| (r.style.font_family, r.style.font_axes.len(), r.style.font_postscript)).collect();
            v.dedup();
            s.execute("paraStyle.delete", &json!({"name": "Body"})).unwrap();
            v
        };
        assert_eq!(apply(json!({"font_family": "Paragraph Sans"})), [("Paragraph Sans".to_string(), 0, None)], "clear: {clear}");
        let own = json!({"font_family": "Paragraph Serif", "fontAxes": {"wght": 500.0}});
        assert_eq!(apply(own), [("Paragraph Serif".to_string(), 1, None)], "clear: {clear}");
        // Settings without a font are for the font under them.
        let settings = json!({"fontAxes": {"wght": 500.0, "wdth": 90.0}});
        assert_eq!(apply(settings), [("Under Sans".to_string(), 2, Some("UnderSans-Custom".to_string()))], "clear: {clear}");
    }
}

/// Type in symbols, patterns, graph designs and brushes follows a paragraph style's character
/// attributes when the style changes.
#[test]
fn a_changed_paragraph_style_reaches_the_characters_of_embedded_art() {
    for container in ["symbol", "pattern", "graph", "brush"] {
        let mut s = embedded_style_session("para", container);
        assert_eq!(embedded_style(&s, container), (None, 12.0, Some("Body".to_string())), "{container}");
        let before = s.doc().unwrap().doc.clone();
        s.execute("paraStyle.edit", &json!({"name": "Body", "to": "Text", "charAttrs": {"size": 18.0}})).unwrap();
        assert_eq!(embedded_style(&s, container), (None, 18.0, Some("Text".to_string())), "{container}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "{container}");
    }
}

/// Changing a style goes through the document's type once, however many paragraphs use it: a
/// paragraph style's character attributes, its paragraph attributes and a character style alike.
#[test]
fn changing_a_style_goes_through_the_type_once() {
    for objects in [1, 40] {
        let (mut s, _) = styled_session();
        for i in 1..objects {
            s.execute("text.create", &json!({"x": 10, "y": 10 * i, "text": "Four\nFive\nSix"})).unwrap();
        }
        s.execute("select.all", &json!({})).unwrap();
        s.execute("paraStyle.apply", &json!({"name": "Body"})).unwrap();
        let bodies = s.execute("paraStyle.list", &json!({})).unwrap()["styles"][1]["uses"].clone();
        assert_eq!(bodies, json!(3 * objects), "every paragraph uses the style");
        for (command, params) in [
            ("paraStyle.setAttrs", json!({"name": "Body", "charAttrs": {"size": 18.0}})),
            ("paraStyle.setAttrs", json!({"name": "Body", "attrs": {"space_after": 9.0}})),
            ("paraStyle.setAttrs", json!({"name": "Body", "attrs": {"space_after": 3.0}, "charAttrs": {"tracking": 10.0}})),
            ("charStyle.setAttrs", json!({"name": NORMAL_CHAR, "attrs": {"size": 10.0}})),
            ("paraStyle.setAttrs", json!({"name": NORMAL_PARA, "attrs": {"space_before": 2.0}, "charAttrs": {"baseline_shift": 1.0}})),
        ] {
            let passes = PASSES.with(std::cell::Cell::get);
            s.execute(command, &params).unwrap();
            assert_eq!(PASSES.with(std::cell::Cell::get), passes + 1, "{objects} objects: {command} {params}");
        }
    }
}

/// A paragraph style made from type takes the character attributes of that type too. An attribute
/// that the type's character style sets stays with the character style.
#[test]
fn a_paragraph_style_made_from_type_takes_its_character_attributes() {
    let (mut s, id) = styled_session();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "size": 22.0})).unwrap();
    for (name, start, size) in [("Last", 8, 12.0), ("Styled", 0, 22.0), ("Plain", 4, 30.0)] {
        s.execute("paraStyle.new", &json!({"name": name, "id": id, "start": start})).unwrap();
        let chars = given(&s, name);
        assert_eq!((chars["size"].clone(), chars["tracking"].clone()), (json!(size), json!(0.0)), "{name}");
        assert_eq!(chars.get("style_name"), None, "{name}");
        // Applied to another paragraph, with its overrides cleared, it looks like the type it came from.
        s.execute("paraStyle.apply", &json!({"name": name, "id": id, "start": 8, "end": 8, "clearOverrides": true})).unwrap();
        assert_eq!(looks(&s, id).last().map(|(_, size, tracking)| (*size, *tracking)), Some((size, 0.0)), "{name}");
    }
    // Redefined from the type, and copied.
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 7, "size": 33.0})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": "Plain", "id": id, "start": 4})).unwrap();
    assert_eq!(given(&s, "Plain")["size"], 33.0);
    let copy = s.execute("paraStyle.duplicate", &json!({"name": "Plain"})).unwrap()["name"].as_str().unwrap().to_string();
    assert_eq!(given(&s, &copy), given(&s, "Plain"));
}

/// A paragraph style made or redefined at an empty last paragraph takes the look of type typed there:
/// not what the style of the paragraph before gives, but an attribute set on the break before it.
#[test]
fn a_style_made_in_an_empty_last_paragraph_takes_the_look_of_type_there() {
    let (mut s, id) = session_with_text("One\nTwo\n");
    s.execute("paraStyle.new", &json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 36.0}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id, "start": 4, "end": 7})).unwrap();
    // The break before the empty paragraph is in Body and has a tracking of its own.
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 7, "end": 8, "tracking": 70.0})).unwrap();
    assert_eq!(looks(&s, id), look(&[("One\n", 12.0, 0.0), ("Two", 36.0, 0.0), ("\n", 36.0, 70.0)]));
    s.execute("paraStyle.new", &json!({"name": "Last", "id": id, "start": 8})).unwrap();
    s.execute("paraStyle.new", &json!({"name": "Head", "attrs": {}, "charAttrs": {"size": 50.0}})).unwrap();
    s.execute("paraStyle.redefine", &json!({"name": "Head", "id": id, "start": 8})).unwrap();
    // An `end` before `start` leaves `start` where it is.
    s.execute("paraStyle.new", &json!({"name": "Back", "id": id, "start": 8, "end": 4})).unwrap();
    for name in ["Last", "Head", "Back"] {
        let given = given(&s, name);
        assert_eq!((&given["size"], &given["tracking"]), (&json!(12.0), &json!(70.0)), "{name}");
    }
    s.execute("text.editRange", &json!({"id": id, "start": 8, "end": 8, "insert": "Three"})).unwrap();
    let typed = runs(&s, id).pop().unwrap();
    assert!(typed.text.ends_with("Three"));
    assert_eq!((typed.style.size, typed.style.tracking), (12.0, 70.0), "type typed there has the same look");
}

/// Deleting a paragraph style leaves the look it gave.
#[test]
fn deleting_a_paragraph_style_keeps_the_look_of_its_characters() {
    let (mut s, id) = styled_session();
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    let before = looks(&s, id);
    s.execute("paraStyle.delete", &json!({"name": "Body"})).unwrap();
    assert_eq!(looks(&s, id), before);
    assert_eq!(before.last(), Some(&("\nThree".to_string(), 24.0, 20.0)));
}

/// `charAttrs` is checked as a character style's attributes are, and only paragraph styles take
/// it. A refused call changes nothing.
#[test]
fn paragraph_style_character_attributes_are_checked() {
    let (mut s, _) = styled_session();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let choice = json!({"ch": "S", "gid": 42, "font": "Test-Regular", "version": "1"});
    for (chars, why) in [
        (json!({"size": 5000.0}), "size"),
        (json!({"tracking": 20000.0}), "tracking"),
        (json!({"language": "Klingon"}), "unknown language"),
        (json!({"left_indent": 4.0}), "unknown attribute `left_indent`"),
        (json!({"glyphAlternate": choice}), "glyphAlternate"),
        (json!({"kerningBefore": 4.0}), "kerningBefore"),
        (json!([1]), "charAttrs must be an object"),
    ] {
        for (command, name) in [("paraStyle.new", "Other"), ("paraStyle.setAttrs", "Body"), ("paraStyle.edit", "Body")] {
            let mut p = json!({"name": name, "attrs": {}, "charAttrs": chars});
            // Only Edit renames.
            if command == "paraStyle.edit" {
                p["to"] = json!(name);
            }
            let e = s.execute(command, &p).unwrap_err().to_string();
            assert!(e.contains(why), "{command} {chars}: {e}");
        }
    }
    let e = s.execute("charStyle.new", &json!({"name": "Other", "attrs": {}, "charAttrs": {"size": 8.0}})).unwrap_err().to_string();
    assert!(e.contains("charAttrs"), "{e}");
    assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), (before, undo));
}

/// A paragraph style's character attributes are saved with the document and come in with Load
/// Paragraph Styles, checked as a character style's; one out of range skips its style. A style
/// that differs from the one here only in them is added under a free name.
#[test]
fn paragraph_style_character_attributes_are_saved_and_loaded() {
    let (mut src, id) = styled_session();
    src.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    let mut d = (*src.doc().unwrap().doc).clone();
    let reopened = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    assert_eq!(reopened.para_styles, d.para_styles);
    d.para_styles
        .push(TextStyleDef { char_attrs: json!({"tracking": 20000.0}).as_object().cloned().unwrap(), ..TextStyleDef::new("Wide", Map::new()) });
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&d, false));
    let load = json!({"dataBase64": data, "name": "Other.vectorcraft"});
    let (mut s, id) = session_with_text("Here");
    let r = s.execute("paraStyle.load", &load).unwrap();
    assert_eq!(r, json!({"added": ["Body"], "existing": [], "skipped": ["Wide"]}));
    assert_eq!(given(&s, "Body"), given(&src, "Body"));
    s.execute("paraStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
    assert_eq!(looks(&s, id), look(&[("Here", 24.0, 20.0)]));
    assert_eq!(s.execute("paraStyle.load", &load).unwrap()["existing"], json!(["Body"]), "the same style is not added again");
    s.execute("paraStyle.setAttrs", &json!({"name": "Body", "charAttrs": {"size": 8.0}})).unwrap();
    assert_eq!(s.execute("paraStyle.load", &load).unwrap()["added"], json!(["Body 2"]));
}

/// A loaded paragraph style that gives its characters a pattern brings the pattern, under the free
/// name it gets here.
#[test]
fn a_loaded_paragraph_style_brings_the_pattern_of_its_characters() {
    let painted = |size: f64| {
        let (mut s, id) = session_with_text("Dots");
        let square = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": size, "height": size})).unwrap()["id"].clone();
        s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [square]})).unwrap();
        (s, id)
    };
    let (mut src, id) = painted(10.0);
    src.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [id]})).unwrap();
    src.execute("paraStyle.new", &json!({"name": "Patterned", "id": id})).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&src.doc().unwrap().doc, false));
    let (mut s, id) = painted(30.0);
    s.execute("paraStyle.load", &json!({"dataBase64": data, "name": "Other.vectorcraft"})).unwrap();
    assert!(s.doc().unwrap().doc.pattern("Dots 2").is_some());
    s.execute("paraStyle.apply", &json!({"name": "Patterned", "id": id})).unwrap();
    assert!(matches!(&runs(&s, id)[0].style.fill, vectorcraft_color::Paint::Pattern { pattern, .. } if pattern == "Dots 2"));
}

/// With Dynamic Text's Block on, a leading that a paragraph style gives goes to the frame's line
/// gap, as one a character style gives does.
#[test]
fn a_paragraph_styles_leading_moves_the_line_gap_of_block_type() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let area = json!({"width": 300, "height": 400});
    let id = s.execute("text.create", &json!({"x": 40, "y": 40, "text": "BIG", "area": area})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let size = runs(&s, id)[0].style.size;
    s.execute("paraStyle.new", &json!({"name": "Open", "attrs": {}, "charAttrs": {"leading": size + 6.0}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Open", "id": id})).unwrap();
    let gap = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.area.line_gap,
        _ => panic!("not text"),
    };
    assert!((gap(&s) - 6.0).abs() < 1e-6, "line gap {}", gap(&s));
    s.execute("paraStyle.setAttrs", &json!({"name": "Open", "charAttrs": {"leading": size + 9.0}})).unwrap();
    assert!((gap(&s) - 9.0).abs() < 1e-6, "line gap {}", gap(&s));
}

/// The Eyedropper, picking paragraph attributes only, moves the line gap of Block type by the
/// leading of the picked paragraph style, on whole type objects and on highlighted type.
#[test]
fn an_eyedropper_pick_of_a_paragraph_styles_leading_moves_the_line_gap() {
    for highlighted in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let area = json!({"width": 300, "height": 400});
        let id = s.execute("text.create", &json!({"x": 40, "y": 40, "text": "BIG", "area": area})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("type.dynamicText", &json!({"on": true})).unwrap();
        let size = runs(&s, id)[0].style.size;
        s.execute("paraStyle.new", &json!({"name": "Open", "attrs": {}, "charAttrs": {"leading": size + 6.0}})).unwrap();
        let source = s.execute("text.create", &json!({"x": 400, "y": 500, "text": "Source"})).unwrap()["id"].as_u64().unwrap();
        s.execute("paraStyle.apply", &json!({"name": "Open", "id": source})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        if highlighted {
            s.select_tool("type", Default::default()).unwrap();
            s.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
            s.set_tool_option("select", &json!({"start": 0, "end": 3}));
        }
        let picks = json!({"appearance": false, "character": false, "paragraph": true});
        s.execute("appearance.copyFrom", &json!({"source": source, "apply": picks})).unwrap();
        assert_eq!(paras(&s, id)[0].style_name.as_deref(), Some("Open"), "highlighted: {highlighted}");
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
        assert!((t.area.line_gap - 6.0).abs() < 1e-6, "highlighted: {highlighted}, line gap {}", t.area.line_gap);
    }
}
