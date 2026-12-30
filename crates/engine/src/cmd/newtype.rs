//! The character settings chosen with no type selected, which the Type tools give the type they
//! make next (`text.newTypeStyle`): with no type selected, the font, spacing, scale and OpenType
//! settings chosen apply to new type
//! ([Line and character spacing](https://helpx.adobe.com/illustrator/using/line-character-spacing.html),
//! [Formatting type](https://web.archive.org/web/20250805212800/https://helpx.adobe.com/illustrator/using/formatting-type.html)).
//!
//! A document keeps them while it is open ([`crate::DocState::new_type_attrs`]) as the attributes
//! that differed from what new type has without them when they were chosen, and a language or
//! Character Alignment chosen that new type has from the preferences or a Japanese interface. They
//! are no part of the document: not saved, no undo step, and the revision stays. A canceled preview
//! or undo scope puts them back.

use std::sync::Arc;

use craft_geom::Point;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{CharStyle, TextObject, TextRun};

use super::textedit::CharChange;
use super::textstyles::{char_attrs, with_stored_char_attrs};
use super::{CommandSpec, Result, Session, bad, cmd, given, has_doc, switch_or};

pub(crate) const ID: &str = "text.newTypeStyle";

/// The keys of `text.setRangeStyle` that new type takes no setting from: the characters it styles,
/// the paints (new type takes [Normal Character Style]'s, #7975) and what belongs to one character.
const NOT_FOR_NEW_TYPE: [&str; 16] = [
    "id",
    "start",
    "end",
    "story",
    super::type_selection::TYPE_SELECTION,
    super::type_selection::SELECTED_TEXT,
    super::type_selection::CARET_KERNING,
    "keepLineGap",
    "fill",
    "stroke",
    "keepModel",
    "strokeWidth",
    "strokeOptions",
    "kerningBefore",
    "glyphAlternate",
    "glyphSpan",
];

/// The attributes of a face, kept together: a style name or an axis setting means nothing in
/// another family.
const FACE: [&str; 4] = ["font_family", "font_style", "font_version", "fontAxes"];

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "text.newTypeStyle",
        "Character Settings for New Type",
        [],
        None,
        "{reset?: bool = false (first go back to [Normal Character Style] with the charAttrs of [Normal Paragraph Style] over it), …character settings of text.setRangeStyle} choose the character settings the Type tools give new type in the active document, what the Character and OpenType panels, the Control panel and the font menus do with no type selected; settings left out stay as chosen, and with none given nothing changes. id, start, end, story, typeSelection, selectedText, caretKerning, keepLineGap, fill, stroke, keepModel, strokeWidth, strokeOptions, kerningBefore, glyphAlternate and glyphSpan are refused. Kept until the document closes: not saved, not undoable. text.create takes them only from its own `attrs` → {attrs: {name: value} (the settings chosen, less a value that new type had already when it was chosen, except a `language` that it had from the Hyphenation preferences, other than the default English: USA, which a style's language replaces, and a `charAlign` that it had from a Japanese interface; a setting stays when a style later gives the same value, until another value is chosen for it or `reset`; as text.create and charStyle.new take them), fontChanged?: bool (with font: whether new type was set in another family before), warning?: text (the font or style set isn't available: new type is drawn in the fallback font or the family's closest style)}",
        has_doc,
        set
    )]
}

/// The character style new type has in the active document when no setting is chosen for it.
fn plain(s: &Session) -> Result<CharStyle> {
    let mut style = super::create::new_type_style(s, &json!({}), ID)?;
    if !super::create::normal_sets_char_align(s) {
        style.char_align = super::create::interface_char_align(s);
    }
    Ok(style)
}

/// `text.newTypeStyle`.
fn set(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(key) = NOT_FOR_NEW_TYPE.iter().find(|k| given(p, k).is_some()) {
        return Err(bad(ID, format!("`{key}` is not a character setting for new type")));
    }
    // `text.setRangeStyle` passes over keys it does not know, so the keys are checked here.
    let range = crate::find_command("text.setRangeStyle").map_or("", |c| c.params);
    let mut keys = p.as_object().into_iter().flat_map(Map::keys);
    if let Some(key) = keys.find(|k| *k != "reset" && !super::params::takes_key(range, k)) {
        return Err(bad(ID, format!("unknown parameter `{key}`; the command takes `reset` and the character settings of text.setRangeStyle")));
    }
    let reset = switch_or(p, "reset", false, ID)?;
    let st = s.doc()?;
    let mut change = CharChange::parse(p, ID, &st.doc.setup)?;
    let chosen = in_setup(st, &st.new_type_attrs);
    if change.is_empty() && !reset {
        return Ok(json!({ "attrs": *chosen }));
    }
    let plain = plain(s)?;
    let before = with_stored_char_attrs(&plain, &chosen, ID)?;
    let mut kept = if reset { Arc::default() } else { chosen.clone() };
    let mut style = if reset { plain.clone() } else { before.clone() };
    // New type is made at its own size: its points are the document's.
    change.localize(&TextObject::point(Point::ZERO, "", style.clone()), ID)?;
    change.apply(&mut style);
    // The language of the preference and the alignment of a Japanese interface follow a style applied
    // later. Chosen here, the same value is the type's own ([`CharStyle::new_type`]). English: USA is
    // the default language, stored as none, and follows a style whoever set it.
    let from_interface = s.japanese_interface() && !super::create::normal_sets_char_align(s);
    for (key, nobody_set) in [("language", plain.new_type.language.is_some()), ("charAlign", from_interface)] {
        if nobody_set
            && given(p, key).is_some()
            && let Some(v) = char_attrs(&style).remove(key)
        {
            Arc::make_mut(&mut kept).insert(key.to_string(), v);
        }
    }
    let attrs = settings(&style, &plain, &kept);
    let mut out = json!({ "attrs": attrs });
    if given(p, "font").is_some() {
        out["fontChanged"] = json!(!super::textedit::same_family(&before, &style));
    }
    let typing = !s.previewing && super::typing_in_progress(s);
    if typing || attrs != *chosen {
        // Not a change to the document, so its revision stays, as with Ignore All.
        let st = s.doc_mut()?;
        st.new_type_attrs = Arc::new(attrs);
        // The journal holds a choice made while typing goes on as a step of its own, so it stays when
        // the typing is canceled. A preview's settings go back.
        if let Some(it) = st.interaction.as_mut().filter(|_| typing) {
            it.new_type_attrs.clone_from(&st.new_type_attrs);
        }
    }
    if change.sets_font() {
        let run = TextRun { text: String::new(), style, inline: None };
        if let Some(w) = super::fonts::set_font_warning(super::fonts::run_fonts(&run).into_iter().collect()) {
            out["warning"] = json!(w);
        }
    }
    Ok(out)
}

/// The settings `attrs` of `st` with their superscript, subscript and small caps in the proportions
/// Document Setup has now, which can have changed, or been undone, since they were chosen.
pub(crate) fn in_setup(st: &crate::DocState, attrs: &Arc<Map<String, Value>>) -> Arc<Map<String, Value>> {
    let mut attrs = attrs.clone();
    if ["position", "small_caps"].iter().any(|k| attrs.contains_key(*k)) {
        super::docsetup::restamp_attrs(&st.doc.setup, Arc::make_mut(&mut attrs));
    }
    attrs
}

/// Whether `text.newTypeStyle` run with `p` only reads the settings chosen, which the journal does
/// not record.
pub(crate) fn only_reads(p: &Value) -> bool {
    p.as_object().is_none_or(|p| p.values().all(Value::is_null))
}

/// The steps of the journal entry `(id, p)`, a batch, that run `text.newTypeStyle`.
pub(crate) fn choosing_steps(id: &str, p: &Value) -> Vec<usize> {
    let steps = p.get("commands").and_then(Value::as_array).filter(|_| id == "command.batch");
    let steps = steps.into_iter().flatten().enumerate();
    steps.filter(|(_, step)| step.get("command").is_some_and(|c| c == ID)).map(|(i, _)| i).collect()
}

/// The attributes of `style` that differ from `plain`'s, and those that still have the value `chosen`
/// holds, which a style can have been given since. A face is taken whole.
fn settings(style: &CharStyle, plain: &CharStyle, chosen: &Map<String, Value>) -> Map<String, Value> {
    let (attrs, plain) = (char_attrs(style), char_attrs(plain));
    let differs = |k: &str| attrs.get(k) != plain.get(k);
    let stays = |k: &str| chosen.get(k).is_some_and(|v| attrs.get(k) == Some(v));
    let face = FACE.iter().any(|k| differs(k)) || FACE.iter().all(|k| stays(k));
    let taken = |k: &str| if FACE.contains(&k) { face } else { differs(k) || stays(k) };
    attrs.iter().filter(|(k, _)| taken(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

impl Session {
    /// The character style the Type tools give new type in the active document with the settings
    /// `attrs` ([`crate::DocState::new_type_attrs`], or [`crate::Interaction::new_type_attrs`] for
    /// those from before a preview), its fill included. `None` without a document.
    pub fn new_type_char_style(&self, attrs: &Arc<Map<String, Value>>) -> Option<CharStyle> {
        let st = self.active()?;
        let plain = plain(self).ok()?;
        if attrs.is_empty() {
            return Some(plain);
        }
        Some(with_stored_char_attrs(&plain, &in_setup(st, attrs), ID).unwrap_or(plain))
    }
}
