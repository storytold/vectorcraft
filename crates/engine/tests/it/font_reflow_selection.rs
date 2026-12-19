use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_text::{FontDb, test_fonts::named_copy};

fn text(session: &mut Session, id: u64) -> String {
    session.execute("text.getRange", &json!({"id": id})).unwrap()["text"].as_str().unwrap().to_owned()
}

/// A missing font is supplied after the Type tool selected one word of a threaded story.
/// Changing only the available font must preserve the same characters and direction of selection.
#[test]
fn refreshing_fonts_keeps_the_selected_word_of_a_reflowed_story() {
    for (family, next_frame) in [("Refresh Selection Offset Sans", false), ("Refresh Selection Flow Sans", true)] {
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
        let middle = text(&mut session, b);
        let word = if next_frame { middle.split_whitespace().last() } else { middle.split_whitespace().next() }.unwrap();
        let before = middle.find(word).unwrap();
        session.execute("select.set", &json!({"ids": [b]})).unwrap();
        session.select_tool("type", Default::default()).unwrap();
        let (anchor, caret) = if next_frame { (before + word.len(), before) } else { (before, before + word.len()) };
        session.set_tool_option("textSelection", &json!({"editing": b, "anchor": anchor, "caret": caret}));

        let postscript = format!("{}-Regular", family.replace(' ', ""));
        let font = named_copy(true, (family, "Regular", "Version 1.000", &postscript)).unwrap();
        assert_eq!(FontDb::global().add_font(font), 1);
        session.execute("text.rescanFonts", &json!({})).unwrap();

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
