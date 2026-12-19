use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_text::{FontDb, test_fonts::named_copy};

fn text(session: &mut Session, id: u64) -> String {
    session.execute("text.getRange", &json!({"id": id})).unwrap()["text"].as_str().unwrap().to_owned()
}

fn missing_font_story(family: &str) -> (Session, [u64; 3], String) {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let story: String = (0..80).map(|i| format!("w{i:02}x ")).collect();
    let a = session
        .execute(
            "text.create",
            &json!({"x": 10, "y": 10, "text": story, "font": family, "size": 12,
        "area": {"width": 150, "height": 60}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = session.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    let c = session.execute("text.thread.add", &json!({"from": b, "rect": [300, 200, 150, 380]})).unwrap()["id"].as_u64().unwrap();
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.select_tool("type", Default::default()).unwrap();
    (session, [a, b, c], story)
}

fn supply_font(family: &str) {
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let font = named_copy(true, (family, "Regular", "Version 1.000", &postscript)).unwrap();
    assert_eq!(FontDb::global().add_font(font), 1);
}

fn refresh(session: &mut Session, family: &str) -> Value {
    let history = session.active().is_some().then(|| {
        session.doc_mut().unwrap().mark_saved();
        session.execute("document.inspect", &json!({})).unwrap()["history"].clone()
    });
    supply_font(family);
    let result = session.execute("text.rescanFonts", &json!({})).unwrap();
    if let Some(history) = history {
        assert!(!session.doc().unwrap().is_dirty(), "font refresh is not an edit");
        assert_eq!(session.execute("document.inspect", &json!({})).unwrap()["history"], history);
    }
    result
}

/// A missing font is supplied after the Type tool selected one word of a threaded story.
/// Changing only the available font must preserve the same characters and direction of selection.
#[test]
fn refreshing_fonts_keeps_the_selected_word_of_a_reflowed_story() {
    for (family, next_frame) in [("Refresh Selection Offset Sans", false), ("Refresh Selection Flow Sans", true)] {
        let (mut session, [a, b, c], story) = missing_font_story(family);
        let middle = text(&mut session, b);
        let word = if next_frame { middle.split_whitespace().last() } else { middle.split_whitespace().next() }.unwrap();
        let before = middle.find(word).unwrap();
        let (anchor, caret) = if next_frame { (before + word.len(), before) } else { (before, before + word.len()) };
        session.set_tool_option("textSelection", &json!({"editing": b, "anchor": anchor, "caret": caret}));

        let result = refresh(&mut session, family);
        assert!(result["warning"].is_null(), "an editable range has no warning");

        let (first, middle, last) = (text(&mut session, a), text(&mut session, b), text(&mut session, c));
        assert_eq!(first + &middle + &last, story, "refresh only changes layout");
        let (expected_frame, expected_text) = if next_frame { (c, &last) } else { (b, &middle) };
        let after = expected_text.find(word).expect("the test moves the word to a new position");
        assert!(next_frame || before != after, "the selected word must move within its frame");
        let (anchor, caret) = if next_frame { (after + word.len(), after) } else { (after, after + word.len()) };
        let options = session.tool_options();
        assert_eq!(options["editing"], expected_frame, "the edited frame must follow {word}");
        assert_eq!((&options["anchor"], &options["caret"]), (&json!(anchor), &json!(caret)), "the selection must follow {word}");
        let selected = session.execute("text.getRange", &json!({"id": expected_frame, "start": after, "end": after + word.len()})).unwrap();
        assert_eq!(selected["text"], word);
        assert!(session.execute("document.inspect", &json!({})).unwrap()["selection"].as_array().unwrap().contains(&json!(expected_frame)));
    }
}

/// A selection that spans two frames after reflow, or moves into locked text, cannot be edited
/// as one range by the Type tool. The old range must not be left pointing to unrelated text.
#[test]
fn refreshing_fonts_does_not_leave_a_wrong_selection_when_the_range_cannot_be_edited() {
    for (family, locked) in [("Refresh Selection Locked Sans", true), ("Refresh Selection Split Sans", false)] {
        let (mut session, [a, b, c], story) = missing_font_story(family);
        let middle = text(&mut session, b);
        let last = middle.split_whitespace().last().unwrap();
        let end = middle.find(last).unwrap() + last.len();
        let start = if locked { end - last.len() } else { 0 };
        if locked {
            session.execute("object.lock", &json!({"ids": [c]})).unwrap();
            session.execute("select.set", &json!({"ids": [b]})).unwrap();
        }
        session.set_tool_option("textSelection", &json!({"editing": b, "anchor": start, "caret": end}));
        let result = refresh(&mut session, family);
        let (first, middle, final_frame) = (text(&mut session, a), text(&mut session, b), text(&mut session, c));
        assert!(final_frame.contains(last), "the last selected word moved out of the middle frame");
        assert_eq!(first + &middle + &final_frame, story);
        assert!(session.tool_options()["editing"].is_null(), "an unrepresentable type selection ends editing");
        assert_eq!(session.execute("document.inspect", &json!({})).unwrap()["selection"], json!([]));
        assert_eq!(result["warning"], "The selected characters moved to another frame when the fonts changed. Select them again.");
        if let Ok(result) = session.execute("type.changeCase", &json!({"case": "upper"})) {
            assert_eq!(result["ids"], json!([]));
        }
        assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
    }
}

#[test]
fn refreshing_fonts_keeps_the_whole_story_selected_after_select_all() {
    let family = "Refresh Selection Whole Story Sans";
    let (mut session, frames, story) = missing_font_story(family);
    session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": 0, "caret": 0}));
    session.execute("select.all", &json!({})).unwrap();
    assert_eq!(session.tool_options()["story"], json!(frames));
    let result = refresh(&mut session, family);
    assert!(result["warning"].is_null(), "the whole story stays selected");
    assert_eq!(session.tool_options()["story"], json!(frames));
    assert_eq!(frames.iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
}

#[test]
fn refreshing_fonts_keeps_the_caret_at_the_same_character_in_the_story() {
    let family = "Refresh Selection Caret Sans";
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().last().unwrap();
    let before = middle.find(word).unwrap() + 2;
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": before, "caret": before}));
    let result = refresh(&mut Session::new(), family);
    assert!(result["warning"].is_null());
    session.poll_fonts();
    let last = text(&mut session, c);
    let after = last.find(word).expect("the word flows to the last frame") + 2;
    let options = session.tool_options();
    assert_eq!(options["editing"], c);
    assert_eq!((&options["anchor"], &options["caret"]), (&json!(after), &json!(after)));
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
}

#[test]
fn refreshing_fonts_keeps_the_type_range_held_by_the_eyedropper() {
    let family = "Refresh Selection Eyedropper Sans";
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().next().unwrap();
    let before = middle.find(word).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": before + word.len(), "caret": before}));
    session.select_tool("eyedropper", Default::default()).unwrap();
    assert_eq!(session.tool_options()["editing"], b, "the Eyedropper holds the Type range");
    let result = refresh(&mut session, family);
    assert!(result["warning"].is_null());
    let after = text(&mut session, b).find(word).expect("the word still fits in the middle frame");
    assert_ne!(before, after);
    let options = session.tool_options();
    assert_eq!(options["editing"], b);
    assert_eq!((&options["anchor"], &options["caret"]), (&json!(after + word.len()), &json!(after)));
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
}

#[test]
fn a_lost_font_reflow_range_is_cleared_before_the_next_batch_step() {
    let family = "Refresh Selection Batch Sans";
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().last().unwrap();
    let start = middle.find(word).unwrap();
    session.execute("object.lock", &json!({"ids": [c]})).unwrap();
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": start, "caret": start + word.len()}));
    supply_font(family);
    let result = session
        .execute(
            "command.batch",
            &json!({"commands": [
                {"command": "text.rescanFonts", "params": {}},
                {"command": "tool.setOption", "params": {"tool": "type"}}
            ]}),
        )
        .unwrap();
    assert_eq!(result["results"][0]["warning"], "The selected characters moved to another frame when the fonts changed. Select them again.");
    assert!(result["results"][1]["editing"].is_null(), "the next step cannot act on the old range");
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
}
