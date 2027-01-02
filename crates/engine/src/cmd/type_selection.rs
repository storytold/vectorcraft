//! The text that a command takes from the Type tool's selection.
//!
//! The panels, menus and dialogs give a text command the characters or paragraphs that the Type
//! tool has selected as `id`, `ids`, `start`, `end` and `story`, next to `typeSelection: true`. The
//! journal keeps them all, so a replay changes the same text. An action keeps `typeSelection` alone
//! ([`leave_out_target`]), and the command takes the text that is selected when the action plays
//! ([`resolved`]).

use serde_json::{Map, Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use super::{Result, given, switch_or};
use crate::Session;
use crate::action_art::PICKED_ART;

/// The param that says that a command's targets are the Type tool's selection.
pub const TYPE_SELECTION: &str = "typeSelection";

/// The param that names the text for a replay of the journal, `{id, start, end}` or `{ids}`. An action leaves it out
/// ([`crate::command_sets::REPLAY_ONLY`]), except for text that an earlier step of the action made.
pub(crate) const SELECTED_TEXT: &str = "selectedText";

/// The param with the kerning, Auto or Optical, that a caret at the start of a line got as no space before the line.
/// An action sets it as `kerning` where the caret is when it plays.
pub const CARET_KERNING: &str = "caretKerning";

/// The params that name the text a command changes.
const TARGET_KEYS: [&str; 6] = ["id", "ids", "start", "end", "story", SELECTED_TEXT];

/// The params that say how a character setting is applied and set nothing themselves.
const MODIFIER_KEYS: [&str; 3] = ["keepLineGap", "keepModel", "keepSame"];

/// The command that styles the Type tool's selection without [`TYPE_SELECTION`] too, when it names no text.
const RANGE_STYLE: &str = "text.setRangeStyle";
/// The command that finds the characters the Type tool has selected itself, and keeps them selected.
const CHANGE_CASE: &str = "type.changeCase";
const RUBY: &str = "type.ruby";

/// Why a command on one character, or on the characters under a reading, can't run.
const SELECT_CHARACTERS: &str = "select characters with the Type tool first";

/// What a command takes at a caret in the text the Type tool edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtCaret {
    /// All the text of the frame.
    Frame,
    /// The paragraph with the caret, or all the text of the frame for a character setting.
    Paragraph,
    /// The place of the caret.
    Place,
    /// The character before the caret. A selected range gives its first character.
    Character,
}

/// The commands that take [`TYPE_SELECTION`].
const COMMANDS: [(&str, AtCaret); 16] = [
    (RANGE_STYLE, AtCaret::Frame),
    ("text.setStyle", AtCaret::Paragraph),
    ("text.setFormat", AtCaret::Paragraph),
    ("text.tabs.set", AtCaret::Paragraph),
    ("text.tabs.clear", AtCaret::Paragraph),
    ("text.convertListToText", AtCaret::Paragraph),
    ("text.setGlyphAlternate", AtCaret::Character),
    (CHANGE_CASE, AtCaret::Frame),
    (RUBY, AtCaret::Place),
    ("type.step", AtCaret::Place),
    ("charStyle.apply", AtCaret::Frame),
    ("charStyle.new", AtCaret::Frame),
    ("charStyle.redefine", AtCaret::Frame),
    ("paraStyle.apply", AtCaret::Place),
    ("paraStyle.new", AtCaret::Place),
    ("paraStyle.redefine", AtCaret::Place),
];

/// What `command` with `p` takes at a caret; `None` when it does not take [`TYPE_SELECTION`]. A marked
/// `text.setRangeStyle` that takes a glyph choice away starts at the picked character.
fn at_caret(command: &str, p: &Value) -> Option<AtCaret> {
    if command == RANGE_STYLE && p.get("glyphAlternate").is_some() && p.get(TYPE_SELECTION) == Some(&Value::Bool(true)) {
        return Some(AtCaret::Character);
    }
    COMMANDS.iter().find(|(id, _)| *id == command).map(|(_, at_caret)| *at_caret)
}

fn takes(command: &str, key: &str) -> bool {
    crate::find_command(command).is_some_and(|spec| super::params::takes_key(spec.params, key))
}

/// Whether this parameter names text. A false story flag names no text.
pub(super) fn names_target(p: &Value, key: &str) -> bool {
    given(p, key).is_some_and(|v| key != "story" || v != &Value::Bool(false))
}

/// Whether `p` has [`TYPE_SELECTION`] and names no text: the command takes the selection.
pub(crate) fn takes_selection(p: &Value) -> bool {
    p.get(TYPE_SELECTION) == Some(&Value::Bool(true)) && !TARGET_KEYS.iter().any(|key| names_target(p, key))
}

/// Whether a reference of `params` ([`PICKED_ART`]) stands for type in their [`SELECTED_TEXT`], which an earlier step of
/// the action made.
pub(crate) fn picks_selected_text(params: &Value) -> bool {
    params.get(PICKED_ART).and_then(Value::as_object).is_some_and(stand_for_selected_text)
}

/// Whether one of the references `picked` ([`PICKED_ART`]) stands for type in [`SELECTED_TEXT`].
fn stand_for_selected_text(picked: &Map<String, Value>) -> bool {
    let text = format!("/{SELECTED_TEXT}/");
    picked.keys().any(|at| at.starts_with(&text))
}

/// Whether the references `picked` of a step of `command` stand for type that the step took as the Type tool's
/// selection, so that its journal entry can have [`TYPE_SELECTION`].
pub(crate) fn picked_as_selection(command: &str, picked: &Map<String, Value>) -> bool {
    takes(command, TYPE_SELECTION) && stand_for_selected_text(picked)
}

/// Takes the text named by a recorded step's `params` out of them when it is what the Type tool had
/// selected. Text that an earlier step of the action made ([`PICKED_ART`]) stays named: the action
/// does not select its characters when it plays.
pub(crate) fn leave_out_target(params: &mut Value) {
    if params.get(TYPE_SELECTION) != Some(&Value::Bool(true)) {
        return;
    }
    let made_by_a_step = picks_selected_text(params)
        || params.get(PICKED_ART).and_then(Value::as_object).is_some_and(|picked| picked.keys().any(|at| at == "/id" || at.starts_with("/ids/")));
    if let Some(fields) = params.as_object_mut() {
        if made_by_a_step {
            fields.remove(TYPE_SELECTION);
        } else {
            fields.retain(|key, _| !TARGET_KEYS.contains(&key.as_str()));
            if let Some(mode) = fields.remove(CARET_KERNING).filter(|mode| !mode.is_null()) {
                fields.remove("kerningBefore");
                fields.insert("kerning".into(), mode);
            }
        }
    }
}

/// [`leave_out_target`] for a step of an action, with the steps of a `command.batch`.
pub(crate) fn leave_out_step_targets(command: &str, params: &mut Value) {
    leave_out_target(params);
    if command != "command.batch" {
        return;
    }
    for step in params.get_mut("commands").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(params) = step.get_mut("params") {
            leave_out_target(params);
        }
    }
}

/// The params that `command` runs with when `p` leaves its text to the selection. The journal records
/// the text. `None` when `p` names its text, or the command finds the selected objects itself.
pub(crate) fn resolved(s: &mut Session, command: &str, p: &Value) -> Result<Option<Value>> {
    let Some(at_caret) = at_caret(command, p) else { return Ok(None) };
    let marked = switch_or(p, TYPE_SELECTION, false, command)?;
    let span = if command == RANGE_STYLE {
        if let Some(mode) = given(p, CARET_KERNING)
            && !mode.as_str().is_some_and(is_caret_kerning_mode)
        {
            return Err(super::bad(command, "`caretKerning` must be auto or optical"));
        }
        glyph_span(p, command)?
    } else {
        [0, 0]
    };
    let named = TARGET_KEYS.iter().any(|key| names_target(p, key));
    if named || !(marked || command == RANGE_STYLE) {
        return Ok(None);
    }
    if command == CHANGE_CASE && super::textedit::selected_range(s).is_some_and(|(_, a, b)| a != b) {
        return Ok(None);
    }
    let changes = match selected_text(s, command, p, at_caret, span)? {
        Some(changes) => changes,
        None if at_caret == AtCaret::Character => return Err(super::bad(command, SELECT_CHARACTERS)),
        None if marked && matches!(command, "charStyle.new" | "charStyle.redefine" | "paraStyle.new" | "paraStyle.redefine") => {
            let Some(id) = super::textstyles::selected_sample(s) else { return Ok(None) };
            Map::from_iter([("id".into(), json!(id.0))])
        }
        None if marked => {
            let frames = selected_story_frames(s);
            if frames.is_empty() {
                return Ok(None);
            }
            let ids = json!(numbers(&frames));
            if takes(command, "ids") {
                Map::from_iter([("ids".to_string(), ids)])
            } else if command == RANGE_STYLE {
                Map::from_iter([(SELECTED_TEXT.to_string(), json!({ "ids": ids }))])
            } else {
                return Ok(None);
            }
        }
        None => return Ok(None),
    };
    let mut fields = p.as_object().cloned().unwrap_or_default();
    s.note_journal(TYPE_SELECTION, Value::Bool(true));
    fields.insert(TYPE_SELECTION.into(), Value::Bool(true));
    for (key, value) in changes {
        s.note_journal(&key, value.clone());
        if value.is_null() {
            fields.remove(&key);
        } else {
            fields.insert(key, value);
        }
    }
    Ok(Some(Value::Object(fields)))
}

fn numbers(ids: &[NodeId]) -> Vec<u64> {
    ids.iter().map(|id| id.0).collect()
}

fn glyph_span(p: &Value, command: &str) -> Result<[usize; 2]> {
    let Some(span) = p.get("glyphSpan") else { return Ok([0, 0]) };
    if let Some([before, after]) = span.as_array().map(Vec::as_slice)
        && let (Some(before), Some(after)) = (before.as_u64(), after.as_u64())
    {
        return Ok([super::index(before), super::index(after)]);
    }
    Err(super::bad(command, "`glyphSpan` must be two non-negative integers"))
}

/// The params that name the text the Type tool has selected, with a null for each param to leave out.
/// `None` when it edits no text.
fn selected_text(s: &mut Session, command: &str, p: &Value, at_caret: AtCaret, span: [usize; 2]) -> Result<Option<Map<String, Value>>> {
    let Some((id, a, b)) = super::textedit::editing_range(s)? else { return Ok(None) };
    let plain = match s.doc()?.doc.node(id).map(|node| &node.kind) {
        Some(NodeKind::Text(t)) => t.plain_text(),
        _ => return Ok(None),
    };
    let story = super::textedit::editing_story(s);
    let mut out = Map::new();
    if at_caret == AtCaret::Character {
        // One character: the first of a range or story, else the one before the caret.
        let (id, plain, a, b) = if story.is_empty() {
            (id, plain, a.min(b), a.max(b))
        } else {
            let doc = &s.doc()?.doc;
            let first = story.iter().find_map(|id| match doc.node(*id).map(|node| &node.kind) {
                Some(NodeKind::Text(t)) if t.runs.iter().any(|r| !r.text.is_empty()) => Some((*id, t.plain_text())),
                _ => None,
            });
            let Some((id, plain)) = first else { return Err(super::bad(command, SELECT_CHARACTERS)) };
            (id, plain, 0, usize::MAX)
        };
        let mut start = if a < b { a } else { vectorcraft_text::edit::prev_char(&plain, a) };
        let mut end = plain.get(start..).and_then(|rest| rest.chars().next()).map_or(start, |c| start + c.len_utf8());
        if end == start || (a == b && start == a) {
            return Err(super::bad(command, SELECT_CHARACTERS));
        }
        if takes(command, "end") {
            let [before, after] = span;
            start -= plain[..start].chars().rev().take(before).map(char::len_utf8).sum::<usize>();
            end += plain[end..].chars().take(after).map(char::len_utf8).sum::<usize>();
            out.insert("end".into(), json!(end));
        }
        out.extend([("id".to_string(), json!(id.0)), ("start".to_string(), json!(start))]);
        return Ok(Some(out));
    }
    if let Some(first) = story.first() {
        if takes(command, "ids") {
            out.insert("ids".into(), json!(numbers(&story)));
        } else {
            out.insert("id".into(), json!(first.0));
            if takes(command, "story") {
                out.insert("story".into(), Value::Bool(true));
            }
        }
        return Ok(Some(out));
    }
    out.insert("id".into(), json!(id.0));
    let (start, end) = (a.min(b), a.max(b));
    let range = if start < end {
        Some((start, end))
    } else if sets_only_kerning(command, p) {
        // A caret stands for the pair it is in, or for the space before the first character of a line.
        let (target, before) = vectorcraft_text::edit::caret_kerning_target(&plain, start).unwrap_or((start..start, false));
        return Ok(Some(with_kerning(out, p, (target.start, target.end), before)));
    } else {
        match at_caret {
            AtCaret::Paragraph if !sets_characters(p) => Some((start, start)),
            AtCaret::Frame | AtCaret::Paragraph | AtCaret::Character => None,
            // A new reading takes away the one at the caret, and has no characters to go over there.
            AtCaret::Place if command == RUBY && given(p, "text").is_some() => return Err(super::bad(command, SELECT_CHARACTERS)),
            AtCaret::Place => Some((start, start)),
        }
    };
    let Some((start, end)) = range else { return Ok(Some(out)) };
    if sets_only_kerning(command, p) {
        return Ok(Some(with_kerning(out, p, (start, end), false)));
    }
    out.insert("start".into(), json!(start));
    if takes(command, "end") {
        out.insert("end".into(), json!(end));
    }
    Ok(Some(out))
}

/// Whether the param `key` names the text or says how a setting is applied, and sets nothing itself.
fn sets_nothing(key: &str) -> bool {
    key == TYPE_SELECTION || TARGET_KEYS.contains(&key) || MODIFIER_KEYS.contains(&key)
}

/// Whether `p` sets kerning and nothing else, as the Character panel's Kerning field does. A null
/// param counts as left out.
fn sets_only_kerning(command: &str, p: &Value) -> bool {
    let set = p.as_object().into_iter().flatten().filter(|(key, value)| !value.is_null() && !sets_nothing(key));
    let mut keys = set.map(|(key, _)| key.as_str()).peekable();
    command == RANGE_STYLE && keys.peek().is_some() && keys.all(|key| matches!(key, "kerning" | "kerningBefore"))
}

fn is_caret_kerning_mode(mode: &str) -> bool {
    mode.eq_ignore_ascii_case("auto") || mode.eq_ignore_ascii_case("optical")
}

/// `out` on bytes `start..end`, with the kerning of `p` set as the space before the character
/// (`before`; Auto and Optical set no space there, and [`CARET_KERNING`] keeps which it was) or after
/// each one.
fn with_kerning(mut out: Map<String, Value>, p: &Value, (start, end): (usize, usize), before: bool) -> Map<String, Value> {
    out.insert("start".into(), json!(start));
    out.insert("end".into(), json!(end));
    let (key, other) = if before { ("kerningBefore", "kerning") } else { ("kerning", "kerningBefore") };
    if given(p, key).is_none()
        && let Some(value) = given(p, other).filter(|v| before || v.is_number())
    {
        let mut value = value.clone();
        if before && let Some(mode) = value.as_str() {
            // Any other text stays in `kerning`, which refuses it.
            if !is_caret_kerning_mode(mode) {
                return out;
            }
            out.insert(CARET_KERNING.into(), json!(mode));
            value = json!(0.0);
        }
        out.insert(key.into(), value);
        out.insert(other.into(), Value::Null);
    }
    out
}

/// Whether `p` holds a character setting, which a caret gives to all the text of the frame.
fn sets_characters(p: &Value) -> bool {
    p.as_object().into_iter().flatten().any(|(key, value)| !value.is_null() && !sets_nothing(key) && takes(RANGE_STYLE, key))
}

/// The selected type objects and those in selected groups, each with every frame of its threaded
/// story, each once. Empty while an object of a symbol instance's art is selected.
pub(crate) fn selected_story_frames(s: &Session) -> Vec<NodeId> {
    let Some(st) = s.active().filter(|st| st.selection.symbol_part.is_none()) else { return Vec::new() };
    let (mut frames, mut taken) = (Vec::new(), std::collections::HashSet::new());
    for selected in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        selected.walk(&mut |child| {
            if matches!(child.kind, NodeKind::Text(_)) && !taken.contains(&child.id) {
                frames.extend(st.doc.story_of(child.id).into_iter().filter(|id| taken.insert(*id)));
            }
        });
    }
    frames
}

/// The frames that [`SELECTED_TEXT`] of `p` names for a command that takes no `ids`.
pub(crate) fn recorded_frames(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    let Some(recorded) = given(p, SELECTED_TEXT) else { return Ok(Vec::new()) };
    if recorded.as_object().is_none_or(|o| o.len() != 1) || given(recorded, "ids").is_none_or(|ids| ids.as_array().is_some_and(Vec::is_empty)) {
        return Err(super::bad(command, "`selectedText` must be {ids}"));
    }
    super::checked_nodes_param(s, recorded, "ids", command, false)
}

/// Why `command` with `p`, which takes the selection, has no text to change now.
pub(crate) fn off_reason(s: &Session, command: &str, p: &Value) -> Option<String> {
    if matches!(command, "charStyle.new" | "paraStyle.new") {
        return None;
    }
    let one_character = at_caret(command, p) == Some(AtCaret::Character);
    if let Some((_, a, b)) = super::textedit::selected_range(s) {
        let no_characters = a == b && ((command == RUBY && given(p, "text").is_some()) || (one_character && a == 0));
        return no_characters.then(|| SELECT_CHARACTERS.to_owned());
    }
    if one_character {
        return Some(SELECT_CHARACTERS.to_owned());
    }
    super::typecmd::text_targets(s, &json!({}), command).err().map(|why| why.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Commands that name a byte range of a type object and take no [`TYPE_SELECTION`], with the reason.
    const NAMED_RANGE_ONLY: [&str; 3] = [
        // It takes the live selection when it names no text, and the app names none.
        "addon.type.textTweaker",
        // They put text in at a place.
        "library.use",
        "text.paste",
    ];

    /// A command that names a range of characters says how an action takes the letters selected when it plays.
    #[test]
    fn commands_with_a_character_range_take_the_type_selection() {
        let ranged: Vec<&str> = crate::command_specs()
            .iter()
            .filter(|spec| spec.journal && spec.params.contains("start?: byte") && super::super::params::takes_key(spec.params, "id"))
            .map(|spec| spec.id)
            .collect();
        assert!(ranged.contains(&RANGE_STYLE), "{ranged:?}");
        for id in ranged {
            assert!(takes(id, TYPE_SELECTION) || NAMED_RANGE_ONLY.contains(&id), "{id} records a range that an action cannot leave out");
        }
        for (id, _) in COMMANDS {
            assert!(takes(id, TYPE_SELECTION), "{id}");
        }
    }

    #[test]
    fn a_step_keeps_text_that_an_earlier_step_made() {
        let recorded = json!({"id": 7, "start": 1, "end": 3, "size": 20, "typeSelection": true});
        let mut selected = recorded.clone();
        leave_out_target(&mut selected);
        assert_eq!(selected, json!({"size": 20, "typeSelection": true}));
        let mut made = recorded;
        made[PICKED_ART] = json!({"/id": "0123456789abcdef:0/1"});
        leave_out_target(&mut made);
        assert_eq!((&made["id"], &made["start"], &made["end"]), (&json!(7), &json!(1), &json!(3)));
        assert_eq!(made.get(TYPE_SELECTION), None);
        for (command, text, place) in
            [(RANGE_STYLE, json!({"ids": [7, 8]}), "/selectedText/ids/0"), (CHANGE_CASE, json!({"id": 7, "start": 1, "end": 3}), "/selectedText/id")]
        {
            let mut selected = json!({"size": 20, "typeSelection": true, "selectedText": text});
            crate::command_sets::strip_replay_only(command, &mut selected);
            let mut made = selected.clone();
            leave_out_target(&mut selected);
            assert_eq!(selected, json!({"size": 20, "typeSelection": true}), "{command}");
            made[PICKED_ART] = json!({(place): "0123456789abcdef:0/1"});
            leave_out_target(&mut made);
            assert_eq!((&made[SELECTED_TEXT], made.get(TYPE_SELECTION)), (&text, None), "{command}");
            // The step of an action that is recorded again while it plays.
            let played = made.clone();
            crate::command_sets::strip_replay_only(command, &mut made);
            assert_eq!(made, played, "{command}");
            let mut unmarked = json!({"size": 20, "selectedText": text});
            crate::command_sets::strip_replay_only(command, &mut unmarked);
            assert_eq!(unmarked, json!({"size": 20}), "{command}");
        }
        let mut named = json!({"id": 7, "start": 1, "end": 3});
        leave_out_target(&mut named);
        assert_eq!(named, json!({"id": 7, "start": 1, "end": 3}));
    }

    #[test]
    fn a_batch_leaves_out_only_the_targets_from_the_selection() {
        let mut batch = json!({"commands": [
            {"command": RANGE_STYLE, "params": {"id": 7, "start": 1, "end": 3, "size": 20, "typeSelection": true,
                (PICKED_ART): {"/id": "0123456789abcdef:0/1"}}},
            {"command": RANGE_STYLE, "params": {"id": 8, "start": 0, "end": 2, "size": 30, "typeSelection": true}}
        ]});
        leave_out_step_targets("command.batch", &mut batch);
        assert_eq!(batch["commands"][0]["params"], json!({"id": 7, "start": 1, "end": 3, "size": 20, (PICKED_ART): {"/id": "0123456789abcdef:0/1"}}));
        assert_eq!(batch["commands"][1]["params"], json!({"size": 30, "typeSelection": true}));
    }
}
