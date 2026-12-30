//! A catalog row can match every message the app shows: a message has text between its placeholders.

use super::*;
use craft::i18n::catalog::{escape, parse_row};

/// Whether a catalog takes a row for the message template `message`.
fn takes_a_row(message: &str) -> bool {
    let text = escape(message);
    parse_row(&format!("@msg\t{text}\t{text}"), 1).is_ok()
}

/// The catalog leaves out a row with two placeholders side by side, so such a message stays in English. Write one
/// whole sentence for each case, or join the values into one before the message is made.
#[test]
fn messages_have_text_between_their_placeholders() {
    let reported = reported_messages();
    assert!(reported.len() > 300, "scan found only {} messages", reported.len());
    let untranslatable: Vec<_> = reported.iter().filter(|m| !takes_a_row(m)).collect();
    assert!(untranslatable.is_empty(), "no catalog row can match these messages: {untranslatable:#?}");
    // The one counted message stands in the list as `one|other`, the key of its `@msgplural` row.
    let pasted = crate::sysclip::PASTED_WITH_LOSSES.join("|");
    assert!(reported.contains(&pasted), "{pasted}");
    let row = parse_row(&format!("@msgplural\t{pasted}\t{pasted}"), 2);
    assert!(row.is_ok(), "{row:?}");
}

/// Two placeholders side by side and a message without text of its own are found. Literal braces are text.
#[test]
fn a_message_with_placeholders_side_by_side_takes_no_row() {
    for message in ["`aspect` must be from {lo} to {hi}{mirrored}", "{why}{others}", "{e}"] {
        assert!(!takes_a_row(message), "{message}");
    }
    for message in ["nothing is selected", "{name}: {e}", "from {lo} to {hi}, or from -{hi} to -{lo}", "{a}{{}}{b}", "first line\n{detail}"] {
        assert!(takes_a_row(message), "{message}");
    }
}
