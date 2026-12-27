use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::documentfonts::{Search, SearchClock, apply, looked_in_current_folder, set_search_clock};
use vectorcraft_text::{FontDb, test_fonts::named_copy};

fn text(session: &mut Session, id: u64) -> String {
    session.execute("text.getRange", &json!({"id": id})).unwrap()["text"].as_str().unwrap().to_owned()
}

fn missing_font_story(family: &str) -> (Session, [u64; 3], String) {
    missing_font_story_with_middle(family, [300.0, 10.0, 150.0, 60.0])
}

fn missing_font_story_with_middle(family: &str, middle_rect: [f64; 4]) -> (Session, [u64; 3], String) {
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
    let b = session.execute("text.thread.add", &json!({"from": a, "rect": middle_rect})).unwrap()["id"].as_u64().unwrap();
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
fn check_reflowed_word(family: &str, next_frame: bool) {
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

#[test]
fn refreshing_fonts_keeps_the_selected_word_at_its_new_offset() {
    check_reflowed_word("Refresh Selection Offset Sans", false);
}

#[test]
fn refreshing_fonts_follows_the_backward_selection_into_another_frame() {
    check_reflowed_word("Refresh Selection Flow Sans", true);
}

/// A selection that spans two frames after reflow, or moves into locked text, cannot be edited
/// as one range by the Type tool. The old range must not be left pointing to unrelated text.
fn check_uneditable_range(family: &str, locked: bool) {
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
    assert_eq!(result["warning"], "The selected characters moved to another frame when the type was laid out again. Select them again.");
    assert_eq!(session.poll_fonts_with_warning().1, None, "the direct refresh already reported the warning");
    if let Ok(result) = session.execute("type.changeCase", &json!({"case": "upper"})) {
        assert_eq!(result["ids"], json!([]));
    }
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
}

#[test]
fn refreshing_fonts_clears_a_range_that_moved_into_locked_text() {
    check_uneditable_range("Refresh Selection Locked Sans", true);
}

#[test]
fn refreshing_fonts_clears_a_range_that_split_across_frames() {
    check_uneditable_range("Refresh Selection Split Sans", false);
}

#[test]
fn applying_fonts_for_a_background_document_reports_reflow_of_the_active_selection() {
    let family = "Beside Reflow Selection Sans";
    let (mut session, [_, b, c], _) = missing_font_story(family);
    let dir = vectorcraft_testkit::TempDir::new("beside-reflow");
    std::fs::create_dir(dir.join("Fonts")).unwrap();
    let font = named_copy(true, (family, "Regular", "Version 1.000", "BesideReflowSelectionSans-Regular")).unwrap();
    std::fs::write(dir.join("Fonts").join("Beside.ttf"), font).unwrap();
    let doc = session.doc().unwrap().doc.as_ref().clone();
    let background = session.add_document(doc, Some(dir.join("doc.vectorcraft").to_string_lossy().into_owned()));
    let st = &session.documents()[background];
    let uid = st.uid;
    set_search_clock(SearchClock::Fixed(std::time::Duration::ZERO));
    let found = Search::of(st, None).unwrap().read();

    assert!(session.set_active(0));
    let active = session.doc().unwrap().uid;
    let middle = text(&mut session, b);
    let last = middle.split_whitespace().last().unwrap();
    let end = middle.find(last).unwrap() + last.len();
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.select_tool("type", Default::default()).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": end}));

    let result = apply(&mut session, uid, found).unwrap();
    assert_eq!(result["warning"], "The selected characters moved to another frame when the type was laid out again. Select them again.");
    assert_eq!(session.doc().unwrap().uid, active);
    assert!(session.tool_options()["editing"].is_null());
    assert!(text(&mut session, c).contains(last));
    assert!(looked_in_current_folder(&session.documents()[background]));
    assert!(!looked_in_current_folder(session.doc().unwrap()));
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
fn refreshing_fonts_keeps_a_boundary_caret_in_the_editable_neighbor() {
    let measure_family = "Refresh Selection Boundary Measure Sans";
    supply_font(measure_family);
    let middle_rect = [300.0, 10.0, 45.0, 18.0];
    let (mut measure, [first, middle, _], _) = missing_font_story_with_middle(measure_family, middle_rect);
    let middle_len = text(&mut measure, middle).len();
    assert!(middle_len > 0, "the middle frame contains text");
    let boundary = text(&mut measure, first).len() + middle_len;

    let family = "Refresh Selection Boundary Sans";
    let (mut session, [a, b, c], story) = missing_font_story_with_middle(family, middle_rect);
    assert!(boundary < text(&mut session, a).len(), "the missing font's first frame contains the future shared boundary");
    session.execute("object.lock", &json!({"ids": [b]})).unwrap();
    session.execute("select.set", &json!({"ids": [a]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": a, "anchor": boundary, "caret": boundary}));

    let result = refresh(&mut session, family);
    assert_eq!(text(&mut session, a).len() + text(&mut session, b).len(), boundary);
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
    let options = session.tool_options();
    assert_eq!(options["editing"], c, "the earlier frame at this boundary is locked");
    assert_eq!((&options["anchor"], &options["caret"]), (&json!(0), &json!(0)));
    assert_eq!(session.execute("document.inspect", &json!({})).unwrap()["selection"], json!([c]));
    assert!(result["warning"].is_null());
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
                {"command": "select.all", "params": {"editing": true}}
            ]}),
        )
        .unwrap();
    assert_eq!(
        result["results"][0]["warning"],
        "The selected characters moved to another frame when the type was laid out again. Select them again."
    );
    assert!(result["results"][1]["editing"].is_null(), "the next step cannot act on the old range");
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
}

#[test]
fn automatic_font_poll_warns_when_the_selected_range_cannot_be_retained() {
    let family = "Refresh Selection Automatic Warning Sans";
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().last().unwrap();
    let start = middle.find(word).unwrap();
    session.execute("object.lock", &json!({"ids": [c]})).unwrap();
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": start, "caret": start + word.len()}));
    refresh(&mut Session::new(), family);
    let (waits, warning) = session.poll_fonts_with_warning();
    assert!(!waits);
    assert!(session.tool_options()["editing"].is_null(), "the old range cannot be edited");
    assert_eq!(session.execute("document.inspect", &json!({})).unwrap()["selection"], json!([]));
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
    assert_eq!(warning, Some("The selected characters moved to another frame when the type was laid out again. Select them again."));
    assert_eq!(session.poll_fonts_with_warning().1, None, "the warning is reported once");
}

fn check_command_side_font_warning(family: &str, array_reply: bool) {
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().last().unwrap();
    let start = middle.find(word).unwrap();
    session.execute("object.lock", &json!({"ids": [c]})).unwrap();
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": start, "caret": start + word.len()}));
    let area_before = session.execute("text.areaOptions", &json!({"ids": [b]})).unwrap();
    refresh(&mut Session::new(), family);

    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    if array_reply {
        assert_eq!(session.execute("guide.list", &json!({})).unwrap(), json!([]), "an array reply stays an array");
        assert_eq!(session.poll_fonts_with_warning(), (false, Some(warning)), "the window can report the pending warning");
    } else {
        let area_after = session.execute("text.areaOptions", &json!({"ids": [b]})).unwrap();
        assert_eq!(
            area_after.as_object().unwrap().keys().collect::<Vec<_>>(),
            area_before.as_object().unwrap().keys().collect::<Vec<_>>(),
            "Area Type Options passes the query's fields to the dialog, so the schema must stay exact"
        );
    }
    let inspected = session.execute("document.inspect", &json!({})).unwrap();
    assert!(inspected["warning"].is_null(), "a read retains its reply schema");
    assert!(session.tool_options()["editing"].is_null(), "the command-side poll ended the old range");
    assert_eq!(inspected["selection"], json!([]));
    assert!(text(&mut session, c).contains(word), "the selected word moved into the locked frame");
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
    if !array_reply {
        let rectangle = session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        assert!(rectangle["id"].is_number());
        assert_eq!(rectangle["warning"], warning, "automation receives the pending warning in an edit's object reply");
    }

    assert_eq!(session.poll_fonts_with_warning().1, None, "the warning is reported once");
}

#[test]
fn command_side_font_poll_reports_the_lost_selection_to_automation() {
    check_command_side_font_warning("Refresh Selection Command Warning Sans", false);
}

#[test]
fn command_side_font_poll_retains_the_warning_after_an_array_reply() {
    check_command_side_font_warning("Refresh Selection Array Warning Sans", true);
}

fn arm_pending_font_warning(session: &mut Session, b: u64, c: u64, family: &str) {
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.select_tool("type", Default::default()).unwrap();
    let middle = text(session, b);
    let word = middle.split_whitespace().last().unwrap();
    let start = middle.find(word).unwrap();
    session.execute("object.lock", &json!({"ids": [c]})).unwrap();
    session.execute("select.set", &json!({"ids": [b]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": start, "caret": start + word.len()}));
    refresh(&mut Session::new(), family);
    assert!(session.execute("document.inspect", &json!({})).unwrap()["warning"].is_null());
    assert!(session.tool_options()["editing"].is_null());
    assert!(text(session, c).contains(word));
}

fn check_pending_font_warning_on_document_switch(family: &str, close: bool) {
    let (mut session, [_, b, c], _) = missing_font_story(family);
    session.execute("file.new", &json!({})).unwrap();
    session.execute("document.activate", &json!({"index": 0})).unwrap();
    arm_pending_font_warning(&mut session, b, c, family);
    let rectangle = json!({"x": 10, "y": 10, "width": 40, "height": 40});
    if close {
        assert!(session.close_document(0));
        assert!(session.execute("shape.rectangle", &rectangle).unwrap()["warning"].is_null());
        session.execute("file.new", &json!({})).unwrap();
        assert_eq!(session.poll_fonts_with_warning().1, None);
    } else {
        let switched = session.execute("document.activate", &json!({"index": 1})).unwrap();
        assert!(switched["warning"].is_null(), "the other document must not receive the warning");
        assert!(session.execute("shape.rectangle", &rectangle).unwrap()["warning"].is_null());
        assert_eq!(session.poll_fonts_with_warning().1, None);
        let activated = session.execute("document.activate", &json!({"index": 0})).unwrap();
        let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
        let delivered = session.poll_fonts_with_warning().1;
        assert!(
            (activated["warning"] == warning && delivered.is_none()) || (activated["warning"].is_null() && delivered == Some(warning)),
            "returning to the originating document reports the warning once"
        );
        assert_eq!(session.poll_fonts_with_warning().1, None);
    }
}

#[test]
fn a_pending_font_warning_belongs_to_its_document() {
    check_pending_font_warning_on_document_switch("Refresh Selection Document Switch Sans", false);
}

#[test]
fn closing_the_origin_document_discards_its_pending_font_warning() {
    check_pending_font_warning_on_document_switch("Refresh Selection Document Close Sans", true);
}

#[test]
fn two_documents_retain_independent_pending_font_warnings() {
    let first_family = "Refresh Selection First Pending Font Sans";
    let second_family = "Refresh Selection Second Pending Font Sans";
    let (mut session, [_, b, c], _) = missing_font_story(first_family);
    let (second, [_, d, e], _) = missing_font_story(second_family);
    assert_eq!(session.add_document(second.active().unwrap().doc.as_ref().clone(), None), 1);
    assert!(session.set_active(0));
    arm_pending_font_warning(&mut session, b, c, first_family);
    assert!(session.set_active(1));
    arm_pending_font_warning(&mut session, d, e, second_family);
    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    assert_eq!(session.poll_fonts_with_warning().1, Some(warning));
    assert_eq!(session.poll_fonts_with_warning().1, None);
    assert!(session.set_active(0));
    assert_eq!(session.poll_fonts_with_warning().1, Some(warning));
    assert_eq!(session.poll_fonts_with_warning().1, None);
}

/// A story whose middle frame has its last word selected by the Type tool. → (the session, its
/// frames, the story, the word)
fn story_with_its_last_middle_word_selected(family: &str, backward: bool) -> (Session, [u64; 3], String, String) {
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().last().unwrap().to_owned();
    let start = middle.find(&word).unwrap();
    let end = start + word.len();
    let (anchor, caret) = if backward { (end, start) } else { (start, end) };
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": anchor, "caret": caret}));
    (session, [a, b, c], story, word)
}

fn undo_steps(session: &Session) -> usize {
    session.active().unwrap().history.undo.len()
}

fn whole_story(session: &mut Session, frames: [u64; 3]) -> String {
    frames.iter().map(|id| text(session, *id)).collect()
}

/// `run` changes the selected word to upper case, and is the first to see that the font another
/// session loaded moves it to the last frame. Only that word changes, it stays selected in the same
/// direction, and one Undo takes the change back.
fn check_change_case_of_moved_word(family: &str, backward: bool, run: impl FnOnce(&mut Session)) {
    let (mut session, frames, story, word) = story_with_its_last_middle_word_selected(family, backward);
    let steps = undo_steps(&session);
    refresh(&mut Session::new(), family);
    run(&mut session);
    let upper = word.to_uppercase();
    assert_eq!(whole_story(&mut session, frames), story.replace(&word, &upper), "only the selected word changes");
    let at = text(&mut session, frames[2]).find(&upper).expect("the word moved to the last frame");
    let options = session.tool_options();
    assert_eq!(options["editing"], frames[2]);
    let (anchor, caret) = if backward { (at + upper.len(), at) } else { (at, at + upper.len()) };
    assert_eq!((&options["anchor"], &options["caret"]), (&json!(anchor), &json!(caret)), "the changed characters stay selected");
    assert_eq!(undo_steps(&session), steps + 1);
    session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(whole_story(&mut session, frames), story, "one Undo takes the change back");
    let options = session.tool_options();
    assert_eq!(options["anchor"], options["caret"], "Undo leaves a caret");
}

#[test]
fn change_case_alone_changes_the_word_the_fonts_moved() {
    check_change_case_of_moved_word("Moved Word Single Case Sans", false, |s| {
        s.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    });
}

#[test]
fn change_case_first_in_a_batch_changes_the_word_the_fonts_moved() {
    check_change_case_of_moved_word("Moved Word First Step Sans", true, |s| {
        s.execute("command.batch", &json!({"commands": [{"command": "type.changeCase", "params": {"case": "upper"}}]})).unwrap();
    });
}

#[test]
fn change_case_after_a_font_refresh_in_a_batch_changes_the_word_the_fonts_moved() {
    check_change_case_of_moved_word("Moved Word Later Step Sans", false, |s| {
        s.execute(
            "command.batch",
            &json!({"commands": [
                {"command": "text.rescanFonts", "params": {}},
                {"command": "type.changeCase", "params": {"case": "lower"}},
                {"command": "type.changeCase", "params": {"case": "upper"}}
            ]}),
        )
        .unwrap();
    });
}

/// The journal records the characters Change Case changed, so a replay without the Type tool changes
/// them too. An action records the case alone, and changes what is selected when it plays.
#[test]
fn change_case_records_the_characters_the_type_tool_selects() {
    let family = "Moved Word Journal Sans";
    let (mut session, frames, story, word) = story_with_its_last_middle_word_selected(family, false);
    let mut replayed = Session::new();
    replayed.add_document(session.active().unwrap().doc.as_ref().clone(), None);
    refresh(&mut Session::new(), family);
    let start = session.journal.len();
    session.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    let options = session.tool_options();
    let (id, entry) = session.journal.last().unwrap().clone();
    let selected = json!({"id": frames[2], "start": options["start"], "end": options["end"]});
    assert_eq!((id.as_str(), &entry), ("type.changeCase", &json!({"case": "upper", "selectedText": selected})));
    assert_eq!(session.journal_for_action(start), [("type.changeCase".to_owned(), json!({"case": "upper"}))]);
    replayed.execute("select.none", &json!({})).unwrap();
    replayed.replay(&id, &entry).unwrap();
    assert_eq!(whole_story(&mut replayed, frames), story.replace(&word, &word.to_uppercase()));
    let missing = json!({"case": "lower", "selectedText": {"ids": [frames[2], 999999]}});
    assert!(replayed.execute("type.changeCase", &missing).is_err(), "every recorded object must exist");
    assert_eq!(whole_story(&mut replayed, frames), story.replace(&word, &word.to_uppercase()));
    let b = frames[1];
    for wrong in [
        json!({}),
        json!({"start": 0, "end": 2}),
        json!("all"),
        json!({"id": b, "strat": 0, "end": 2}),
        json!({"id": b, "start": null, "end": 2}),
        json!({"id": b, "start": 0, "end": 2, "ids": [b]}),
    ] {
        let error = replayed.execute("type.changeCase", &json!({"case": "upper", "selectedText": wrong})).unwrap_err().to_string();
        assert!(error.contains("`selectedText` must be {id, start, end} or {ids}"), "{wrong}: {error}");
        assert_eq!(whole_story(&mut replayed, frames), story.replace(&word, &word.to_uppercase()));
    }
}

/// Capitals can flow the selected characters into the next frame, which Change Case then selects. A
/// replay of the journal without the Type tool selects it too, so the commands after it act on the
/// same frame.
#[test]
fn change_case_selects_the_frame_its_characters_flow_into_in_a_replay_too() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let (lower, upper) = ("bbbbbbbbbbbbbbbb", "BBBBBBBBBBBBBBBB");
    let mut width = |words: String| {
        let id = session.execute("text.create", &json!({"x": 10, "y": 250, "text": words, "size": 12})).unwrap()["id"].as_u64().unwrap();
        let bounds = session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
        session.execute("edit.clear", &json!({"ids": [id]})).unwrap();
        bounds.width()
    };
    let between = (width(format!("lead {lower}")) + width(format!("lead {upper}"))) / 2.0;
    let area = json!({"x": 10, "y": 10, "text": format!("lead {lower} tail"), "size": 12, "area": {"width": between, "height": 20}});
    let a = session.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
    let b = session.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 200, 200]})).unwrap()["id"].as_u64().unwrap();
    assert!(text(&mut session, a).contains(lower), "the word in small letters fits the first frame");
    let mut replayed = Session::new();
    session.execute("select.set", &json!({"ids": [a]})).unwrap();
    replayed.add_document(session.active().unwrap().doc.as_ref().clone(), None);
    replayed.execute("select.set", &json!({"ids": [a]})).unwrap();
    session.select_tool("type", Default::default()).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 5, "caret": 5 + lower.len()}));
    session.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    let options = session.tool_options();
    assert_eq!((&options["editing"], &options["start"], &options["end"]), (&json!(b), &json!(0), &json!(upper.len())));
    let (id, entry) = session.journal.last().unwrap().clone();
    replayed.replay(&id, &entry).unwrap();
    for s in [&session, &replayed] {
        assert_eq!(s.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(b)]);
    }
    assert_eq!(text(&mut replayed, b), text(&mut session, b));

    // A batch that fails after the change puts the document back, and the Type tool edits the first
    // frame again, with the same characters selected.
    session.execute("edit.undo", &json!({})).unwrap();
    session.execute("select.set", &json!({"ids": [a]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 5 + lower.len(), "caret": 5}));
    let failed = session.execute(
        "command.batch",
        &json!({"commands": [
            {"command": "type.changeCase", "params": {"case": "upper"}},
            {"command": "select.set", "params": {"ids": [999999]}}
        ]}),
    );
    assert!(failed.is_err(), "the later step fails");
    assert!(text(&mut session, a).contains(lower));
    let options = session.tool_options();
    assert_eq!((&options["editing"], &options["anchor"], &options["caret"]), (&json!(a), &json!(5 + lower.len()), &json!(5)));
}

/// After Select All, Change Case changes every frame of the story. With a caret it changes the
/// selected objects, and a named object goes ahead of the Type tool's selection.
#[test]
fn change_case_without_selected_characters_changes_the_selected_type() {
    let (mut session, frames, story) = missing_font_story("Moved Word Whole Story Sans");
    session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": 0, "caret": 0}));
    session.execute("select.all", &json!({})).unwrap();
    let changed = session.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    assert_eq!(changed, json!({"ids": frames}));
    assert_eq!(whole_story(&mut session, frames), story.to_uppercase());
    session.execute("edit.undo", &json!({})).unwrap();
    let parts = frames.map(|id| text(&mut session, id));
    session.execute("select.set", &json!({"ids": [frames[1]]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": 2, "caret": 2}));
    session.execute("type.changeCase", &json!({"case": "upper"})).unwrap();
    assert_eq!(whole_story(&mut session, frames), format!("{}{}{}", parts[0], parts[1].to_uppercase(), parts[2]));
    session.execute("edit.undo", &json!({})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": 0, "caret": 4}));
    session.execute("type.changeCase", &json!({"case": "upper", "id": frames[0]})).unwrap();
    assert_eq!(whole_story(&mut session, frames), format!("{}{}{}", parts[0].to_uppercase(), parts[1], parts[2]));
}

/// When a step of a batch selects other type, the steps after it act on that type, not on the
/// characters the Type tool had selected before.
#[test]
fn a_batch_that_selects_other_type_leaves_the_type_tools_characters() {
    let (mut session, frames, _) = missing_font_story("Moved Word Other Type Sans");
    let other = session.execute("text.create", &json!({"x": 10, "y": 500, "text": "other", "size": 12})).unwrap()["id"].as_u64().unwrap();
    session.execute("select.set", &json!({"ids": [frames[1]]})).unwrap();
    session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": 0, "caret": 4}));
    let before = session.execute("text.getRange", &json!({"id": frames[1]})).unwrap();
    session
        .execute(
            "command.batch",
            &json!({"commands": [
                {"command": "select.set", "params": {"ids": [other]}},
                {"command": "type.changeCase", "params": {"case": "upper"}},
                {"command": "type.step", "params": {"attribute": "size", "by": 1}}
            ]}),
        )
        .unwrap();
    assert_eq!(session.execute("text.getRange", &json!({"id": frames[1]})).unwrap(), before);
    let changed = session.execute("text.getRange", &json!({"id": other})).unwrap();
    assert_eq!(changed["text"], "OTHER");
    assert_ne!(changed["runs"][0]["style"]["size"], 12.0, "the size step changes the selected type: {changed}");
}

/// The selection is cleared when the fonts move its characters into a locked frame, or only some of
/// them into the next frame. Change Case, alone or in a batch, then stops and leaves all of the text
/// as it is, and the warning is still given.
#[test]
fn change_case_changes_nothing_when_the_fonts_move_the_selection_out_of_reach() {
    for (family, locked, batch) in [
        ("Moved Word Locked Sans", true, false),
        ("Moved Word Locked Batch Sans", true, true),
        ("Moved Word Split Sans", false, false),
        ("Moved Word Split Batch Sans", false, true),
    ] {
        let (mut session, frames, story, word) = story_with_its_last_middle_word_selected(family, false);
        let end = session.tool_options()["end"].as_u64().unwrap();
        if locked {
            session.execute("object.lock", &json!({"ids": [frames[2]]})).unwrap();
            session.execute("select.set", &json!({"ids": [frames[1]]})).unwrap();
        }
        let start = if locked { end - word.len() as u64 } else { 0 };
        session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": start, "caret": end}));
        refresh(&mut Session::new(), family);
        let change = json!({"case": "upper"});
        let failed = if batch {
            session.execute("command.batch", &json!({"commands": [{"command": "type.changeCase", "params": change}]}))
        } else {
            session.execute("type.changeCase", &change)
        };
        assert!(failed.is_err(), "{family}: nothing is selected any more");
        assert_eq!(whole_story(&mut session, frames), story, "{family}");
        assert_eq!(
            session.poll_fonts_with_warning().1,
            Some("The selected characters moved to another frame when the type was laid out again. Select them again."),
            "{family}"
        );
    }
}

fn check_font_reflow_after_failed_batch(family: &str, locked: bool, open_group: bool) {
    let (mut session, [a, b, c], story) = missing_font_story(family);
    let group_rect = if open_group {
        session.execute("edit.undoGroup.begin", &json!({})).unwrap();
        let rectangle = session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        session.execute("select.set", &json!({"ids": [b]})).unwrap();
        session.select_tool("type", Default::default()).unwrap();
        Some(rectangle)
    } else {
        None
    };
    let middle = text(&mut session, b);
    let word = middle.split_whitespace().last().unwrap();
    let start = middle.find(word).unwrap();
    if locked {
        session.execute("object.lock", &json!({"ids": [c]})).unwrap();
        session.execute("select.set", &json!({"ids": [b]})).unwrap();
    }
    session.set_tool_option("textSelection", &json!({"editing": b, "anchor": start + word.len(), "caret": start}));
    supply_font(family);
    let failed = session.execute(
        "command.batch",
        &json!({"commands": [
            {"command": "text.rescanFonts", "params": {}},
            {"command": "select.set", "params": {"ids": [999999]}}
        ]}),
    );
    assert!(failed.is_err(), "the later selection step must fail");
    let rolled_back = session.tool_options();
    assert_eq!(rolled_back["editing"], b, "rollback restores the original frame before measuring it again");
    assert_eq!((&rolled_back["anchor"], &rolled_back["caret"]), (&json!(start + word.len()), &json!(start)));

    // The global font list has changed even though the batch's document was rolled back.
    let (_, warning) = session.poll_fonts_with_warning();
    let last = text(&mut session, c);
    let after = last.find(word).expect("the font is available and the word moves to the last frame");
    let options = session.tool_options();
    if locked {
        assert!(options["editing"].is_null());
        assert_eq!(session.execute("document.inspect", &json!({})).unwrap()["selection"], json!([]));
        assert_eq!(warning, Some("The selected characters moved to another frame when the type was laid out again. Select them again."));
    } else {
        assert_eq!(options["editing"], c);
        assert_eq!((&options["anchor"], &options["caret"]), (&json!(after + word.len()), &json!(after)));
        assert!(warning.is_none());
    }
    assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
    if let Some(rectangle) = group_rect {
        assert!(session.execute("document.inspect", &json!({"ids": [rectangle]})).is_ok(), "rollback retains earlier group work");
        session.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        assert!(session.execute("document.inspect", &json!({"ids": [rectangle]})).is_err(), "the open group can still be canceled");
        assert_eq!([a, b, c].iter().map(|id| text(&mut session, *id)).collect::<String>(), story);
    }
}

#[test]
fn a_failed_font_refresh_batch_restores_the_original_selection_before_reflow() {
    check_font_reflow_after_failed_batch("Refresh Selection Batch Rollback Sans", false, false);
}

#[test]
fn a_failed_font_refresh_batch_does_not_leave_a_selection_in_locked_text() {
    check_font_reflow_after_failed_batch("Refresh Selection Locked Rollback Sans", true, false);
}

#[test]
fn a_failed_font_refresh_batch_inside_an_undo_group_keeps_the_group() {
    check_font_reflow_after_failed_batch("Refresh Selection Undo Group Sans", false, true);
}

#[test]
fn a_discarded_font_refresh_preserves_the_selected_story_range() {
    let family = "Refresh Selection Discarded Preview Sans";
    let (mut session, frames, story, word) = story_with_its_last_middle_word_selected(family, true);
    let undo = undo_steps(&session);
    supply_font(family);
    session.execute("command.batch", &json!({"discard": true, "commands": [{"command": "text.rescanFonts", "params": {}}]})).unwrap();

    let last = text(&mut session, frames[2]);
    let at = last.find(&word).expect("the newly available font moves the word to the last frame");
    let options = session.tool_options();
    assert_eq!(options["editing"], frames[2]);
    assert_eq!(options["anchor"], at + word.len());
    assert_eq!(options["caret"], at);
    assert_eq!(whole_story(&mut session, frames), story);
    assert_eq!(undo_steps(&session), undo, "refreshing fonts and discarding the preview adds no undo step");
}

#[test]
fn a_failed_document_font_batch_restores_the_type_range() {
    let family = "Beside Failed Range Sans";
    let folder = vectorcraft_testkit::TempDir::new("beside-failed-range");
    std::fs::create_dir(folder.join("Fonts")).unwrap();
    let bytes = named_copy(true, (family, "Regular", "Version 1.000", "BesideFailedRangeSans-Regular")).unwrap();
    std::fs::write(folder.join("Fonts/Range.ttf"), bytes).unwrap();
    let (mut session, frames, story, _) = story_with_its_last_middle_word_selected(family, true);
    session.doc_mut().unwrap().links_from = Some(folder.join("story.vectorcraft").to_string_lossy().into_owned());
    let before = session.tool_options();
    set_search_clock(SearchClock::Fixed(std::time::Duration::ZERO));
    let failed = session
        .execute("command.batch", &json!({"commands": [{"command": "text.useDocumentFonts"}, {"command": "select.set", "params": {"ids": "x"}}]}));
    assert!(failed.unwrap_err().to_string().contains("`select.set`"));
    assert!(FontDb::global().find_postscript("BesideFailedRangeSans-Regular").is_none());
    assert_eq!(whole_story(&mut session, frames), story);
    let after = session.tool_options();
    for key in ["editing", "anchor", "caret"] {
        assert_eq!(after[key], before[key], "{key}");
    }
}
