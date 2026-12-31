//! Type menu long tail (Change Case, Smart Punctuation, Convert To Area/Point Type, Type on a Path
//! Options, Dynamic Text, Fill with Placeholder Text, Insert Special/Whitespace/Break characters)
//! and the text commands of the Edit menu (Find and Replace, Find Next, Paste without Formatting).

use std::collections::BTreeSet;
use std::ops::ControlFlow;

use craft_geom::{Affine, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{
    AreaFit, CharStyle, Document, Justify, LockedArtboards, Node, NodeId, NodeKind, ParaStyle, QuoteContext, Quotes, TabAlign, TabStop, TextKind,
    TextObject, TextRun,
};
use vectorcraft_text::LineInfo;

use super::edit::check_named_editable;
use super::object::choice;
use super::textedit::CharChange;
use super::textstyles::PlainType;
use super::threads::ThreadIndex;
use super::typecmd::{area_text, block_gaps, needed_room, refresh_bounds};
use super::{
    CommandSpec, EngineError, Result, Session, bad, checked_ids_param, cmd, find_command, has_clipboard, has_doc, has_selection, in_range, index_opt,
    named_id, named_ids, number_in, object_param, switch_or, targets, text_param,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "type.changeCase",
            "Change Case",
            ["Type", "Change Case"],
            None,
            "{case: \"upper\"|\"lower\"|\"title\"|\"sentence\", ids?|id?, start?, end? (byte offsets between characters; an offset inside a character is refused), selectedText?: {id, start, end}|{ids} (the journal records the Type tool's selection here, for a replay), typeSelection?: bool = false (as text.setFormat)} change the case of the named type. Without ids, id, start and end: of the characters the Type tool has selected, which stay selected, or of every frame of the story after Select All in threaded text, and with no characters selected of the selected type objects → {ids, end? (with a range: where the changed characters end)}",
            has_selected_text,
            change_case
        ),
        cmd!(
            "type.smartPunctuation",
            "Smart Punctuation…",
            ["Type"],
            None,
            "{fiLigatures?: false (ff, fi, ffi → the ligatures U+FB00, U+FB01, U+FB03), flLigatures?: false (ff, fl, ffl → U+FB00, U+FB02, U+FB04), quotes?: true (straight quotes become the Document Setup quotes, and ' between two Latin, Greek, Cyrillic or Armenian letters, or after a Greek word that loses its last vowel, such as απ' and κι', ’), spaces?: false (two or more spaces after a period → one), dashes?: true (-- → en dash, --- → em dash), ellipsis?: true (... → …), fractions?: false (1/2, 1/4, 3/4 and the other fractions Unicode encodes as one character, with no digit, slash or decimal point next to them, → ½, ¼, ¾ …), scope?: \"selection\"|\"document\"} the selected type, or every text object with scope document or nothing selected; a ligature or a fraction is written only where the run's font has a glyph for it. Nothing to replace records no undo step → {changed: text objects changed, replaced: {fiLigatures, flLigatures, quotes, spaces, dashes, ellipses, fractions}: how many of each were replaced}",
            has_doc,
            smart_punctuation
        ),
        cmd!(
            "type.convertToAreaType",
            "Convert To Area Type",
            ["Type"],
            None,
            "{ids?|id? (point type that is hidden, locked or on a locked artboard is refused)} point type → area type in a frame around its lines, which stay where they are: the frame's top is as far above the first line as the default first baseline puts it, so letters can reach out of the frame, the frame holds the paragraphs' indents, which change where paragraphs are aligned to different sides, a line its alignment justifies stretches to the room between its indents, and the text gets the default text.areaOptions but its fit, wordGap and lineGap → {ids}",
            |s| has_selected_text_kind(s, |kinds| kinds.point, "select point type"),
            to_area
        ),
        cmd!(
            "type.convertToPointType",
            "Convert To Point Type",
            ["Type"],
            None,
            "{ids?|id? (area type that is hidden, locked or on a locked artboard is refused)} area type → point type; soft line wraps, also the one before text that does not fit, become forced line breaks (U+2028), which keep their paragraphs as they are, the hyphens of hyphenated words become text, a frame of threaded text leaves its thread with the text it holds, and Dynamic Text (Block) is turned off, keeping the sizes it set → {ids}",
            |s| has_selected_text_kind(s, |kinds| kinds.area, "select area type"),
            to_point
        ),
        cmd!(
            "type.pathOptions",
            "Type on a Path Options…",
            ["Type", "Type on a Path"],
            None,
            "{ids?|id?, start?: -1000000..1 (below 0 only on an open path), end?: 0..1|null, flip?: bool, effect?: rainbow|skew|3dRibbon|stairStep|gravity, alignToPath?: ascender|descender|center|baseline, spacing?: pt -1000..1000} set the selected type on a path's options: start and end place its start and end brackets as fractions of the path's length (end null: the end of the path, or once round a closed path); on an open path a start below 0 starts the text that far before the path's start, and the characters whose middle falls before it are not drawn (on a closed path it is the path's start), and flip then turns the type to the other side of its path (the path runs the other way, the brackets swap ends); alignToPath runs each character's em box top (ascender), font bounding box bottom (descender), half the height of its H's top above the baseline (center) or baseline along the path, by the character's own font, size and vertical scale (vertical type: half an em either way, or none for center); none given: query → the first object's {start, end, flip: false, effect, alignToPath, spacing}",
            |s| has_selected_text_kind(s, |kinds| kinds.on_path, "select type on a path"),
            path_options
        ),
        cmd!(
            "type.pathCenter.top",
            "Center on Top",
            ["Type", "Type on a Path"],
            None,
            "{ids?|id?} slide the selected type on a closed path along it so that the middle of the span between its start and end brackets lands on the path's topmost point as the object is drawn (after its transform, so a rotated, scaled or skewed path is measured as it appears; on a level stretch such as a rectangle's top edge, its middle; with several separate topmost points, the middle of the shortest part of the path that holds them all), keeping the span's length (a full turn stays a full turn), and set the first paragraph's alignment to Center unless it is Center or Justify Center, so the type is centered there. Point type and area type in the selection are left as they are. Type on an open or compound path, type in a thread, and type on a path with no length or no height are refused with an error that names them, and nothing changes. When every object is already centered there, nothing changes and no undo step is recorded → {ids, start, end} (the first object's brackets)",
            has_closed_path_type,
            path_center_top
        ),
        cmd!(
            "type.pathCenter.bottom",
            "Center on Bottom",
            ["Type", "Type on a Path"],
            None,
            "{ids?|id?} as type.pathCenter.top, on the path's bottommost point as drawn. The type is not flipped: on the bottom of a path that runs clockwise it reads upside down until Type on a Path Options › Flip turns it → {ids, start, end} (the first object's brackets)",
            has_closed_path_type,
            path_center_bottom
        ),
        cmd!(
            "type.dynamicText",
            "Dynamic Text",
            ["Type"],
            None,
            "{ids?|id?, on?: bool, wordGap?: % of a word space 0..1000 (100), lineGap?: pt -1296..1296 (0)} turn Dynamic Text on or off for the selected type on a path and area type, or turn it on for point type (on omitted: the opposite of the first object's setting, point type counting as off, or on when a gap is given). On type on a path, the layout scales the text by one factor (every character's size, leading and baseline shift; Type on a Path Options › Spacing stays) so that it fills the span between its start and end brackets, larger or smaller, and fits it again after every edit to the text, the path or the brackets; the first character's size moves in steps of 0.1 pt within 0.1 to 1,296 pt, and at 0.1 pt text that still runs past the end bracket overflows. The stored sizes keep their proportions. On area type it is Block: each line as typed (each paragraph, and each forced line break in one; lines are not broken again) is set to the frame's width, less the inset, the gutters and the paragraph's indents, by changing its font size only: its first character's size, in steps of 0.1 pt within 0.1 to 1,296 pt, the line's other characters keeping their proportions to it, with baseline shifts following. Every character's leading is its size plus lineGap (a leading change on the text, from text.setStyle, text.setRangeStyle, type.step, a character style or Text Tweaker, sets lineGap to the new leading less the size of the first character changed), and the layout sets every paragraph with wordGap as its Desired word spacing, its Minimum or Maximum moving out to wordGap when wordGap lies outside it (the paragraphs keep their own Justification… values, which apply again when Block is off; the gaps are area type's, and are kept while Block is off; a gap with no area type in the selection, and no point type it turns into area type, is an error). The sizes are written into the characters and fitted again after every edit to the text or the frame, in the same undo step; at a size limit a line can be narrower than the frame or wrap. An empty line keeps its size. Block replaces Auto Size and Shrink Text to Fit (Area Type Options › Block is the same setting). Off, the text keeps the sizes it was drawn at. Turning it on turns point type into area type with Block on, with the default Area Type Options but the gaps (options kept from an earlier frame do not carry over): the frame is as wide (along the lines) as the widest line as typed with its paragraph's indents, so that line keeps its size and sits where it was (by its own alignment), the other lines are set to that width (when negative indents take more than that line's width, the frame is as wide as the line, and Block makes it larger), and the frame then grows in depth (down, or to the left for vertical type) to hold every fitted line, around any Text Wrap objects above it; the gaps apply to it as to area type. Point type with no line to fit (empty, or only spaces and breaks) is left as it is, and so is point type when it is turned off; a selection holding type in a thread is refused (threading type turns Dynamic Text off, keeping its drawn sizes). When nothing changes, no undo step is recorded → {on, ids, fitScale (the first object's factor; 1 when off and for area type), wordGap?, lineGap? (the first area type's; left out without area type)}",
            has_dynamic_type,
            dynamic_text
        ),
        cmd!(
            "type.dynamicTextPreset",
            "Dynamic Text Presets",
            ["Type", "Dynamic Text Presets"],
            None,
            "{preset: \"circle\"|\"arch\"|\"bow\", position?: \"above\"|\"center\"|\"below\", flip?: bool, ids?|id?} put the selected point type and type on a path on a new path of the preset's shape with Dynamic Text on, so the text is sized to fill it (see type.dynamicText). Circle: a circle as wide as the text, the text running clockwise round all of it from its bottom; Arch: an arc of a circle bulging upward over 120°, as wide as the text; Bow: the same arc bulging downward. The width is, for point type, the length on the page of the longer side of the text's bounds, and for type on a path the longer side of its path's bounds on the page (so the same preset again leaves it as it is); the new path is centered where they were, and the shape is upright on the page when the object is rotated or scaled. position (omitted: above) sets Type on a Path Options › Align to Path: above stands the type on the path (descender), center centers it on the path (center), below hangs it from the path (ascender); flip true then turns the text to the other side of its path, running the other way. Type on a Path Options › effect and spacing stay. Area type in the selection is left as it is; a selection holding type on a path in a thread is refused. When nothing changes, no undo step is recorded → {ids, fitScale (the first object's factor)}",
            has_preset_type,
            dynamic_text_preset
        ),
        cmd!(
            "type.fillPlaceholder",
            "Fill with Placeholder Text",
            ["Type"],
            None,
            "{ids?|id?} replace selected text with placeholder text (area type is filled to its frame) → {ids}",
            has_selected_text,
            fill_placeholder
        ),
        cmd!(
            "type.insert",
            "Insert Character",
            ["Type"],
            None,
            "{char: \"bullet\"|\"copyright\"|\"ellipsis\"|\"paragraph\"|\"registered\"|\"section\"|\"trademark\"|\"emDash\"|\"enDash\"|\"discretionaryHyphen\"|\"nonBreakingHyphen\"|\"doubleLeftQuote\"|\"doubleRightQuote\"|\"singleLeftQuote\"|\"singleRightQuote\"|\"emSpace\"|\"enSpace\"|\"hairSpace\"|\"sixthSpace\"|\"thinSpace\"|\"nonBreakingSpace\"|\"figureSpace\"|\"punctuationSpace\"|\"thirdSpace\"|\"quarterSpace\"|\"tab\"|\"forcedLineBreak\"|\"paragraphReturn\" | text: string | code: Windows Alt+0 code (0–255 in Windows-1252, a Unicode code point above: 176 → °, 151 → —) | unicode: hex code point (\"00B0\" or \"U+00B0\"), font?: font family of the inserted text (default: the font of the text it goes into; without `style`, its closest style to that text's), style?: font style of the inserted text, ids?|id?: object ids (default: the selection)} insert at the Type tool's caret, replacing its selection, while it edits text and no ids are given; otherwise append to the selected text objects. The inserted text takes the size, color and other formatting of the text it goes into, whatever `font` is. forcedLineBreak is U+2028, a new line in the same paragraph; paragraphReturn is a line feed, which starts a new paragraph → {ids, warning?: text (the font or style isn't available: the inserted text is drawn in the fallback font or the family's closest style), warningDetails?: [each warning by itself]}",
            has_text_to_insert_in,
            insert_char
        ),
        cmd!(
            "edit.findReplace",
            "Find and Replace…",
            ["Edit"],
            None,
            "{find?, replace?: \"\", matchCase?: false, wholeWord?: false, hiddenLayers?: false, lockedLayers?: false, ids?, query?} replace every match in the type the search reaches (or in ids, whatever their layers), as one undo step → {count (every match), replaced (the matches that did not already read as `replace`)}; or, when `query` is given, run a structured multi-condition Search & Replace query with structured `replace` (text, fill/stroke color or swatch, stroke weight, opacity, font, font size, name, or a fitted shape template) → {matched, updated, skipped}. The structured search has up to three conditions and checks text hits against their matching style runs, including hits spanning runs when no style condition restricts them. A shape template that is not a plain path is skipped for objects inside compounds. The legacy `find` form keeps each text match inside one style run. The legacy form reaches visible, unlocked type on visible, unlocked layers, off locked artboards; hiddenLayers adds the type of hidden layers and sublayers and lockedLayers that of locked ones, while a hidden or locked object or group keeps its type out. When nothing matches, or every match already reads as `replace`, nothing changes and no undo step is recorded.",
            has_doc,
            find_replace
        ),
        cmd!(
            "edit.findNext",
            "Find Next",
            ["Edit"],
            None,
            "{find, matchCase?: false, wholeWord?: false, backwards?: false, hiddenLayers?: false, lockedLayers?: false, from?: {id, start, end} (a match this command returned, or the range edit.replaceMatch returned)} find the next match of `find` in the type edit.findReplace reaches and select its type object → {id, start, end (the match's bytes in the object's plain text), index (its place among all the matches, from 1), count, selected} or {id: null, count: 0}. The search visits type objects from the top of the stacking order down and each object's matches in reading order; backwards visits the objects from the bottom up and each object's matches from the last. It goes on after `from` and, past the last match, starts again at the first. Without `from` it goes on after the first selected type object, and with no type selected, or with a null `from`, it starts at the first match. A match on a hidden or locked layer is returned with selected false and the selection stays as it is. Nothing is recorded for undo.",
            has_doc,
            find_next
        ),
        cmd!(
            "edit.replaceMatch",
            "Replace",
            [],
            None,
            "{find, replace?: \"\", matchCase?: false, wholeWord?: false, id, start, end} replace one match of `find`, the bytes start..end of type object id as edit.findNext returns them, with `replace`, as one undo step → {id, start, end (the replacement's bytes; pass them to edit.findNext as `from` to go on), replaced}. Bytes that are no match of `find` are refused. When the match already reads as `replace`, nothing changes, no undo step is recorded and replaced is false.",
            has_doc,
            replace_one
        ),
        cmd!(
            "edit.pasteWithoutFormatting",
            "Paste without Formatting",
            ["Edit"],
            Some("Cmd+Alt+V"),
            "{center?, artboardsAt?: [x, y], dx?, dy?, swatchConflict?, profileMismatch?} paste as edit.paste; pasted text takes the attributes of the document's [Normal Character Style] and [Normal Paragraph Style] (one run), in the document's language, and leaves its character and paragraph styles behind, as do the labels of pasted graphs, which take a new graph's label character style and paragraph attributes (keeping their alignment); a pasted graph no longer keeps its labels' character and paragraph formats, so a later redraw sets them the same way → {ids, added, merged, renamed}",
            has_clipboard,
            paste_plain
        ),
    ]
}

/// The kinds of type among the selected objects and their descendants.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TextKinds {
    pub(super) point: bool,
    pub(super) area: bool,
    pub(super) on_path: bool,
}

/// The selected objects and [`TextKinds`] of the last [`selected_text_kinds`], with the document
/// version they belong to. It is held weakly, so its address is not reused while it is kept, and an
/// edit in place moves it.
type KeptTextKinds = Option<(std::sync::Weak<Document>, Vec<NodeId>, TextKinds)>;

thread_local! {
    static TEXT_KINDS: std::cell::RefCell<KeptTextKinds> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many times [`selected_text_kinds`] walked the selected objects on this thread.
    static TEXT_KINDS_FOUND: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The kinds of type the selection holds, found once for each document version and set of selected
/// objects and kept on this thread: the enabled checks of the type commands all read it.
fn selected_text_kinds(st: &crate::DocState) -> TextKinds {
    let at = std::sync::Arc::as_ptr(&st.doc);
    TEXT_KINDS.with_borrow_mut(|kept| {
        if let Some((doc, objects, kinds)) = kept.as_ref()
            && doc.as_ptr() == at
            && *objects == st.selection.objects
        {
            return *kinds;
        }
        #[cfg(test)]
        TEXT_KINDS_FOUND.set(TEXT_KINDS_FOUND.get() + 1);
        let mut kinds = TextKinds::default();
        let mut note = |child: &vectorcraft_doc::Node| {
            if let NodeKind::Text(text) = &child.kind {
                match text.kind {
                    TextKind::Point => kinds.point = true,
                    TextKind::Area { .. } => kinds.area = true,
                    TextKind::OnPath { .. } => kinds.on_path = true,
                }
            }
            if kinds.point && kinds.area && kinds.on_path { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        };
        for id in &st.selection.objects {
            if st.doc.node(*id).is_some_and(|node| node.try_walk(&mut note).is_break()) {
                break;
            }
        }
        *kept = Some((std::sync::Arc::downgrade(&st.doc), st.selection.objects.clone(), kinds));
        kinds
    })
}

/// The selection holds type of a kind the command works on, itself or inside the selected objects.
/// `reason` is why the command is off for a selection whose type is all of other kinds.
pub(super) fn has_selected_text_kind(s: &Session, takes: fn(TextKinds) -> bool, reason: &str) -> std::result::Result<(), String> {
    has_selection(s)?;
    let kinds = selected_text_kinds(s.active().ok_or("no document open")?);
    if takes(kinds) {
        Ok(())
    } else if kinds == TextKinds::default() {
        Err(NO_TEXT_SELECTED.into())
    } else {
        Err(reason.into())
    }
}

/// Why a type command is off, or refused, for objects without type.
const NO_TEXT_SELECTED: &str = "no text objects selected";

/// A selected object or one of its descendants is type of any kind.
pub(crate) fn has_selected_text(s: &Session) -> std::result::Result<(), String> {
    has_selected_text_kind(s, |kinds| kinds != TextKinds::default(), NO_TEXT_SELECTED)
}

/// `type.insert` is enabled for [`has_selected_text`], and with other objects selected while the
/// Type tool edits type, as it inserts at the tool's caret.
fn has_text_to_insert_in(s: &Session) -> std::result::Result<(), String> {
    has_selected_text(s).or_else(|why| {
        if has_selection(s).is_err() || !s.tool_has_text_selection() {
            return Err(why);
        }
        let edited = s.tool_options().get("editing").and_then(Value::as_u64).map(NodeId);
        let edits_type = edited.and_then(|id| s.active()?.doc.node(id)).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)));
        if edits_type { Ok(()) } else { Err(why) }
    })
}

/// Text objects among `ids` and their descendants.
pub(crate) fn text_ids(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let paths = d.index_paths(ids.iter().copied());
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for id in ids {
        if let Some(n) = paths.get(id).and_then(|p| d.node_at(p)) {
            n.walk(&mut |c| {
                if matches!(c.kind, NodeKind::Text(_)) && seen.insert(c.id) {
                    out.push(c.id);
                }
            });
        }
    }
    out
}

fn texts(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = targets(s, p)?;
    let t = text_ids(&s.doc()?.doc, &ids);
    if t.is_empty() {
        return Err(bad(cmd, "no text objects selected"));
    }
    Ok(t)
}

/// Is there type among `ids` ([`texts`]) of the kind `cmd` converts, which `takes` tells? Type of that
/// kind that the params `p` name, itself or by an object holding it, and that can't be edited is an
/// error ([`check_named_editable`]).
fn converts(s: &Session, p: &Value, ids: &[NodeId], takes: fn(&TextKind) -> bool, cmd: &str) -> Result<bool> {
    let d = &s.doc()?.doc;
    let taken = |id: &NodeId| matches!(d.node(*id).map(|n| &n.kind), Some(NodeKind::Text(t)) if takes(&t.kind));
    let found: Vec<NodeId> = ids.iter().copied().filter(taken).collect();
    check_named_editable(s, p, &found, cmd)?;
    Ok(!found.is_empty())
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

/// Moves the ends of `t`'s ruby spans to where the text before them is now. `moved` holds places in
/// the text, each as its byte offset before and after the text was rewritten, in order. An end
/// between two of them keeps its distance from the first.
fn move_ruby(t: &mut TextObject, moved: &[(usize, usize)]) {
    let to_new = |v: usize| {
        let k = moved.partition_point(|&(old, _)| old <= v).saturating_sub(1);
        moved.get(k).map_or(v, |&(old, new)| new + (v - old.min(v)))
    };
    for span in &mut t.ruby {
        (span.start, span.end) = (to_new(span.start), to_new(span.end));
    }
    t.normalize_ruby();
}

/// Rewrite every run of the given text objects with `f(run text, its byte offset in the text
/// object, state, resized)`. `f` adds to `resized` the end of each character whose length in bytes
/// it changes, as its offset in the run before and after, so that ruby stays over its characters.
/// The state starts afresh for each object, except that a frame given right after
/// the frame before it in a threaded story goes on with that frame's state, so the frames of a story
/// in thread order read as one text (#8521). `before`, the text read ahead of the first object, sets
/// the state it starts with and is not rewritten. When no run changes, the document and its undo
/// history stay as they are.
fn edit_runs<S: Default>(
    s: &mut Session,
    label: &str,
    ids: &[NodeId],
    before: &str,
    f: impl Fn(&str, usize, &mut S, &mut Vec<(usize, usize)>) -> String,
) -> Result<usize> {
    super::overprint::edit_counted(s, label, |d| {
        let mut changed = 0;
        let mut st = S::default();
        f(before, 0, &mut st, &mut vec![]);
        // Rewriting runs leaves the threads and the kinds of type as they are. The first object
        // follows none, so only the stories of the others are looked up.
        let links = match ids {
            [_, rest @ ..] if !rest.is_empty() => super::threads::story_links(d, rest),
            _ => Default::default(),
        };
        let mut last: Option<NodeId> = None;
        for id in ids {
            let follows = last.is_none_or(|l| links.contains(&(l, *id)));
            last = Some(*id);
            if !follows {
                st = S::default();
            }
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let mut any = false;
            let (mut at, mut new_at) = (0, 0);
            let mut moved = vec![(0, 0)];
            for r in t.runs.iter_mut() {
                let (start, new_start) = (at, new_at);
                at += r.text.len();
                // Inline graphics are art, not characters to rewrite.
                if r.inline.is_some() {
                    new_at += r.text.len();
                    continue;
                }
                let mut resized = vec![];
                let n = f(&r.text, start, &mut st, &mut resized);
                moved.extend(resized.into_iter().map(|(old, new)| (start + old, new_start + new)));
                new_at += n.len();
                if n != r.text {
                    r.text = n;
                    any = true;
                }
            }
            if any {
                changed += 1;
                if moved.len() > 1 {
                    move_ruby(t, &moved);
                }
                refresh_bounds(t);
            }
        }
        Ok(changed)
    })
}

// ---------- Change Case ----------

/// Does `c` take a capital at the start of a word or sentence? Georgian has no word capitals:
/// Mtavruli is a separate all-caps style, so title and sentence case leave Mkhedruli (and turn
/// Mtavruli back into) lower case. Upper case still gives Mtavruli, as Unicode defines it.
fn capitalizes(c: char) -> bool {
    !matches!(c, '\u{10D0}'..='\u{10FF}' | '\u{1C90}'..='\u{1CBF}')
}

#[derive(Default)]
struct CaseState {
    /// Previous character (across runs).
    prev: Option<char>,
    /// Sentence start pending (sentence case).
    sentence: bool,
    started: bool,
}

fn change_case(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.changeCase";
    let case = text_param(p, "case", C)?.ok_or_else(|| bad(C, "missing case"))?.to_ascii_lowercase();
    if !["upper", "uppercase", "lower", "lowercase", "title", "sentence"].contains(&case.as_str()) {
        return Err(bad(C, "case must be upper|lower|title|sentence"));
    }
    let (named, kept) = case_text(s, p, C)?;
    let p = named.as_ref().unwrap_or(p);
    let ids = texts(s, p, C)?;
    // With `start`/`end` (the characters the Type tool selects) only those characters change; title
    // and sentence case still read the words and sentences around them, in the frames of its
    // threaded story before this one too (#8521). With a range the result's `end` is where the
    // changed characters end now: a case can be longer or shorter in bytes (`ſ` upper case is `S`),
    // and only those characters count, not the text a threaded story flows into or out of the frame.
    let mut before = String::new();
    let range = match super::typecmd::TextRange::parse(p, C)? {
        None => None,
        Some(range) => {
            let [id] = ids[..] else { return Err(bad(C, "`start` and `end` take one text object")) };
            let doc = &s.doc()?.doc;
            let Some(NodeKind::Text(t)) = doc.node(id).map(|n| &n.kind) else { return Err(bad(C, "no text objects selected")) };
            for frame in doc.story_of(id).into_iter().take_while(|f| *f != id) {
                if let Some(NodeKind::Text(f)) = doc.node(frame).map(|n| &n.kind) {
                    f.runs.iter().filter(|r| r.inline.is_none()).for_each(|r| before.push_str(&r.text));
                }
            }
            let (a, b) = range.bytes(t);
            // An offset inside a character would change that character only in part.
            let text: String = t.runs.iter().map(|r| r.text.as_str()).collect();
            if !text.is_char_boundary(a) || !text.is_char_boundary(b) {
                return Err(bad(C, "`start` and `end` must not fall inside a character"));
            }
            Some((a, b))
        }
    };
    // The first call reads `before`, which only sets the state.
    let seeding = std::cell::Cell::new(true);
    let grown = std::cell::Cell::new(0isize);
    edit_runs::<CaseState>(s, "Change Case", &ids, &before, |text, start, st, resized| {
        let seed = seeding.replace(false);
        if !st.started {
            st.started = true;
            st.sentence = true;
        }
        let mut out = String::with_capacity(text.len());
        for (i, c) in text.char_indices() {
            let changes = !seed && range.is_none_or(|(a, b)| (a..b).contains(&(start + i)));
            let was = out.len();
            let mut put = |cased: &mut dyn Iterator<Item = char>| {
                if changes {
                    out.extend(cased);
                } else {
                    out.push(c);
                }
            };
            match case.as_str() {
                "upper" | "uppercase" => put(&mut c.to_uppercase()),
                "lower" | "lowercase" => put(&mut c.to_lowercase()),
                "title" => {
                    if capitalizes(c) && st.prev.is_none_or(|p| p.is_whitespace() || matches!(p, '-' | '(' | '"' | '“' | '/')) {
                        put(&mut c.to_uppercase())
                    } else {
                        put(&mut c.to_lowercase())
                    }
                }
                _ => {
                    if c.is_alphabetic() && st.sentence {
                        if capitalizes(c) {
                            put(&mut c.to_uppercase());
                        } else {
                            put(&mut c.to_lowercase());
                        }
                        st.sentence = false;
                    } else {
                        put(&mut c.to_lowercase());
                    }
                    if matches!(c, '.' | '!' | '?' | '\n') {
                        st.sentence = true;
                    }
                }
            }
            let (length, new_length) = (c.len_utf8(), out.len() - was);
            if new_length != length {
                grown.set(grown.get() + new_length as isize - length as isize);
                resized.push((i + length, out.len()));
            }
            st.prev = Some(c);
        }
        out
    })?;
    let mut out = ids_json(&ids);
    if let Some((start, end)) = range {
        let end = end.saturating_add_signed(grown.get());
        out["end"] = json!(end);
        if let Some(kept) = kept {
            super::panelcmds::keep_changed_selection(s, kept.frame, kept.before + start, end.saturating_sub(start), kept.backward)?;
        }
    }
    Ok(out)
}

/// The Type tool's selection that Change Case changes and selects again.
struct CaseSelection {
    frame: NodeId,
    /// The bytes of the story's text in the frames before `frame`.
    before: usize,
    /// The anchor is at the end of the selection.
    backward: bool,
}

/// The type a Change Case call that names no `ids`, `id`, `start` or `end` changes, as the params that
/// name it: `selectedText` (a replay of the journal), else the characters the Type tool has selected,
/// or every frame of the story after Select All in threaded text. `None` leaves it to the call's own
/// params, or to the selected objects. The journal records the Type tool's selection as `selectedText`,
/// so a replay changes the same characters; an action leaves it out (`REPLAY_ONLY`). With selected
/// characters, the selection to keep comes second.
fn case_text(s: &mut Session, p: &Value, cmd: &str) -> Result<(Option<Value>, Option<CaseSelection>)> {
    // A null `start` or `end` is the key left out.
    let given = |k: &str| super::given(p, k);
    if given("ids").or_else(|| given("id")).is_some() || ["start", "end"].iter().any(|k| given(k).is_some_and(|v| !v.is_null())) {
        return Ok((None, None));
    }
    if let Some(recorded) = super::given(p, "selectedText") {
        let shape = |keys: &[&str]| recorded.as_object().is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)));
        let null_offset = ["start", "end"].iter().any(|k| recorded.get(*k).is_some_and(Value::is_null));
        if (!shape(&["ids"]) && !shape(&["id", "start", "end"])) || null_offset || super::given_objects(s, recorded, cmd)?.is_none() {
            return Err(bad(cmd, "`selectedText` must be {id, start, end} or {ids}"));
        }
        // A replay selects the frame the characters flow into, as the first run did.
        let kept = named_id(recorded)?.map(|frame| CaseSelection { frame, before: story_bytes_before(s, frame), backward: false });
        return Ok((Some(recorded.clone()), kept));
    }
    let Some((id, a, b)) = super::textedit::editing_range(s)? else { return Ok((None, None)) };
    if s.doc()?.doc.node(id).is_none() {
        return Ok((None, None));
    }
    let story = super::textedit::editing_story(s);
    let (text, kept) = if !story.is_empty() {
        (ids_json(&story), None)
    } else if a == b {
        return Ok((None, None));
    } else {
        let options = s.tool_options();
        let backward = options["anchor"].as_u64() > options["caret"].as_u64();
        let kept = CaseSelection { frame: id, before: story_bytes_before(s, id), backward };
        (json!({"id": id.0, "start": a.min(b), "end": a.max(b)}), Some(kept))
    };
    s.note_journal("selectedText", text.clone());
    Ok((Some(text), kept))
}

/// The bytes of the text in the frames before frame `id` of its story.
fn story_bytes_before(s: &Session, id: NodeId) -> usize {
    super::panelcmds::story_frames(s, id).iter().take_while(|(f, _)| *f != id).map(|(_, n)| n).sum()
}

// ---------- Smart Punctuation ----------

/// What Smart Punctuation replaces: each option of its dialog.
struct Punct {
    /// ff, fi and ffi become the ligatures U+FB00, U+FB01 and U+FB03.
    fi_ligatures: bool,
    /// ff, fl and ffl become the ligatures U+FB00, U+FB02 and U+FB04.
    fl_ligatures: bool,
    /// Straight quotes become these quotes (the Document Setup quotes).
    quotes: Option<Quotes>,
    /// Two or more spaces after a period become one.
    spaces: bool,
    /// `--` becomes an en dash and `---` an em dash.
    dashes: bool,
    /// `...` becomes an ellipsis.
    ellipses: bool,
    /// `1/2` and the other fractions [`FRACTIONS`] lists become their one-character forms.
    fractions: bool,
}

/// How many of each replacement Smart Punctuation made.
#[derive(Default)]
struct PunctCounts {
    fi_ligatures: usize,
    fl_ligatures: usize,
    quotes: usize,
    spaces: usize,
    dashes: usize,
    ellipses: usize,
    fractions: usize,
}

/// The text before the run being rewritten, across the runs of one text object.
#[derive(Default)]
struct PunctState {
    /// The characters before the run, back to an inline graphic. Without Smart Quotes, only the last
    /// ones are kept, and whether a quote opens is not read.
    before: QuoteContext,
    /// The number of spaces since the last period, while only spaces follow it.
    after_period: Option<usize>,
}

/// The fractions Expert Fractions writes as one character: every fraction Unicode encodes as a
/// vulgar fraction with a numerator of 1 to 7 and a denominator of 2 to 10.
const FRACTIONS: [(&str, char); 18] = [
    ("1/2", '½'),
    ("1/3", '⅓'),
    ("2/3", '⅔'),
    ("1/4", '¼'),
    ("3/4", '¾'),
    ("1/5", '⅕'),
    ("2/5", '⅖'),
    ("3/5", '⅗'),
    ("4/5", '⅘'),
    ("1/6", '⅙'),
    ("5/6", '⅚'),
    ("1/7", '⅐'),
    ("1/8", '⅛'),
    ("3/8", '⅜'),
    ("5/8", '⅝'),
    ("7/8", '⅞'),
    ("1/9", '⅑'),
    ("1/10", '⅒'),
];

/// `s` with every `from` replaced by `to`, adding the number replaced to `n`.
fn replace_counted(s: String, from: &str, to: &str, n: &mut usize) -> String {
    let found = s.matches(from).count();
    if found == 0 {
        return s;
    }
    *n += found;
    s.replace(from, to)
}

/// Smart Spaces: `text` without the second and later spaces after a period, adding the number of
/// periods whose spaces it shortened to `n`. `after` carries the spaces after a period from one run
/// to the next.
fn smart_spaces(text: &str, after: &mut Option<usize>, n: &mut usize) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match (c, *after) {
            (' ', Some(k)) => {
                *after = Some(k + 1);
                if k >= 1 {
                    if k == 1 {
                        *n += 1;
                    }
                    continue;
                }
            }
            ('.', _) => *after = Some(0),
            _ => *after = None,
        }
        out.push(c);
    }
    out
}

/// The fraction `cs` starts with, and its length in characters: one of [`FRACTIONS`] that no digit,
/// slash or decimal part follows, so `1/25`, `1/2/2026` and `1/2.5` are left as they are. A digit
/// counts in any script.
fn fraction_at(cs: &[char]) -> Option<(usize, char)> {
    FRACTIONS.iter().find_map(|(text, f)| {
        let len = text.chars().count();
        if cs.len() < len || !cs[..len].iter().copied().eq(text.chars()) {
            return None;
        }
        let ends = match &cs[len..] {
            [c, ..] if c.is_numeric() || *c == '/' => false,
            ['.' | ',', d, ..] if d.is_numeric() => false,
            _ => true,
        };
        ends.then_some((len, *f))
    })
}

/// Expert Fractions: `text` with each fraction [`fraction_at`] finds, and no digit, slash or
/// decimal point before, written as one character when `covers` it. `prev` is the character before
/// `text`, and `next` the two characters after it (in the next runs), so a fraction at the end of
/// a run is checked against what follows it.
fn expert_fractions(text: &str, prev: Option<char>, next: [Option<char>; 2], covers: &mut impl FnMut(char) -> bool, n: &mut usize) -> String {
    let mut cs: Vec<char> = text.chars().collect();
    let len_text = cs.len();
    cs.extend(next.into_iter().flatten());
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < len_text {
        let before = if i == 0 { prev } else { Some(cs[i - 1]) };
        let free = !before.is_some_and(|c| c.is_numeric() || matches!(c, '/' | '.' | ','));
        let found = fraction_at(&cs[i..]).filter(|(len, f)| i + len <= len_text && covers(*f));
        if free && let Some((len, f)) = found {
            out.push(f);
            *n += 1;
            i += len;
            continue;
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

/// The ligatures and their letters, longest first, with whether each comes with the ff, fi, ffi
/// option (else with the ff, fl, ffl option). ff comes with both.
const LIGATURES: [(&str, char, bool); 5] =
    [("ffi", '\u{FB03}', true), ("ffl", '\u{FB04}', false), ("ff", '\u{FB00}', true), ("fi", '\u{FB01}', true), ("fl", '\u{FB02}', false)];

/// The ligature options: `text` with the letters of each ligature an option `o` asks for written
/// as the ligature, the longest first, when `covers` it.
fn ligatures(text: &str, o: &Punct, covers: &mut impl FnMut(char) -> bool, n: &mut PunctCounts) -> String {
    let cs: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < cs.len() {
        let found = (cs[i] == 'f').then(|| {
            LIGATURES.iter().find(|(letters, lig, fi)| {
                let on = if *letters == "ff" {
                    o.fi_ligatures || o.fl_ligatures
                } else if *fi {
                    o.fi_ligatures
                } else {
                    o.fl_ligatures
                };
                let len = letters.chars().count();
                on && cs.len() - i >= len && cs[i..i + len].iter().copied().eq(letters.chars()) && covers(*lig)
            })
        });
        if let Some(&(letters, lig, fi)) = found.flatten() {
            out.push(lig);
            // ff counts with the ff, fi, ffi option when that option is on.
            if fi && (letters != "ff" || o.fi_ligatures) {
                n.fi_ligatures += 1;
            } else {
                n.fl_ligatures += 1;
            }
            i += letters.chars().count();
            continue;
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

/// One run's text with the replacements `o` asks for, counted in `n`. Ligatures and fractions are
/// written only where the run's font has a glyph for them. `next` holds the two characters after
/// the run.
fn smarten(text: &str, style: &CharStyle, next: [Option<char>; 2], o: &Punct, st: &mut PunctState, n: &mut PunctCounts) -> String {
    let mut s = if o.spaces { smart_spaces(text, &mut st.after_period, &mut n.spaces) } else { text.to_string() };
    if o.dashes {
        s = replace_counted(s, "---", "—", &mut n.dashes);
        s = replace_counted(s, "--", "–", &mut n.dashes);
    }
    if o.ellipses {
        s = replace_counted(s, "...", "…", &mut n.ellipses);
    }
    // The run's font, looked up once and only for a ligature or a fraction.
    let mut face = None;
    let mut covers = |c: char| {
        face.get_or_insert_with(|| {
            vectorcraft_text::FontDb::global().face_version(&style.font_family, &style.font_style, style.font_version.as_deref())
        })
        .as_ref()
        .is_some_and(|f| f.covers(c))
    };
    if o.fractions && s.contains('/') {
        s = expert_fractions(&s, st.before.last(), next, &mut covers, &mut n.fractions);
    }
    if (o.fi_ligatures || o.fl_ligatures) && s.contains('f') {
        s = ligatures(&s, o, &mut covers, n);
    }
    match &o.quotes {
        Some(q) => {
            let out = q.apply(&s, &mut st.before, next[0]);
            n.quotes += s.chars().zip(out.chars()).filter(|(a, b)| a != b).count();
            out
        }
        None => {
            s.chars().for_each(|c| st.before.push(c));
            s
        }
    }
}

fn smart_punctuation(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.smartPunctuation";
    let quotes = switch_or(p, "quotes", true, C)?;
    let mut o = Punct {
        fi_ligatures: switch_or(p, "fiLigatures", false, C)?,
        fl_ligatures: switch_or(p, "flLigatures", false, C)?,
        quotes: None,
        spaces: switch_or(p, "spaces", false, C)?,
        dashes: switch_or(p, "dashes", true, C)?,
        ellipses: switch_or(p, "ellipsis", true, C)?,
        fractions: switch_or(p, "fractions", false, C)?,
    };
    let document = choice(p, C, "scope", &["selection", "document"])? == Some("document");
    let st = s.doc()?;
    // Quotes in the document's style (Document Setup → Type).
    o.quotes = quotes.then_some(st.doc.setup.quotes);
    let ids = if document || st.selection.is_empty() {
        let mut v = vec![];
        st.doc.walk(|n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                v.push(n.id)
            }
        });
        v
    } else {
        text_ids(&st.doc, &st.selection.objects)
    };
    let mut n = PunctCounts::default();
    let changed = super::overprint::edit_counted(s, "Smart Punctuation", |d| {
        let mut changed = 0;
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let mut st = PunctState::default();
            let mut any = false;
            // The ruby spans' ends, in the plain text as it was. Each run is rewritten in pieces
            // between them, so no replacement crosses one, and `moved` records where each end and
            // each run's start lands in the new text.
            let mut edges: Vec<usize> = t.ruby.iter().flat_map(|r| [r.start, r.end]).collect();
            edges.sort_unstable();
            edges.dedup();
            let mut moved = vec![];
            let (mut old_at, mut new_at) = (0, 0);
            // Inline graphics are art, not characters to rewrite. Each run sees the first two
            // characters of the runs after it, up to the next inline graphic, as they were.
            for i in 0..t.runs.len() {
                let len = t.runs[i].text.len();
                moved.push((old_at, new_at));
                if t.runs[i].inline.is_some() {
                    // A graphic separates the characters on either side of it for Smart Spaces, Expert
                    // Fractions and apostrophes; a quote after it still opens or closes by the
                    // character before it.
                    st.after_period = None;
                    st.before.chars = [None; _];
                    (old_at, new_at) = (old_at + len, new_at + len);
                    continue;
                }
                let mut after = t.runs[i + 1..].iter().take_while(|r| r.inline.is_none()).flat_map(|r| r.text.chars());
                let following = [after.next(), after.next()];
                // Smart Spaces counts no space across a ruby span's end, so it removes no space on
                // the other side of one.
                if edges.binary_search(&old_at).is_ok() {
                    st.after_period = None;
                }
                let r = &mut t.runs[i];
                let mut cuts: Vec<usize> =
                    edges.iter().filter(|&&e| e > old_at && e < old_at + len && r.text.is_char_boundary(e - old_at)).map(|e| e - old_at).collect();
                cuts.push(len);
                let mut new = String::with_capacity(len);
                let mut from = 0;
                for cut in cuts {
                    if from > 0 {
                        moved.push((old_at + from, new_at + new.len()));
                        st.after_period = None;
                    }
                    let mut after = r.text[cut..].chars().chain(following.into_iter().flatten());
                    let next = [after.next(), after.next()];
                    new.push_str(&smarten(&r.text[from..cut], &r.style, next, &o, &mut st, &mut n));
                    from = cut;
                }
                (old_at, new_at) = (old_at + len, new_at + new.len());
                if new != r.text {
                    r.text = new;
                    any = true;
                }
            }
            moved.push((old_at, new_at));
            if any {
                changed += 1;
                // Each ruby end moves with the text before it; an end inside a character keeps its
                // distance from the last place recorded before it.
                move_ruby(t, &moved);
                refresh_bounds(t);
            }
        }
        Ok(changed)
    })?;
    Ok(json!({
        "changed": changed,
        "replaced": {
            "fiLigatures": n.fi_ligatures,
            "flLigatures": n.fl_ligatures,
            "quotes": n.quotes,
            "spaces": n.spaces,
            "dashes": n.dashes,
            "ellipses": n.ellipses,
            "fractions": n.fractions,
        },
    }))
}

// ---------- Area / Point conversion ----------

fn to_area(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.convertToAreaType";
    let ids = texts(s, p, C)?;
    // With no point type among the objects, the document and its undo history stay as they are.
    if !converts(s, p, &ids, |kind| matches!(kind, TextKind::Point), C)? {
        return Ok(ids_json(&ids));
    }
    s.edit("Convert To Area Type", |d, _| {
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            if !matches!(t.kind, TextKind::Point) {
                continue;
            }
            point_to_area(t);
        }
        Ok(())
    })?;
    Ok(ids_json(&ids))
}

/// Point type `t` turned into area type in a frame around its lines and their paragraphs' indents,
/// with a little slack where its alignment leaves room, so the text stays where it is and does not
/// rewrap. The frame is wide enough for area type to set every line in it, and its top is
/// where area type measures the first line from, so letters taller than that reach out of it. The
/// Area Type Options are the defaults but for how the frame and its text fit each other and Dynamic
/// Text's gaps.
pub(super) fn point_to_area(t: &mut TextObject) {
    // Options point type kept from a frame it had before (columns, inset, alignment, first
    // baseline) do not carry over to the new frame, where they would move the lines or leave some
    // out. Auto Size and Shrink Text to Fit move no line that fits, and stay.
    let vectorcraft_doc::AreaOptions { fit, word_gap, line_gap, .. } = t.area;
    t.area = vectorcraft_doc::AreaOptions { fit, word_gap, line_gap, ..Default::default() };
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    // The frame is worked out in line space, where the lines are; vertical type turns it
    // into text space with the lines.
    let text_bounds = if lay.bounds.area() > 0.0 { lay.bounds } else { t.estimate_bounds() };
    let mut b = lay.line_xf.inverse().transform_rect_bbox(text_bounds);
    // Line breaking counts the tracking after a line's last character: the slack holds the most
    // of it.
    let trailing = lay.lines.iter().map(|l| l.trailing).filter(|t| t.is_finite()).fold(0.0, f64::max);
    // A little slack so the text doesn't rewrap.
    let slack = t.first_style().size * 0.5 + trailing;
    // Across, the frame spans the lines as they are aligned, with their paragraphs' indents: each
    // line takes its room from the point type's origin, which its alignment anchors it to.
    let anchors = line_anchors(t, &lay.lines);
    let (x0, x1) = line_room(t, &lay.lines, &anchors, slack);
    if x0.is_finite() && x1.is_finite() && x0 <= x1 {
        (b.x0, b.x1) = (x0, x1);
        // Lines anchored at different places are not all anchored at the origin by one frame: the
        // paragraphs' indents keep them there. Lines too wide apart for that are aligned in the
        // frame.
        if anchors.mixed {
            move_indents(t, &lay.lines, &anchors, |anchor| match anchor {
                Anchor::Start => (-x0, 0.0),
                Anchor::Center => (0.0, x0 + x1),
                Anchor::End => (0.0, x1),
            });
        }
    } else {
        let (before, after) = anchors.first.sides(slack);
        (b.x0, b.x1) = (b.x0 - before, b.x1 + after);
    }
    let framed = |top: f64| {
        let frame = lay.line_xf.transform_rect_bbox(Rect::new(b.x0, top, b.x1, b.y1.max(top + 1.0)));
        shapes::rectangle(frame)
    };
    let first = lay.lines.first();
    let top = first.map_or(b.y0, |l| l.baseline - l.first_baseline);
    t.set_new_frame(framed(top));
    // Area type moves its first line on to make room for its ruby, which point type does not: the
    // frame's top moves back by as much.
    if let Some(first) = first.filter(|_| !t.ruby.is_empty()) {
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject { wrap: vec![], ..t.clone() });
        let moved = laid.lines.first().map(|l| (lay.line_xf.inverse() * laid.line_xf * craft_geom::Point::new(l.x0, l.baseline)).y - first.baseline);
        if let Some(moved) = moved.filter(|m| m.is_finite()) {
            t.set_new_frame(framed(top - moved));
        }
    }
    refresh_bounds(t);
}

/// Where a line's alignment sets it: at the start, the center or the end of its room in area type,
/// and from, around or up to the origin in point type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Start,
    Center,
    End,
}

impl Anchor {
    /// The anchor of a line of a paragraph aligned `justify`, right to left when `rtl`.
    fn of(justify: Justify, rtl: bool) -> Self {
        match justify {
            Justify::Center | Justify::JustifyCenter => Self::Center,
            Justify::Right | Justify::JustifyRight => Self::End,
            Justify::Auto if rtl => Self::End,
            _ => Self::Start,
        }
    }

    /// How `room` is shared before and after the anchor.
    fn sides(self, room: f64) -> (f64, f64) {
        match self {
            Self::Start => (0.0, room),
            Self::Center => (room * 0.5, room * 0.5),
            Self::End => (room, 0.0),
        }
    }
}

/// The anchors of a text's lines ([`line_anchors`]).
struct Anchors {
    /// The paragraph and the anchor of each line. The line of an empty paragraph aligned Auto, with
    /// no direction set, has the first anchor.
    lines: Vec<(usize, Anchor)>,
    /// The anchor of the first other line, or of the first line when there is no other.
    first: Anchor,
    /// Whether lines have different anchors.
    mixed: bool,
}

impl Anchors {
    /// Each paragraph with its anchor, once: the lines of a paragraph are next to each other and
    /// have one anchor.
    fn paragraphs(&self) -> impl Iterator<Item = (usize, Anchor)> {
        let mut last = None;
        self.lines.iter().copied().filter(move |line| last.replace(line.0) != Some(line.0))
    }
}

/// The anchors of the `lines` of `t`.
fn line_anchors(t: &TextObject, lines: &[LineInfo]) -> Anchors {
    let text = t.plain_text();
    // Empty paragraphs that nothing aligns to a side.
    let unset = |(i, paragraph): (usize, &str)| {
        let style = t.para_at(i);
        paragraph.is_empty() && style.justify == Justify::Auto && style.direction.is_none()
    };
    let unset: Vec<bool> = text.split('\n').enumerate().map(unset).collect();
    let unset = |para: usize| unset.get(para).copied().unwrap_or(true);
    // The paragraph of each line, counted on from the line before (the lines run in order).
    let (mut para, mut counted_to) = (0, 0);
    let mut anchored: Vec<(usize, Anchor)> = lines
        .iter()
        .map(|l| {
            if let Some(between) = text.get(counted_to..l.start) {
                para += between.matches('\n').count();
                counted_to = l.start;
            }
            (para, Anchor::of(t.para_at(para).justify, l.para_rtl))
        })
        .collect();
    let first = anchored.iter().find(|line| !unset(line.0)).or(anchored.first()).map_or(Anchor::Start, |line| line.1);
    for line in &mut anchored {
        if unset(line.0) {
            line.1 = first;
        }
    }
    let mixed = anchored.iter().any(|line| line.1 != first);
    Anchors { lines: anchored, first, mixed }
}

/// The start and the end of the room the `lines` of point type `t`, anchored at `anchors`, take
/// across a frame, in line space: each line's width with its paragraph's indents and `slack`, and
/// at least what area type sets the line in. Not finite when there are no lines. A line's width is
/// the one it is aligned by, without the tracking after its last character (`LineInfo::trailing`),
/// not its ink's, which tracking can pull past an advance.
fn line_room(t: &TextObject, lines: &[LineInfo], anchors: &Anchors, slack: f64) -> (f64, f64) {
    let text = t.plain_text();
    let (mut x0, mut x1) = (f64::INFINITY, f64::NEG_INFINITY);
    // The default tab interval of a right-to-left list paragraph anchored at its end.
    let mut mirrored_end = None;
    for (l, &(para, anchor)) in lines.iter().zip(&anchors.lines) {
        if anchor == Anchor::End && mirrors_indents(t, para, l.para_rtl) {
            mirrored_end = mirrored_end.or(Some(t.para_at(para).tab_interval()));
        }
        let starts = if l.start == 0 { !t.first_para_continues } else { text.as_bytes().get(l.start - 1) == Some(&b'\n') };
        let (left, right) = line_indents(t.para_at(para), l, t.vertical, starts);
        let indents = left + right;
        let end = l.x1 - l.trailing;
        let width = end - l.x0;
        if !(indents + width).is_finite() {
            continue;
        }
        // Area type sets a line only where its room is more than its ascent and more than a point.
        // A twentieth more keeps the line there when the frame's coordinates are rounded.
        let least = Some(indents + l.ascent.max(1.0) * 1.05).filter(|least| least.is_finite()).unwrap_or(0.0);
        // Negative indents that take more than the line's width set it outside its room. Lines with
        // one anchor keep the slack then; with more, the frame reaches to the end of each line.
        let room = if anchors.mixed { indents + width + slack } else { (indents + width).max(0.0) + slack };
        let (before, after) = anchor.sides(room.max(least).max(0.0));
        (x0, x1) = (x0.min(-before), x1.max(after));
        if anchors.mixed && end.is_finite() {
            x1 = x1.max(end);
        }
    }
    if !anchors.mixed || !(x0.is_finite() && x1.is_finite()) {
        return (x0, x1);
    }
    // Negative indents can leave no line any room: area type sets no line in a frame without width.
    x1 = x1.max(x0 + slack);
    // The indent of a paragraph anchored at its start grows by the room before the origin: a whole
    // number of its default tab stops, which are measured from the frame's edge. That of a
    // right-to-left list paragraph anchored at its end, which its marker's tab is measured with,
    // grows by the room after it in the same way. A paragraph whose default stops are at another
    // distance than the first one's gets set stops ([`move_indents`]).
    let whole = |room: f64, interval: f64| Some((room / interval - 1e-6).ceil() * interval).filter(|w| w.is_finite()).map_or(room, |w| w.max(room));
    if let Some(interval) = start_interval(t, anchors) {
        x0 = -whole(-x0, interval);
    }
    if let Some(interval) = mirrored_end {
        x1 = whole(x1, interval);
    }
    (x0, x1)
}

/// The default tab interval of the first paragraph of `t` anchored at its start.
fn start_interval(t: &TextObject, anchors: &Anchors) -> Option<f64> {
    anchors.lines.iter().find(|line| line.1 == Anchor::Start).map(|line| t.para_at(line.0).tab_interval())
}

/// Whether paragraph `para` of `t`, right to left when `rtl`, has its indents mirrored
/// ([`line_indents`]).
fn mirrors_indents(t: &TextObject, para: usize, rtl: bool) -> bool {
    rtl && !t.vertical && t.para_at(para).list.is_some()
}

/// Where the origin of point type made of area type `t` goes when its lines, which have room from
/// `x0` to `x1`, are anchored at different places: at `x0`, or further on by as much of their left
/// indent as the paragraphs anchored at their start share, in whole default tab stops. With none
/// of those, it is at `x1` less the right indent that the paragraphs anchored at their end share.
/// This takes out the indents that Convert To Area Type adds.
fn mixed_origin(t: &TextObject, anchors: &Anchors, (x0, x1): (f64, f64)) -> f64 {
    let text = t.plain_text();
    let paragraphs: Vec<&str> = text.split('\n').collect();
    let shared = |anchor: Anchor| {
        let anchored = anchors.paragraphs().filter(|paragraph| paragraph.1 == anchor);
        let indent = anchored.map(|(para, _)| {
            let style = t.para_at(para);
            let rtl = vectorcraft_text::paragraph_is_rtl(paragraphs.get(para).copied().unwrap_or_default(), style.direction);
            match (anchor, mirrors_indents(t, para, rtl)) {
                (Anchor::Start, true) | (Anchor::Center | Anchor::End, false) => style.right_indent,
                (Anchor::Center | Anchor::End, true) => style.left_indent,
                // No tab stop goes to before the origin.
                (Anchor::Start, false) => {
                    style.tabs.iter().map(|tab| tab.position).fold(style.left_indent + style.first_line_indent.min(0.0), f64::min)
                }
            }
        });
        indent.fold(f64::INFINITY, f64::min).clamp(0.0, (x1 - x0).max(0.0))
    };
    match start_interval(t, anchors) {
        Some(interval) => x0 + Some((shared(Anchor::Start) / interval + 1e-6).floor() * interval).filter(|v| v.is_finite()).unwrap_or(0.0),
        None => x1 - shared(Anchor::End),
    }
}

/// Adds to the indents at the left and at the right of each paragraph of `t` what `by` gives for
/// its anchor in `anchors`. The tab stops of a paragraph, which are measured from the frame's left
/// edge, move with its left indent: the set ones, and the default ones that the paragraph's `lines`,
/// as point type sets them, reach ([`moved_default_stops`]). Changes nothing and returns false when
/// an indent would be out of the range a paragraph's indents have.
fn move_indents(t: &mut TextObject, lines: &[LineInfo], anchors: &Anchors, by: impl Fn(Anchor) -> (f64, f64)) -> bool {
    const RANGE: std::ops::RangeInclusive<f64> = -vectorcraft_doc::text::MAX_PARA_DISTANCE..=vectorcraft_doc::text::MAX_PARA_DISTANCE;
    let text = t.plain_text();
    let mut styles = t.paragraph_styles();
    let paragraphs: Vec<&str> = text.split('\n').collect();
    // How far from the origin the lines of each paragraph reach.
    let mut reach = vec![0.0_f64; styles.len()];
    for (l, &(para, _)) in lines.iter().zip(&anchors.lines) {
        if let Some(reach) = reach.get_mut(para) {
            *reach = reach.max(l.x1).max(-l.x0);
        }
    }
    for (para, anchor) in anchors.paragraphs() {
        let (Some(style), Some(paragraph)) = (styles.get_mut(para), paragraphs.get(para)) else { continue };
        let reach = reach.get(para).copied().unwrap_or_default();
        let has_tab = paragraph.contains('\t');
        let (left, right) = by(anchor);
        if mirrors_indents(t, para, vectorcraft_text::paragraph_is_rtl(paragraph, style.direction)) {
            // Only the marker's tab is measured with the mirrored indent: the stops move with it when
            // the text has no tab of its own, which they would be wrong for.
            if !has_tab {
                let stops = moved_default_stops(style, right, reach);
                for tab in &mut style.tabs {
                    tab.position += right;
                }
                style.tabs.extend(stops);
            }
            (style.left_indent, style.right_indent) = (style.left_indent + right, style.right_indent + left);
        } else {
            let stops = if has_tab || style.list.is_some() { moved_default_stops(style, left, reach) } else { Vec::new() };
            (style.left_indent, style.right_indent) = (style.left_indent + left, style.right_indent + right);
            for tab in &mut style.tabs {
                tab.position += left;
            }
            style.tabs.extend(stops);
        }
        for indent in [&mut style.left_indent, &mut style.right_indent] {
            if !RANGE.contains(indent) {
                return false;
            }
            // An indent added and taken out again leaves none, not a rounding error.
            if indent.abs() < 1e-9 {
                *indent = 0.0;
            }
        }
    }
    t.set_paragraph_styles(styles);
    true
}

/// The default tab stops of a paragraph styled `style`, up to the first one past `reach`, as set
/// stops moved `by`. None when `by` is a whole number of them, which leaves the default stops where
/// they are, when a set stop is past `reach`, or when the paragraph would have more stops than one
/// can be given.
fn moved_default_stops(style: &ParaStyle, by: f64, reach: f64) -> Vec<TabStop> {
    const MOST: usize = 256;
    let interval = style.tab_interval();
    if !(by.is_finite() && reach.is_finite()) || (by - (by / interval).round() * interval).abs() < 1e-4 {
        return Vec::new();
    }
    // Default stops come after the set ones. A list's marker goes to the left indent when no stop is
    // before it.
    let set = style.tabs.iter().map(|tab| tab.position).fold(0.0, f64::max);
    let after = if style.list.is_some() { set.max(style.laid_out_left_indent()) } else { set };
    let first = (after / interval).floor() + 1.0;
    let count = (reach / interval).floor() + 2.0 - first;
    if set > reach || !(1.0..=MOST.saturating_sub(style.tabs.len()) as f64).contains(&count) {
        return Vec::new();
    }
    (0..count as usize)
        .map(|n| (first + n as f64) * interval + by)
        .filter(|position| *position > 0.0)
        .map(|position| TabStop { position, align: TabAlign::Left, leader: String::new(), align_on: '.' })
        .collect()
}

/// The indents at the left and at the right of `line`, of a paragraph styled `para` that the line
/// `starts` or goes on with. A horizontal right-to-left list paragraph has them mirrored, as the
/// layout sets them.
fn line_indents(para: &ParaStyle, line: &LineInfo, vertical: bool, starts: bool) -> (f64, f64) {
    let start = para.laid_out_left_indent() + if starts { para.first_line_indent } else { 0.0 };
    if line.rtl && !vertical && para.list.is_some() { (para.right_indent, start) } else { (start, para.right_indent) }
}

/// Point type `t` turned into area type with Dynamic Text's Block on, with the default Area Type
/// Options but its gaps: the frame takes the room along the lines that keeps the widest line as
/// typed at its size ([`needed_room`]), placed so that line stays where it is by its own
/// alignment, and after the fit it takes the depth that holds every line, so nothing overflows.
/// Lines run in line space (for vertical type, down the page), and the frame is mapped to the
/// type's own space by the layout's `line_xf`. `wrap` is the Text Wrap shapes the new area type
/// takes, in the type's own space, which the fit and the depth follow. When negative indents take
/// more than the widest line's width, the frame is as wide as that line and placed so that the
/// line keeps its aligned point. None when no line has a
/// width (empty text, or only spaces and breaks), which Block leaves at its size.
fn point_to_block(t: &TextObject, wrap: &[vectorcraft_doc::WrapShape]) -> Option<TextObject> {
    let db = vectorcraft_text::FontDb::global();
    // Options point type kept from a frame it had before (columns, inset, alignment, first
    // baseline) do not carry over to the new frame.
    let mut t = t.clone();
    let (word_gap, line_gap) = (t.area.word_gap, t.area.line_gap);
    t.area = vectorcraft_doc::AreaOptions { word_gap, line_gap, ..Default::default() };
    t.wrap = wrap.to_vec();
    let t = &t;
    // The room is measured as Block sets the lines in a frame, with the word gap.
    let as_block = TextObject { dynamic_text: true, kind: TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)) }, ..t.clone() };
    let (room, widest, para_index) = needed_room(&as_block)?;
    let lay = vectorcraft_text::layout(db, t);
    let first = lay.lines.first()?;
    let line = lay.lines.iter().find(|l| l.start == widest)?;
    // Across, the widest line as it is aligned, with its paragraph's indents, which the frame holds.
    let para = t.para_at(para_index);
    let starts = widest == 0 || t.plain_text().as_bytes().get(widest - 1) == Some(&b'\n');
    let (left, right) = line_indents(para, line, t.vertical, starts);
    // Spaces typed at the line's end, with no tab among them, count in its alignment (a negative
    // `trailing`). They are left out, as `needed_room` leaves them out of the room: the frame is
    // placed by the line as it is drawn. Any other line is placed as it is aligned, by its signed
    // `trailing` (negative tracking after its last character).
    let plain = t.plain_text();
    let ending = plain.get(line.start..line.end).unwrap_or_default().trim_end_matches(['\n', '\u{2028}']);
    let blanks = &ending[ending.trim_end_matches(|c: char| matches!(c, ' ' | '\t' | '\u{3000}' | '\u{2002}'..='\u{200B}')).len()..];
    let typed = !blanks.is_empty() && !blanks.contains('\t') && line.trailing < 0.0;
    let (lo, hi) = (line.x0 - left, line.x1 - if typed { 0.0 } else { line.trailing } + right);
    let top = lay.lines.iter().map(|l| l.baseline - l.ascent).fold(first.baseline - first.ascent, f64::min);
    let bottom = lay.lines.iter().map(|l| l.baseline + l.descent).fold(top, f64::max);
    if ![lo, hi, top, bottom, room].iter().all(|v| v.is_finite()) {
        return None;
    }
    // Negative indents can take more than the line's width (hi below lo); the frame is then wider
    // than the line with its indents, and the same split of the difference keeps the line's
    // aligned point (its start, center or end) where it was when Block makes the line fill it.
    let anchor = Anchor::of(para.justify, line.para_rtl);
    let (sl, _) = anchor.sides(room - (hi - lo));
    let placed = |sl: f64, depth: f64| lay.line_xf.transform_rect_bbox(Rect::new(lo - sl, top, lo - sl + room, top + depth.max(1.0)));
    let block = |frame: Rect| {
        let mut out = t.clone();
        out.set_new_frame(shapes::rectangle(frame));
        out.dynamic_text = true;
        refresh_bounds(&mut out);
        out
    };
    // Area type counts those spaces as far as the frame has room, with Block's word gap, which
    // moves a centred or right-aligned line back by its share of them: the frame moves on by as
    // much. The share counted is read from the line as Block sets it in a frame deep enough for
    // every line.
    // The lines fitted in one cell from the frame's top deep enough for all of them (every line at
    // the largest size Block sets), around any wrap shapes, give the depth the frame takes.
    let points = t.style_scale().map_or(1.0, |s| s.points).max(1e-12);
    let deep = (bottom - top) + (lay.lines.len() as f64 + 1.0) * 3.0 * (1296.0 + t.area.line_gap.abs()) / points;
    // Wrap shapes push lines on past them (an inverted one holds them inside it), so the cell also
    // reaches as far again as the farthest one reaches past the frame's top.
    let inv = lay.line_xf.inverse();
    let deep = deep
        + wrap
            .iter()
            .filter_map(|w| w.path.bounds().map(|r| inv.transform_rect_bbox(r)).map(|r| (r.y1 - top).max(0.0) + 2.0 * w.wrap.offset.abs()))
            .filter(|d| d.is_finite())
            .fold(0.0, f64::max);
    let counted = if typed {
        let laid = vectorcraft_text::layout(db, &block(placed(sl, deep)));
        laid.lines.iter().find(|l| l.start == widest).map_or(0.0, |l| (-l.trailing).max(0.0))
    } else {
        0.0
    };
    let (back, _) = anchor.sides(if counted.is_finite() { counted } else { 0.0 });
    let sl = sl - back;
    let frame = |depth: f64| placed(sl, depth);
    let start = frame(bottom - top);
    let mut out = block(start);
    let mut probe = out.clone();
    probe.kind = TextKind::Area { frame: shapes::rectangle(frame(deep)) };
    if !wrap.is_empty() {
        refresh_bounds(&mut probe);
    }
    let laid = vectorcraft_text::layout(db, &probe);
    if laid.overflow {
        return Some(out);
    }
    let mut grown = start;
    for l in &laid.lines {
        for y in [l.baseline - l.ascent, l.baseline + l.descent] {
            grown = grown.union_pt(laid.line_xf * craft_geom::Point::new(l.x0, y));
        }
    }
    // Only the depth grows (for vertical type, the columns run on to the left), with a hundredth
    // of a point to spare.
    if t.vertical {
        (grown.y0, grown.y1, grown.x0) = (start.y0, start.y1, grown.x0 - 0.01);
    } else {
        (grown.x0, grown.x1, grown.y1) = (start.x0, start.x1, grown.y1 + 0.01);
    }
    if grown.is_finite() && grown != start {
        out.kind = TextKind::Area { frame: shapes::rectangle(grown) };
        refresh_bounds(&mut out);
    }
    Some(out)
}

/// Where the text `plain` that does not fit its frame starts when `lay` wraps the line before it: past
/// the spaces that end that line. `None` when all the text fits, no line does, or a paragraph return or a
/// forced line break ends the last line.
fn overflow_wrap(lay: &vectorcraft_text::TextLayout, plain: &str) -> Option<usize> {
    let last = lay.lines.last().filter(|l| lay.overflow && l.end > 0)?;
    let (held, left) = plain.split_at_checked(last.end)?;
    let hard = ['\n', '\u{2028}'];
    // The spaces after a break indent the next line.
    let left = if held.ends_with(hard) { "" } else { left.trim_start_matches(' ') };
    (!left.is_empty() && !left.starts_with(hard)).then(|| plain.len() - left.len())
}

fn to_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.convertToPointType";
    let ids = texts(s, p, C)?;
    // With no area type among the objects, the document and its undo history stay as they are.
    if !converts(s, p, &ids, |kind| matches!(kind, TextKind::Area { .. }), C)? {
        return Ok(ids_json(&ids));
    }
    s.edit("Convert To Point Type", |d, _| {
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let TextKind::Area { frame } = &t.kind else { continue };
            let fb = frame.bounds().unwrap_or_default();
            // Point type is in no thread: its first paragraph starts in it.
            t.set_first_para_continues(false);
            let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            // The lines are in line space; the frame's bounds are taken there too.
            let fb = lay.line_xf.inverse().transform_rect_bbox(fb);
            let plain = t.plain_text();
            let baseline = lay.lines.first().map(|l| l.baseline).unwrap_or(fb.y0 + t.first_style().size * 0.8);
            // Soft wraps → forced line breaks, in place of the spaces that hang past the wrap: before a
            // forced line break they would count in the width of an aligned line and move it.
            // A line after a paragraph return or a forced line break (U+2028) already starts there.
            let hard = |b: usize| plain.get(..b).is_some_and(|s| s.ends_with(['\n', '\u{2028}']));
            // Each wrap with the start of the line before it, which its spaces don't reach past.
            let starts = lay.lines.iter().zip(lay.lines.iter().skip(1)).map(|(before, l)| (l.start, before.start));
            let mut breaks: Vec<(usize, usize)> = starts.filter(|&(b, _)| b > 0 && !hard(b)).collect();
            // The first line that the frame has no room for is not among the lines.
            breaks.extend(overflow_wrap(&lay, &plain).zip(lay.lines.last().map(|l| l.start)));
            breaks.sort_unstable();
            breaks.dedup_by_key(|(b, _)| *b);
            for (b, line_start) in breaks.into_iter().rev() {
                // A forced line break keeps the line in its paragraph: no new list number, first-line
                // indent or paragraph space.
                // The spaces are those that hang at a wrap (`SGlyph::is_space`): none inside a warichu
                // or, in vertical type, a tate-chu-yoko block, where only a tab is not set with the block.
                let space = |c: char| matches!(c, ' ' | '\t' | '\u{3000}' | '\u{2002}'..='\u{200B}');
                let in_block = |byte: usize| {
                    let mut end = 0;
                    let run = t.runs.iter().find(|r| {
                        end += r.text.len();
                        byte < end
                    });
                    run.is_some_and(|r| r.style.warichu || (t.vertical && r.style.tate_chu_yoko))
                };
                let hangs = |(i, c): (usize, char)| space(c) && (c == '\t' || !in_block(line_start + i));
                let a = plain
                    .get(line_start..b)
                    .map_or(b, |line| line_start + line.char_indices().rev().find(|&at| !hangs(at)).map_or(0, |(i, c)| i + c.len_utf8()));
                vectorcraft_text::edit::replace_range(&mut t.runs, a, b, "\u{2028}");
                t.ruby_after_replace(a, b, '\u{2028}'.len_utf8());
                // A word hyphenated there keeps its hyphen, before the break, as text.
                if lay.hyphenated_at(b) {
                    vectorcraft_text::edit::replace_range(&mut t.runs, a, a, "-");
                    vectorcraft_text::edit::clear_hyphen_spacing(&mut t.runs, a);
                    t.ruby_after_replace(a, a, 1);
                }
            }
            // Where the lines' room starts and ends in the frame.
            let p0 = t.para_at(0);
            let (x0, x1) = lay.lines.first().map_or((fb.x0, fb.x1), |l| {
                let (left, right) = line_indents(p0, l, t.vertical, true);
                (l.avail.0 - left, l.avail.1 + right)
            });
            // Point type has no Dynamic Text: Block is turned off, keeping the sizes it set, so
            // converting back to area type does not turn it on again.
            t.dynamic_text = false;
            t.kind = TextKind::Point;
            // Area type counts the spaces typed at a line's end only as far as its frame has room,
            // point type counts all of them. Each line moves back by its paragraph's alignment share
            // of what the frame left out: the type moves when every line moves alike, otherwise
            // each such paragraph's right indent takes it, so a line with no typed spaces stays
            // where it was. After the conversion every line starts a paragraph or follows a forced
            // line break, so the lines of both layouts match one for one. A paragraph whose lines
            // differ (a forced line break after clipped spaces) keeps its indent, so its line with
            // clipped spaces still moves by its share of them. That includes the last line of a
            // wrapped paragraph, as its soft wraps are now forced line breaks.
            let share = |j: Justify| match j {
                Justify::Center | Justify::JustifyCenter => 0.5,
                Justify::Right | Justify::JustifyRight => 1.0,
                _ => 0.0,
            };
            let converted = t.plain_text();
            let point_lines = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines;
            // The point origin sits where the alignment anchors the lines. When it anchors them at
            // different places, the paragraphs' indents keep them where they are.
            let anchors = line_anchors(t, &point_lines);
            let mut ox = match anchors.first {
                Anchor::Start => x0,
                Anchor::Center => (x0 + x1) * 0.5,
                Anchor::End => x1,
            };
            if anchors.mixed && x0.is_finite() && x1.is_finite() {
                let origin = mixed_origin(t, &anchors, (x0, x1));
                let moved = move_indents(t, &point_lines, &anchors, |anchor| match anchor {
                    Anchor::Start => (x0 - origin, 0.0),
                    Anchor::Center => (0.0, 2.0 * origin - x0 - x1),
                    Anchor::End => (0.0, origin - x1),
                });
                if moved {
                    ox = origin;
                }
            }
            // The paragraph of each line, counted on from the line before (the lines run in order).
            let (mut para, mut counted_to) = (0, 0);
            let moves: Vec<(usize, f64, f64)> = lay
                .lines
                .iter()
                .zip(&point_lines)
                .map(|(area, point)| {
                    if let Some(between) = converted.get(counted_to..point.start) {
                        para += between.matches('\n').count();
                        counted_to = point.start;
                    }
                    let left_out = if area.trailing < 0.0 || point.trailing < 0.0 { area.trailing - point.trailing } else { 0.0 };
                    let left_out = if left_out.is_finite() { left_out } else { 0.0 };
                    (para, left_out, share(t.para_at(para).justify) * left_out)
                })
                .collect();
            let first = moves.first().map_or(0.0, |m| m.2);
            let alike = moves.iter().all(|m| (m.2 - first).abs() < 1e-9);
            let ox = if alike { ox + first } else { ox };
            if !alike {
                let mut styles = t.paragraph_styles();
                // A paragraph's lines are next to each other: each run of them, with its first
                // line's difference and whether the others agree with it.
                let mut runs: Vec<(usize, f64, f64, bool)> = Vec::new();
                for &(para, left_out, moved) in &moves {
                    match runs.last_mut() {
                        Some(run) if run.0 == para => run.3 &= (left_out - run.1).abs() < 1e-9,
                        _ => runs.push((para, left_out, moved, true)),
                    }
                }
                for (para, left_out, moved, agree) in runs {
                    // A paragraph whose lines (forced line breaks) differ keeps its indent: one
                    // indent can't hold them all, and the lines without clipped spaces stay put.
                    if let Some(style) = styles.get_mut(para).filter(|_| moved != 0.0 && agree) {
                        style.right_indent -= left_out;
                    }
                }
                t.set_paragraph_styles(styles);
            }
            // The origin is in the area type's line space; point type's line space puts its own
            // origin there (vertical point type turns its lines about a different point).
            let point_xf = if lay.vertical { vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).line_xf } else { Affine::IDENTITY };
            t.xf *= lay.line_xf * Affine::translate((ox, baseline)) * point_xf.inverse();
            refresh_bounds(t);
        }
        Ok(())
    })?;
    Ok(ids_json(&ids))
}

/// Whether type on a path `t` runs along one closed path (no open or compound path).
fn on_one_closed_path(t: &TextObject) -> bool {
    matches!(&t.kind, TextKind::OnPath { path, .. } if path.subpaths.len() == 1 && path.is_closed())
}

/// Why `type.pathCenter.top` and `.bottom` refuse type on a path `ids`: those on an open or
/// compound path, then those in a thread; None when they take every one.
fn path_center_refusal(d: &Document, ids: &[NodeId]) -> Option<String> {
    let open = ids.iter().filter(|id| !path_text(d.node(**id)).is_some_and(on_one_closed_path)).map(|id| id.0.to_string()).collect::<Vec<_>>();
    if !open.is_empty() {
        let open = open.join(", ");
        return Some(format!("type on an open or compound path cannot be centered on its top or bottom: {open}"));
    }
    let frames = threaded_ids(&ThreadIndex::of(d), ids);
    (!frames.is_empty()).then(|| format!("type on a path in a thread cannot be centered on its top or bottom: {frames}"))
}

/// `type.pathCenter.top` and `.bottom` are enabled for a selection holding type on a path, all of
/// it on one closed path and none of it in a thread.
fn has_closed_path_type(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let d = &st.doc;
    let selected: Vec<NodeId> = st.selection.objects.to_vec();
    let paths: Vec<NodeId> = text_ids(d, &selected).into_iter().filter(|id| path_text(d.node(*id)).is_some()).collect();
    if paths.is_empty() {
        return Err("select type on a closed path".into());
    }
    path_center_refusal(d, &paths).map_or(Ok(()), Err)
}

/// The brackets that center type on a path `t` on its path's topmost point (`bottom`: its
/// bottommost) as `t.xf` draws it, its span keeping its length; None for a path with no length or
/// no height.
fn centered_brackets(t: &TextObject, bottom: bool) -> Option<(f64, Option<f64>)> {
    let TextKind::OnPath { path, end, .. } = &t.kind else { return None };
    let (from, to) = t.kind.path_span()?;
    let arc = craft_geom::ArcPath::new(path);
    if arc.is_empty() {
        return None;
    }
    let flip = if bottom { Affine::FLIP_Y } else { Affine::IDENTITY };
    let middle = arc.topmost(flip * t.xf)? / arc.len();
    let run = to - from;
    let start = (middle - run * 0.5).rem_euclid(1.0).clamp(0.0, 1.0);
    // Without an end bracket the type runs once round; a full turn's end stays on its start.
    let end = end.map(|_| if run >= 1.0 - 1e-12 { start } else { (start + run).rem_euclid(1.0).clamp(0.0, 1.0) });
    Some((start, end))
}

/// Whether brackets `a` and `b`, fractions of a closed path's length, are at one place within
/// rounding (0 and 1 are one place).
fn same_bracket(a: f64, b: f64) -> bool {
    let d = (a - b).rem_euclid(1.0);
    d.min(1.0 - d) <= 1e-9
}

fn path_center_top(s: &mut Session, p: &Value) -> Result<Value> {
    path_center(s, p, false)
}

fn path_center_bottom(s: &mut Session, p: &Value) -> Result<Value> {
    path_center(s, p, true)
}

/// Type › Type on a Path › Center on Top and Center on Bottom: slide the selected type on closed
/// paths along them so the middle of each span lands on the path's top (`bottom`: its bottom) as
/// drawn, and center the first paragraph, in one undo step; none when nothing changes.
fn path_center(s: &mut Session, p: &Value, bottom: bool) -> Result<Value> {
    let c = if bottom { "type.pathCenter.bottom" } else { "type.pathCenter.top" };
    let centered = |j: Justify| matches!(j, Justify::Center | Justify::JustifyCenter);
    // Each object the command changes, with its new brackets when they move and whether its first
    // paragraph is set to Center.
    let (ids, changes) = {
        let d = &s.doc()?.doc;
        let ids: Vec<NodeId> = texts(s, p, c)?.into_iter().filter(|i| path_text(d.node(*i)).is_some()).collect();
        if ids.is_empty() {
            return Err(bad(c, "select type on a closed path"));
        }
        if let Some(why) = path_center_refusal(d, &ids) {
            return Err(bad(c, why));
        }
        let (mut changes, mut flat) = (vec![], vec![]);
        for id in &ids {
            let Some(t) = path_text(d.node(*id)) else { continue };
            let TextKind::OnPath { start, end, .. } = &t.kind else { continue };
            let Some((to_start, to_end)) = centered_brackets(t, bottom) else {
                flat.push(id.0.to_string());
                continue;
            };
            let stays = same_bracket(*start, to_start)
                && match (end, to_end) {
                    (None, None) => true,
                    (Some(a), Some(b)) => same_bracket(*a, b),
                    _ => false,
                };
            let align = !centered(t.para_at(0).justify);
            if !stays || align {
                changes.push((*id, (!stays).then_some((to_start, to_end)), align));
            }
        }
        if !flat.is_empty() {
            let flat = flat.join(", ");
            return Err(bad(c, format!("type on a path with no length or no height cannot be centered: {flat}")));
        }
        (ids, changes)
    };
    if !changes.is_empty() {
        s.edit(if bottom { "Center on Bottom" } else { "Center on Top" }, |d, _| {
            for (id, brackets, align) in &changes {
                let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
                if let (Some(b), TextKind::OnPath { start, end, .. }) = (brackets, &mut t.kind) {
                    (*start, *end) = *b;
                }
                if *align {
                    t.edit_paras(Some(0..1), |para| para.justify = Justify::Center);
                }
                refresh_bounds(t);
            }
            Ok(())
        })?;
    }
    let d = &s.doc()?.doc;
    let (start, end) = ids.first().and_then(|id| path_text(d.node(*id))).map_or((0.0, None), |t| match &t.kind {
        TextKind::OnPath { start, end, .. } => (*start, *end),
        _ => (0.0, None),
    });
    Ok(json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "start": start, "end": end}))
}

/// The options `type.pathOptions` sets; with none of them given it queries.
const PATH_OPTIONS: [&str; 6] = ["start", "end", "flip", "effect", "alignToPath", "spacing"];

/// Type on a path's text, if `n` is type on a path.
fn path_text(n: Option<&vectorcraft_doc::Node>) -> Option<&TextObject> {
    match n.map(|n| &n.kind) {
        Some(NodeKind::Text(t)) if matches!(t.kind, TextKind::OnPath { .. }) => Some(t),
        _ => None,
    }
}

/// Type on a Path Options of `t`, as `type.pathOptions` takes them (`flip` is an action: false).
fn path_options_of(t: &TextObject) -> Value {
    let (start, end) = match &t.kind {
        TextKind::OnPath { start, end, .. } => (*start, *end),
        _ => (0.0, None),
    };
    json!({
        "start": start,
        "end": end,
        "flip": false,
        "effect": t.path_effect.id(),
        "alignToPath": t.path_align.id(),
        "spacing": t.path_spacing,
    })
}

fn path_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.pathOptions";
    let ids: Vec<NodeId> = {
        let d = &s.doc()?.doc;
        texts(s, p, C)?.into_iter().filter(|i| path_text(d.node(*i)).is_some()).collect()
    };
    let first = *ids.first().ok_or_else(|| bad(C, "select type on a path"))?;
    let options = |s: &Session| -> Result<Value> {
        let t = path_text(s.doc()?.doc.node(first)).ok_or_else(|| bad(C, "select type on a path"))?;
        Ok(path_options_of(t))
    };
    if !PATH_OPTIONS.iter().any(|k| p.get(k).is_some()) {
        return options(s);
    }
    // A bracket: a fraction of the path's length.
    let fraction = |k: &str| -> Result<Option<f64>> {
        match p.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => in_range(v.as_f64().ok_or_else(|| bad(C, format!("`{k}` is a number 0..1")))?, k, (0.0, 1.0), C).map(Some),
        }
    };
    // On an open path the text may start before the path's start (below 0, see
    // `TextKind::path_text_start`); on a closed path a start below 0 is the path's start.
    let start = match crate::cmd::given(p, "start") {
        None => None,
        Some(v) => {
            let start = v.as_f64().ok_or_else(|| bad(C, "`start` is a number up to 1 (below 0: before an open path's start)"))?;
            Some(in_range(start, "start", (-vectorcraft_doc::PATH_LEAD_MAX, 1.0), C)?)
        }
    };
    let start_on = |path: &craft_geom::PathData, v: f64| if path.is_closed() { v.max(0.0) } else { v };
    // `end: null` puts the end bracket back at the end of the path.
    let end = p.get("end").map(|_| fraction("end")).transpose()?;
    let flip = switch_or(p, "flip", false, C)?;
    let effect = match text_param(p, "effect", C)? {
        Some(e) => Some(vectorcraft_doc::PathEffect::parse(e).ok_or_else(|| bad(C, format!("unknown effect `{e}`")))?),
        None => None,
    };
    let align = match text_param(p, "alignToPath", C)? {
        Some(a) => Some(vectorcraft_doc::PathAlign::parse(a).ok_or_else(|| bad(C, format!("unknown alignToPath `{a}`")))?),
        None => None,
    };
    let spacing = match crate::cmd::given(p, "spacing") {
        None => None,
        Some(_) => Some(number_in(p, "spacing", 0.0, (-1000.0, 1000.0), C)?),
    };
    // Without a flip, when every object already has every value given, the document and its undo
    // history stay as they are.
    let has_values = |t: &TextObject| match &t.kind {
        TextKind::OnPath { path, start: st, end: en } => {
            start.is_none_or(|v| start_on(path, v) == *st)
                && end.is_none_or(|v| v == *en)
                && effect.is_none_or(|e| t.path_effect == e)
                && align.is_none_or(|a| t.path_align == a)
                && spacing.is_none_or(|v| t.path_spacing == v)
        }
        _ => true,
    };
    let d = &s.doc()?.doc;
    if !flip && ids.iter().all(|id| path_text(d.node(*id)).is_none_or(has_values)) {
        return options(s);
    }
    s.edit("Type on a Path Options", |d, _| {
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let TextKind::OnPath { path, start: st, end: en } = &mut t.kind else { continue };
            if let Some(v) = start {
                *st = start_on(path, v);
            }
            if let Some(v) = end {
                *en = v;
            }
            // After the brackets: they are given on the path as it runs before the flip.
            if flip {
                t.flip_on_path();
            }
            if let Some(e) = effect {
                t.path_effect = e;
            }
            if let Some(a) = align {
                t.path_align = a;
            }
            if let Some(v) = spacing {
                t.path_spacing = v;
            }
            refresh_bounds(t);
        }
        Ok(())
    })?;
    options(s)
}

/// Type on a path or area type: the type Dynamic Text works on.
fn dynamic_type(n: Option<&Node>) -> Option<&TextObject> {
    path_text(n).or_else(|| area_text(n))
}

/// Type `type.dynamicText` takes: type on a path, area type, and point type, which it turns into
/// area type with Block on.
fn dynamic_target(n: Option<&Node>) -> Option<&TextObject> {
    match n.map(|n| &n.kind) {
        Some(NodeKind::Text(t)) if matches!(t.kind, TextKind::Point) => Some(t),
        _ => dynamic_type(n),
    }
}

/// `type.dynamicText` is enabled for a selection holding type on a path, area type or point type,
/// none of it in a thread.
fn has_dynamic_type(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let d = &st.doc;
    let selected: Vec<NodeId> = st.selection.objects.to_vec();
    let types: Vec<NodeId> = text_ids(d, &selected).into_iter().filter(|id| dynamic_target(d.node(*id)).is_some()).collect();
    if types.is_empty() {
        return Err("select type on a path or area type".into());
    }
    threaded_refusal(d, &types).map_or(Ok(()), Err)
}

/// Why Dynamic Text is refused for `ids`: the frames among them that are in a thread, type on a
/// path first; None when none is.
fn threaded_refusal(d: &Document, ids: &[NodeId]) -> Option<String> {
    let (paths, areas): (Vec<NodeId>, Vec<NodeId>) = ids.iter().copied().partition(|id| path_text(d.node(*id)).is_some());
    let threads = ThreadIndex::of(d);
    let frames = threaded_ids(&threads, &paths);
    if !frames.is_empty() {
        return Some(format!("type on a path in a thread cannot use Dynamic Text: {frames}"));
    }
    let frames = threaded_ids(&threads, &areas);
    (!frames.is_empty()).then(|| format!("area type in a thread cannot use Dynamic Text: {frames}"))
}

/// The ids among `ids` of frames of `threads`, as a list for a message; empty when there are none.
fn threaded_ids(threads: &ThreadIndex, ids: &[NodeId]) -> String {
    ids.iter().filter(|id| threads.threaded(**id)).map(|id| id.0.to_string()).collect::<Vec<_>>().join(", ")
}

/// Type › Dynamic Text: set `on` (without it, the opposite of the first object's setting, or on
/// when a gap is given) on the selected type on a path and area type (Block, with its gaps), in
/// one undo step, and none when nothing changes. Turning it on also turns the selected point type
/// into area type with Block on ([`point_to_block`]). Turning it off keeps the sizes the text was
/// drawn at ([`bake_dynamic_text`]).
fn dynamic_text(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.dynamicText";
    let (word_gap, line_gap) = block_gaps(p, C)?;
    let (ids, on, planned, converted) = {
        let d = &s.doc()?.doc;
        let ids: Vec<NodeId> = texts(s, p, C)?.into_iter().filter(|i| dynamic_target(d.node(*i)).is_some()).collect();
        let first = *ids.first().ok_or_else(|| bad(C, "select type on a path or area type"))?;
        if let Some(why) = threaded_refusal(d, &ids) {
            return Err(bad(C, why));
        }
        let gap_given = word_gap.is_some() || line_gap.is_some();
        let on = switch_or(p, "on", gap_given || !dynamic_type(d.node(first)).is_some_and(|t| t.dynamic_text), C)?;
        // Point type with a line to fit, which turning it on makes area type.
        let converts = |id: &NodeId| on && dynamic_target(d.node(*id)).is_some_and(|t| matches!(t.kind, TextKind::Point) && needed_room(t).is_some());
        if gap_given && !ids.iter().any(|id| area_text(d.node(*id)).is_some() || converts(id)) {
            return Err(bad(C, "wordGap and lineGap need area type in the selection"));
        }
        // Each object as the command leaves it, and only those it changes.
        let mut planned: Vec<(NodeId, TextObject)> = vec![];
        // The point type that becomes area type, with the gaps applied, by id.
        let mut converted: Vec<(NodeId, TextObject)> = vec![];
        for id in &ids {
            let Some(t) = dynamic_target(d.node(*id)) else { continue };
            let mut after = t.clone();
            if matches!(t.kind, TextKind::Area { .. } | TextKind::Point) {
                after.area.word_gap = word_gap.unwrap_or(t.area.word_gap);
                after.area.line_gap = line_gap.unwrap_or(t.area.line_gap);
            }
            if matches!(t.kind, TextKind::Point) {
                // Point type has no Dynamic Text of its own: on, it becomes area type with Block
                // on; off, or with no line to fit, it stays as it is.
                if let Some(block) = on.then(|| point_to_block(&after, &[])).flatten() {
                    planned.push((*id, block));
                    converted.push((*id, after));
                }
                continue;
            }
            match (on, t.dynamic_text) {
                (true, true) => refresh_bounds(&mut after),
                (true, false) => {
                    after.dynamic_text = true;
                    // Block replaces Auto Size and Shrink Text to Fit.
                    if matches!(t.kind, TextKind::Area { .. }) {
                        after.area.fit = AreaFit::None;
                    }
                    refresh_bounds(&mut after);
                }
                (false, true) => {
                    bake_dynamic_text(&mut after);
                }
                (false, false) => {}
            }
            if after != *t {
                planned.push((*id, after));
            }
        }
        (ids, on, planned, converted)
    };
    if !planned.is_empty() {
        let settled = s.edit("Dynamic Text", |d, _| {
            for (id, after) in &planned {
                if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                    **t = after.clone();
                }
            }
            if converted.is_empty() {
                return Ok(true);
            }
            // The new area type takes the Text Wrap shapes above it; one that has any is fitted
            // again around them, with the depth that holds every line.
            let changed = vectorcraft_doc::text::resolve_wrap(None, d);
            let mut work = super::textwrap::MAX_WRAP_WORK;
            let settled = super::textwrap::lay_out_wrapped(d, changed, &mut work, |id, t| {
                let block = converted.iter().find(|(c, _)| *c == id).and_then(|(_, src)| point_to_block(src, &t.wrap));
                match block {
                    Some(block) => *t = block,
                    None => refresh_bounds(t),
                }
            });
            Ok(settled)
        })?;
        if !settled {
            s.note_settled_warning(super::textwrap::NOT_WRAPPED_AGAIN);
        }
    }
    let d = &s.doc()?.doc;
    let fit =
        ids.first().and_then(|id| path_text(d.node(*id))).map_or(1.0, |t| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).fit_scale);
    let mut reply = json!({"on": on, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "fitScale": fit});
    if let Some(t) = ids.iter().find_map(|id| area_text(d.node(*id))) {
        let (w, l) = t.area.block_gaps();
        reply["wordGap"] = json!(w);
        reply["lineGap"] = json!(l);
    }
    Ok(reply)
}

/// Turn Dynamic Text off on `t`, keeping the sizes its layout draws it at: every run's size,
/// leading and baseline shifts take the fit factor ([`vectorcraft_text::scaled`]). False when it
/// was already off.
pub(crate) fn bake_dynamic_text(t: &mut TextObject) -> bool {
    if !t.dynamic_text {
        return false;
    }
    let f = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).fit_scale;
    if f.is_finite() && f != 1.0 {
        *t = vectorcraft_text::scaled(t, f);
    }
    t.dynamic_text = false;
    refresh_bounds(t);
    true
}

/// The shapes of `type.dynamicTextPreset`.
const PRESETS: [&str; 3] = ["circle", "arch", "bow"];

/// Point type and type on a path among `ids` and their descendants: the type
/// `type.dynamicTextPreset` puts on a path.
fn preset_ids(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    text_ids(d, ids)
        .into_iter()
        .filter(|id| matches!(d.node(*id).map(|n| &n.kind), Some(NodeKind::Text(t)) if matches!(t.kind, TextKind::Point | TextKind::OnPath { .. })))
        .collect()
}

/// `type.dynamicTextPreset` is enabled for a selection holding point type or type on a path, and
/// no type on a path in a thread.
fn has_preset_type(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let d = &st.doc;
    let ids = preset_ids(d, &st.selection.objects);
    if ids.is_empty() {
        return Err("select point type or type on a path".into());
    }
    let frames = threaded_ids(&ThreadIndex::of(d), &ids);
    if !frames.is_empty() {
        return Err(format!("type on a path in a thread cannot use Dynamic Text: {frames}"));
    }
    Ok(())
}

/// The path of Dynamic Text preset `preset` (one of [`PRESETS`]) `w` wide, centered on `c`, with
/// the start bracket the text starts at. Circle: a circle `w` across, run clockwise from its
/// bottom; Arch and Bow: a 120° arc of a circle whose chord is `w`, bulging up or down, run from
/// left to right.
fn preset_path(preset: &str, c: craft_geom::Point, w: f64) -> (craft_geom::PathData, f64) {
    let h = w / 2.0;
    if preset == "circle" {
        // `shapes::ellipse` runs clockwise on screen from its left: its bottom is 3/4 of the way.
        return (shapes::ellipse(Rect::new(c.x - h, c.y - h, c.x + h, c.y + h)), 0.75);
    }
    // A chord of `w` under 120°: radius w/√3, and the arc rises a half radius above its chord.
    let r = w / 3f64.sqrt();
    let arch = preset == "arch";
    let cy = if arch { c.y - r / 4.0 + r } else { c.y + r / 4.0 - r };
    let circle = Rect::new(c.x - r, cy - r, c.x + r, cy + r);
    // `shapes::ellipse_arc` runs counterclockwise on screen: right to left over the top.
    let mut path = if arch {
        shapes::ellipse_arc(circle, 30.0, 150.0, shapes::EllipseMode::Arc)
    } else {
        shapes::ellipse_arc(circle, 210.0, 330.0, shapes::EllipseMode::Arc)
    };
    if arch {
        path.reverse();
    }
    (path, 0.0)
}

/// `t` (point type or type on a path) on the path of `preset` with Dynamic Text on, Align to Path
/// `align`, and flipped when `flip`. The shape is made upright on the page and mapped back through
/// the object's transform, so a rotated or scaled object still shows a circle, an arch or a bow.
/// Point type: the path is as wide as the longer side of the text's layout bounds is long on the
/// page, centered on them; with no layout area (empty text), four ems of its first character
/// wide, centered on its estimated bounds. Type on a path: as wide as the longer side of its
/// path's bounds on the page, centered on them, so the same preset again gives the same path.
/// When the object's transform can't be undone, or undoing it gives a path that isn't finite, the
/// shape is made in the text's own space.
fn with_preset(t: &TextObject, preset: &str, align: vectorcraft_doc::PathAlign, flip: bool) -> TextObject {
    let invertible = t.xf.is_finite() && t.xf.determinant() != 0.0 && t.xf.inverse().is_finite();
    // The transform the shape was made upright through, with the shape.
    let ((path, start, w), xf) = invertible
        .then(|| preset_shape(t, preset, t.xf).map(|s| (s, t.xf)))
        .flatten()
        .or_else(|| preset_shape(t, preset, Affine::IDENTITY).map(|s| (s, Affine::IDENTITY)))
        .unwrap_or_else(|| {
            let (path, start) = preset_path(preset, craft_geom::Point::ZERO, 48.0);
            ((path, start, 48.0), Affine::IDENTITY)
        });
    let mut out = t.clone();
    out.kind = TextKind::OnPath { path, start, end: None };
    // The shape's path replaces the one the text followed.
    out.fitted = None;
    out.path_align = align;
    out.dynamic_text = true;
    if flip {
        out.flip_on_path();
    }
    // The same preset again measures the path it made, which can differ in the last bits: a path
    // within a billionth of its width of the old one on the page keeps the old one, so nothing
    // changes.
    if let (TextKind::OnPath { path: old, .. }, TextKind::OnPath { path: new, .. }) = (&t.kind, &mut out.kind)
        && same_path(&old.transformed(xf), &new.transformed(xf), w * 1e-9)
    {
        *new = old.clone();
    }
    refresh_bounds(&mut out);
    out
}

/// The path of `preset` for `t` made upright through transform `xf` (see [`with_preset`]), in the
/// text's space, with its start bracket and its width on the page; None when the path isn't
/// finite.
fn preset_shape(t: &TextObject, preset: &str, xf: Affine) -> Option<(craft_geom::PathData, f64, f64)> {
    // How long `(x, y)` in the text's space is on the page.
    let on_page = |x: f64, y: f64| (xf * craft_geom::Point::new(x, y) - xf * craft_geom::Point::ZERO).hypot();
    // The center on the page, and the width measured (0 when nothing can be measured).
    let (c, longer) = match &t.kind {
        TextKind::OnPath { path, .. } => path
            .transformed(xf)
            .bounds()
            .filter(|b| b.is_finite())
            .map_or((xf * craft_geom::Point::ZERO, 0.0), |b| (b.center(), b.width().max(b.height()))),
        _ => {
            let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds;
            match Some(lay).filter(|b| b.area() > 0.0 && b.is_finite()) {
                Some(b) => (xf * b.center(), on_page(b.width(), 0.0).max(on_page(0.0, b.height()))),
                None => (xf * Some(t.estimate_bounds()).filter(|b| b.is_finite()).map_or(craft_geom::Point::ZERO, |b| b.center()), 0.0),
            }
        }
    };
    // Without a measured width: four ems of the first character, else 48 pt.
    let size = t.first_style().size;
    let w = if longer.is_finite() && longer > 1e-6 {
        longer
    } else if size.is_finite() && size > 0.0 && on_page(size * 4.0, 0.0) > 1e-6 {
        on_page(size * 4.0, 0.0)
    } else {
        48.0
    };
    let (path, start) = preset_path(preset, c, w);
    let path = path.transformed(xf.inverse());
    let finite = path.subpaths.iter().flat_map(|s| &s.anchors).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite());
    (finite && w.is_finite()).then_some((path, start, w))
}

/// Whether paths `a` and `b` have the same subpaths, closed alike, with every anchor and handle
/// within `eps` of each other.
fn same_path(a: &craft_geom::PathData, b: &craft_geom::PathData, eps: f64) -> bool {
    let near = |p: craft_geom::Point, q: craft_geom::Point| (p - q).hypot() <= eps;
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(s, t)| {
            s.closed == t.closed
                && s.anchors.len() == t.anchors.len()
                && s.anchors.iter().zip(&t.anchors).all(|(x, y)| x.kind == y.kind && near(x.p, y.p) && near(x.h_in, y.h_in) && near(x.h_out, y.h_out))
        })
}

/// Type › Dynamic Text Presets: put the selected point type and type on a path on a new path of
/// the preset's shape with Dynamic Text on, in one undo step, and none when nothing changes.
fn dynamic_text_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.dynamicTextPreset";
    let key = "preset";
    let preset = choice(p, C, key, &PRESETS)?.ok_or_else(|| bad(C, format!("`{key}` must be one of {}", PRESETS.join(", "))))?;
    let align = match choice(p, C, "position", &["above", "center", "below"])? {
        Some("center") => vectorcraft_doc::PathAlign::Center,
        Some("below") => vectorcraft_doc::PathAlign::Ascender,
        _ => vectorcraft_doc::PathAlign::Descender,
    };
    let flip = switch_or(p, "flip", false, C)?;
    let (ids, changed) = {
        let d = &s.doc()?.doc;
        let ids = preset_ids(d, &targets(s, p)?);
        if ids.is_empty() {
            return Err(bad(C, "select point type or type on a path"));
        }
        let frames = threaded_ids(&ThreadIndex::of(d), &ids);
        if !frames.is_empty() {
            return Err(bad(C, format!("type on a path in a thread cannot use Dynamic Text: {frames}")));
        }
        let changed: Vec<(NodeId, TextObject)> = ids
            .iter()
            .filter_map(|id| match d.node(*id).map(|n| &n.kind) {
                Some(NodeKind::Text(t)) => Some((*id, with_preset(t, preset, align, flip))).filter(|(_, new)| new != &**t),
                _ => None,
            })
            .collect();
        (ids, changed)
    };
    if !changed.is_empty() {
        s.edit("Dynamic Text", |d, _| {
            for (id, new) in &changed {
                if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                    **t = new.clone();
                }
            }
            Ok(())
        })?;
    }
    let d = &s.doc()?.doc;
    let fit =
        ids.first().and_then(|id| path_text(d.node(*id))).map_or(1.0, |t| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).fit_scale);
    Ok(json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "fitScale": fit}))
}

// ---------- placeholder / insert ----------

/// VectorCraft's own placeholder copy (not the classical Latin text).
pub(crate) const PLACEHOLDER: &str = "Sample copy flows here while the layout takes shape. Swap these words for real text once the \
design is settled. Every line is only a stand-in that shows size, rhythm and colour. Headlines, captions and body text all \
start as rough drafts like this one. Keep going until the frame is full and the page feels balanced.";

fn fill_placeholder(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = texts(s, p, "type.fillPlaceholder")?;
    // When filling leaves every object as it was, the document and its undo history stay as they
    // are.
    super::overprint::edit_counted(s, "Fill with Placeholder Text", |d| {
        let mut changed = 0;
        for id in &ids {
            if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                let before = t.clone();
                fill_with_placeholder(t);
                changed += usize::from(*t != before);
            }
        }
        Ok(changed)
    })?;
    Ok(ids_json(&ids))
}

/// Replace `t`'s text with placeholder text in its first style: area type is filled to its frame,
/// other type gets a sentence (Type › Fill with Placeholder Text, and new type with Preferences ›
/// Type › Fill New Type Objects With Placeholder Text).
pub(crate) fn fill_with_placeholder(t: &mut TextObject) {
    let style = t.first_style();
    let text = match &t.kind {
        TextKind::Area { frame } => {
            let b = frame.bounds().unwrap_or_default();
            let chars_per_line = (b.width() / (style.size * 0.5)).max(1.0);
            // The first paragraph's Auto Leading sets the leading of Auto type (a leading of 0
            // counts as a tenth of a point a line).
            let lines = (b.height() / t.para_at(0).effective_leading(&style).max(0.1)).max(1.0);
            let want = (chars_per_line * lines) as usize;
            let mut out = String::new();
            for (i, w) in PLACEHOLDER.split(' ').cycle().enumerate() {
                if out.len() >= want || i >= 10_000 {
                    break;
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(w);
            }
            out
        }
        _ => PLACEHOLDER.split(". ").next().unwrap_or(PLACEHOLDER).to_string() + ".",
    };
    t.runs = vec![TextRun { text, style, inline: None }];
    refresh_bounds(t);
}

pub(crate) fn special_char(name: &str) -> Option<&'static str> {
    Some(match name {
        "bullet" => "•",
        "copyright" => "©",
        "ellipsis" => "…",
        "paragraph" => "¶",
        "registered" => "®",
        "section" => "§",
        "trademark" => "™",
        "emDash" => "—",
        "enDash" => "–",
        "discretionaryHyphen" => "\u{00AD}",
        "nonBreakingHyphen" => "\u{2011}",
        "doubleLeftQuote" => "“",
        "doubleRightQuote" => "”",
        "singleLeftQuote" => "‘",
        "singleRightQuote" => "’",
        "emSpace" => "\u{2003}",
        "enSpace" => "\u{2002}",
        "hairSpace" => "\u{200A}",
        "sixthSpace" => "\u{2006}",
        "thinSpace" => "\u{2009}",
        "nonBreakingSpace" => "\u{00A0}",
        "figureSpace" => "\u{2007}",
        "punctuationSpace" => "\u{2008}",
        "thirdSpace" => "\u{2004}",
        "quarterSpace" => "\u{2005}",
        "tab" => "\t",
        // A line break inside the paragraph, as Shift+Enter types it.
        "forcedLineBreak" => "\u{2028}",
        "paragraphReturn" => "\n",
        _ => return None,
    })
}

/// The character a Windows Alt + keypad code with a leading 0 types (`Alt+0176` → `°`), as
/// `type.insert {code}` takes it: 128–159 in the Windows-1252 code page (`0151` → `—`), the
/// Unicode code point otherwise (`8364` → `€`). Control characters type nothing.
/// <https://www.unicode.org/Public/MAPPINGS/VENDORS/MICSFT/WINDOWS/CP1252.TXT>
pub(crate) fn alt_code_char(code: u64) -> Option<char> {
    const CP1252: [u16; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C,
        0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
    ];
    let cp = match code {
        128..=159 => u32::from(*CP1252.get(usize::try_from(code - 128).ok()?)?),
        _ => u32::try_from(code).ok()?,
    };
    char::from_u32(cp).filter(|c| !c.is_control() || *c == '\t')
}

/// The character `type.insert {unicode}` names: its code point in hex, as `00B0`, `U+00B0` or
/// `0x00B0`.
fn unicode_char(u: &str) -> Option<char> {
    let u = u.trim();
    let hex = u.strip_prefix("U+").or_else(|| u.strip_prefix("u+")).or_else(|| u.strip_prefix("0x")).unwrap_or(u);
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(hex, 16).ok()?).filter(|c| !c.is_control() || *c == '\t')
}

fn insert_char(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.insert";
    // Every source is type-checked before one is chosen, so a bad value is refused even when a
    // source ahead of it is given.
    let ch = text_param(p, "char", C)?;
    let txt = text_param(p, "text", C)?;
    let code = match crate::cmd::given(p, "code") {
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(C, "`code` must be a whole number"))?),
        None => None,
    };
    let uni = text_param(p, "unicode", C)?;
    let text = match (ch, txt, code, uni) {
        (Some(c), ..) => special_char(c).ok_or_else(|| bad(C, format!("unknown character `{c}`")))?.to_string(),
        (None, Some(t), ..) => t.to_string(),
        (None, None, Some(code), _) => alt_code_char(code).ok_or_else(|| bad(C, format!("no character has code {code}")))?.to_string(),
        (None, None, None, Some(u)) => unicode_char(u).ok_or_else(|| bad(C, format!("`{u}` is no Unicode character")))?.to_string(),
        (None, None, None, None) => return Err(bad(C, "give `char`, `text`, `code` or `unicode`")),
    };
    let font = insert_font(s, p, C)?;
    if named_ids(p)?.is_none()
        && let Some(r) = insert_at_type_caret(s, &text, font.as_ref())?
    {
        return Ok(r);
    }
    let ids = texts(s, p, C)?;
    // When `text` is empty and every object ends with a run of text, the document and its undo
    // history stay as they are.
    let d = &s.doc()?.doc;
    let ends_with_text = |id: &NodeId| match d.node(*id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => t.runs.last().is_some_and(|r| r.inline.is_none()),
        _ => false,
    };
    if text.is_empty() && ids.iter().all(ends_with_text) {
        return Ok(ids_json(&ids));
    }
    let mut fonts = BTreeSet::new();
    s.edit("Typing", |d, _| {
        let styles = TypeStyles::of(d);
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let own = t.runs.last().map_or_else(CharStyle::default, |r| r.style.clone());
            let len = vectorcraft_text::edit::runs_len(&t.runs);
            // After a last paragraph break the text starts an empty paragraph, which can be in another style.
            let own = vectorcraft_text::edit::ParagraphEdit::of(t, len, len).inserted(own, || styles.clone());
            if let Some(font) = &font {
                let run = TextRun::new(text.clone(), in_font(font, own));
                fonts.extend(super::fonts::run_fonts(&run));
                t.runs.push(run);
                vectorcraft_text::edit::normalize(&mut t.runs);
            } else {
                match t.runs.last_mut() {
                    Some(r) if r.inline.is_none() && (text.is_empty() || r.style == own) => r.text.push_str(&text),
                    // After an inline graphic, or in a paragraph in another style: a run of its own.
                    _ => t.runs.push(TextRun::new(text.clone(), CharStyle { glyph_alternate: None, ..own })),
                }
            }
            refresh_bounds(t);
        }
        Ok(())
    })?;
    Ok(inserted(&ids, fonts))
}

/// The font change of `type.insert {font?, style?}`; `None` without either.
fn insert_font(s: &Session, p: &Value, c: &str) -> Result<Option<CharChange>> {
    let params = ["font", "style"].into_iter().filter_map(|key| p.get(key).map(|value| (key.to_owned(), value.clone()))).collect();
    let change = CharChange::parse(&Value::Object(params), c, &s.doc()?.doc.setup)?;
    Ok((!change.is_empty()).then_some(change))
}

/// `st` in the font of `change` ([`vectorcraft_text::edit::with_insert_font`]).
fn in_font(change: &CharChange, st: CharStyle) -> CharStyle {
    let mut fitted = st.clone();
    change.apply(&mut fitted);
    vectorcraft_text::edit::with_insert_font(st, fitted.font_family, fitted.font_style)
}

/// What `type.insert` returns: the objects it changed, and the warnings when a font of `fonts`, which
/// it set the text in, isn't available.
fn inserted(ids: &[NodeId], fonts: BTreeSet<super::fonts::UsedFont>) -> Value {
    let mut out = ids_json(ids);
    super::fonts::warn_set_fonts(&mut out, fonts);
    out
}

/// `type.insert` while the Type tool edits text: `text` (in `font`, when given) replaces the
/// tool's selection (inserts at its caret) as one undo step, and the caret goes after it. `None`
/// when no text is being edited.
fn insert_at_type_caret(s: &mut Session, text: &str, font: Option<&CharChange>) -> Result<Option<Value>> {
    let tool = s.tool_options();
    let Some(id) = tool.get("editing").and_then(Value::as_u64).map(NodeId) else { return Ok(None) };
    if !matches!(s.doc()?.doc.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
        return Ok(None);
    }
    // A typing session ends first: the insertion is a step of its own. Typing that Real-time
    // Drawing off left unapplied is applied first, and the caret is read in the typed text.
    let story_selected = tool.get("story").and_then(Value::as_array).is_some_and(|story| !story.is_empty());
    let inserts = !text.is_empty() || tool.get("start") != tool.get("end") || story_selected;
    if inserts && tool.get("typing").and_then(Value::as_bool) == Some(true) {
        s.set_tool_option("commitTyping", &Value::Bool(true));
        super::settle_interaction(s)?;
    }
    let d = &s.doc()?.doc;
    let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { return Ok(None) };
    let len = vectorcraft_text::edit::runs_len(&t.runs);
    let g = |k: &str| tool.get(k).and_then(Value::as_u64).map_or(len, |v| (v as usize).min(len));
    let (x, y) = (g("start"), g("end"));
    let (a, b) = (x.min(y), x.max(y));
    // After Select All in threaded text the whole story is selected: the other frames' text goes
    // in the same edit, as when typing replaces it.
    let story: Vec<NodeId> = tool.get("story").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(NodeId).collect();
    let clear: Vec<u64> = if a == 0 && b == len && story.contains(&id) {
        let has_text = |f: &NodeId| matches!(d.node(*f).map(|n| &n.kind), Some(NodeKind::Text(o)) if !o.runs.iter().all(|r| r.text.is_empty()));
        story.iter().filter(|f| **f != id && has_text(f)).map(|f| f.0).collect()
    } else {
        vec![]
    };
    if text.is_empty() && a == b && clear.is_empty() {
        return Ok(Some(ids_json(&[id])));
    }
    let own = || vectorcraft_text::edit::typed_style(t, a, b, || TypeStyles::of(d));
    let run = font.filter(|_| !text.is_empty()).map(|font| TextRun::new(text, in_font(font, own())));
    // The frame's place in the story once the edit has cleared the frames in `clear`.
    let start: usize =
        super::panelcmds::story_frames(s, id).iter().take_while(|(f, _)| *f != id).filter(|(f, _)| !clear.contains(&f.0)).map(|(_, n)| n).sum();
    let mut params = json!({"id": id.0, "start": a, "end": b, "insert": text, "clear": clear});
    if let Some(run) = &run {
        params["runs"] = json!([run]);
    }
    let r = super::textedit::edit_range(s, &params)?;
    let caret = r.get("caret").and_then(Value::as_u64).map_or(a + text.len(), |c| c as usize);
    // Threaded text re-flows in the edit: the caret goes to the frame its place moved to.
    super::panelcmds::select_story_range(s, id, start + caret, start + caret)?;
    Ok(Some(inserted(&[id], run.iter().flat_map(super::fonts::run_fonts).collect())))
}

// ---------- Find and Replace ----------

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte ranges of `needle` in run `i` of `runs`: a whole word looks past the run's ends at the
/// characters next to it, so a change of style inside a word is not a word boundary (#5901).
/// Matches stay inside the run.
pub(crate) fn find_in_run(runs: &[TextRun], i: usize, needle: &str, match_case: bool, whole_word: bool) -> Vec<(usize, usize)> {
    let Some(run) = runs.get(i) else { return vec![] };
    let before = runs.get(..i).and_then(|r| r.iter().rev().find_map(|r| r.text.chars().next_back()));
    let after = runs.get(i + 1..).and_then(|r| r.iter().find_map(|r| r.text.chars().next()));
    find_all_between(&run.text, needle, match_case, whole_word, before, after)
}

/// Byte ranges of `needle` in `hay`, with `before` and `after` the characters on either side of
/// `hay` (none at the text's ends), which a whole word must not touch either.
fn find_all_between(hay: &str, needle: &str, match_case: bool, whole_word: bool, before: Option<char>, after: Option<char>) -> Vec<(usize, usize)> {
    let nc: Vec<char> = needle.chars().collect();
    if nc.is_empty() {
        return vec![];
    }
    let hc: Vec<(usize, char)> = hay.char_indices().collect();
    let eq = |a: char, b: char| if match_case { a == b } else { a == b || a.to_lowercase().eq(b.to_lowercase()) };
    let mut out = vec![];
    let mut i = 0;
    while i + nc.len() <= hc.len() {
        if (0..nc.len()).all(|k| eq(hc[i + k].1, nc[k])) {
            let prev = i.checked_sub(1).map_or(before, |j| hc.get(j).map(|x| x.1));
            let next = hc.get(i + nc.len()).map_or(after, |x| Some(x.1));
            if !whole_word || (!prev.is_some_and(is_word) && !next.is_some_and(is_word)) {
                let start = hc[i].0;
                let end = hc.get(i + nc.len()).map(|x| x.0).unwrap_or(hay.len());
                out.push((start, end));
                i += nc.len();
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The text objects Find and Replace and Find Next reach: on visible, unlocked layers, and not
/// inside a hidden or locked group, which hides or locks what it holds as a layer does (#5900).
/// The visible, unlocked type objects of visible, unlocked layers, off locked artboards, in paint
/// order: the text Find and Replace and Check Spelling go through.
pub(crate) fn all_texts(d: &Document) -> Vec<NodeId> {
    searched_texts(d, false, false)
}

/// [`all_texts`], with the type of hidden layers (`hidden_layers`) and of locked layers
/// (`locked_layers`) as well, as Check Hidden Layers and Check Locked Layers of Find and Replace
/// ask. The switches are about layers and sublayers: a hidden or locked object or group keeps its
/// type out, and so does a locked artboard.
fn searched_texts(d: &Document, hidden_layers: bool, locked_layers: bool) -> Vec<NodeId> {
    fn visit(n: &Node, locks: &LockedArtboards<'_>, layers: (bool, bool), v: &mut Vec<NodeId>) {
        let layer = matches!(n.kind, NodeKind::Layer { .. });
        if (!n.visible && !(layer && layers.0)) || (n.locked && !(layer && layers.1)) {
            return;
        }
        if matches!(n.kind, NodeKind::Text(_)) && !locks.holds_id(n.id) {
            v.push(n.id);
        }
        for c in n.children().into_iter().flatten() {
            visit(c, locks, layers, v);
        }
    }
    let mut v = vec![];
    let locks = d.locked_artboards();
    for l in &d.layers {
        visit(l, &locks, (hidden_layers, locked_layers), &mut v);
    }
    v
}

/// What Find and Replace looks for: the text, Match Case and Find Whole Word.
struct Query {
    find: String,
    match_case: bool,
    whole_word: bool,
}

impl Query {
    /// The `find`, `matchCase` and `wholeWord` params of command `c`. An empty or missing `find`
    /// is an error.
    fn of(p: &Value, c: &str) -> Result<Self> {
        let find = text_param(p, "find", c)?.filter(|f| !f.is_empty()).ok_or_else(|| bad(c, "missing `find`"))?.to_string();
        Ok(Self { find, match_case: switch_or(p, "matchCase", false, c)?, whole_word: switch_or(p, "wholeWord", false, c)? })
    }

    /// The matches in `t`, in reading order, each as (start, end), the bytes of the match in the
    /// object's plain text. A match stays inside one style run, and an inline graphic is art, not
    /// characters to find.
    fn matches(&self, t: &TextObject) -> Vec<(usize, usize)> {
        let mut hits = vec![];
        let mut base = 0;
        for (ri, r) in t.runs.iter().enumerate() {
            if r.inline.is_none() {
                hits.extend(find_in_run(&t.runs, ri, &self.find, self.match_case, self.whole_word).into_iter().map(|(a, b)| (base + a, base + b)));
            }
            base += r.text.len();
        }
        hits
    }
}

/// Replace the match at bytes `start..end` of the plain text of `t`, which lies inside one run,
/// with `rep`. The run is looked up by the bytes: replacing a later match can restyle characters,
/// which drops empty runs and joins runs of one style. The paragraph styles and the ruby follow
/// the edit, as `text.editRange` moves them, and so does the look of the characters that a
/// paragraph break put in or taken out moves to another paragraph (`styles`: the document's type
/// styles). The caller refreshes the bounds.
pub(crate) fn replace_match(t: &mut TextObject, start: usize, end: usize, rep: &str, styles: &TypeStyles) {
    let mut base = 0;
    let run = t.runs.iter().position(|r| {
        let holds = start < base + r.text.len();
        if !holds {
            base += r.text.len();
        }
        holds
    });
    let (Some(run), Some(a), Some(b)) = (run, start.checked_sub(base), end.checked_sub(base)) else { return };
    if !t.runs.get(run).is_some_and(|r| a <= b && r.text.is_char_boundary(a) && r.text.is_char_boundary(b)) {
        return;
    }
    let breaks = rep.contains('\n') || t.runs.get(run).and_then(|r| r.text.get(a..b)).is_some_and(|m| m.contains('\n'));
    let around = (breaks && styles.holds_chars()).then(|| vectorcraft_text::edit::ParagraphEdit::of(t, start, end));
    t.splice_paras(start, end, rep);
    if let Some(r) = t.runs.get_mut(run) {
        r.text.replace_range(a..b, rep);
    }
    t.ruby_after_replace(start, end, rep.len());
    if let Some(around) = around {
        around.follow(t, start + rep.len(), true, styles);
    }
}

fn find_replace(s: &mut Session, p: &Value) -> Result<Value> {
    if p.get("query").is_some() {
        return super::search_replace::run_structured_find_replace(s, p);
    }
    const C: &str = "edit.findReplace";
    let q = Query::of(p, C)?;
    let rep = text_param(p, "replace", C)?.unwrap_or("").to_string();
    let (hidden, locked) = (switch_or(p, "hiddenLayers", false, C)?, switch_or(p, "lockedLayers", false, C)?);
    let ids = match crate::cmd::given(p, "ids") {
        Some(_) => text_ids(&s.doc()?.doc, &checked_ids_param(s, p, "ids", C)?),
        None => searched_texts(&s.doc()?.doc, hidden, locked),
    };
    let st = s.doc()?;
    // Every match, and the matches that do not already read as the replacement.
    let (total, replaced) = ids
        .iter()
        .filter_map(|id| match &st.doc.node(*id)?.kind {
            NodeKind::Text(t) => {
                let plain = t.plain_text();
                let hits = q.matches(t);
                Some((hits.len(), hits.iter().filter(|(a, b)| plain.get(*a..*b) != Some(rep.as_str())).count()))
            }
            _ => None,
        })
        .fold((0, 0), |(n, r), (hn, hr)| (n + hn, r + hr));
    if replaced == 0 {
        return Ok(json!({ "count": total, "replaced": 0 }));
    }
    super::overprint::edit_counted(s, "Replace", |d| {
        let mut changed = 0;
        let styles = TypeStyles::of(d);
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let plain = t.plain_text();
            let hits: Vec<_> = q.matches(t).into_iter().filter(|(a, b)| plain.get(*a..*b) != Some(rep.as_str())).collect();
            if hits.is_empty() {
                continue;
            }
            if q.find.contains('\n') && !rep.contains('\n') {
                // The matches join paragraphs, whose characters go straight to the style of the first.
                let edits: Vec<_> = hits.into_iter().map(|(a, b)| (a, b, rep.as_str())).collect();
                vectorcraft_text::edit::replace_plain_each(t, &edits, &styles);
            } else {
                // Last match first, so the offsets of earlier ones stay valid, and a paragraph after
                // a break put in takes the style that the one before it had, not the first one's.
                for (a, b) in hits.into_iter().rev() {
                    replace_match(t, a, b, &rep, &styles);
                }
            }
            changed += 1;
            refresh_bounds(t);
        }
        Ok(changed)
    })?;
    Ok(json!({ "count": total, "replaced": replaced }))
}

/// A match of Find and Replace: bytes `start..end` of the plain text of type object `id`.
#[derive(Clone, Copy)]
struct Match {
    id: NodeId,
    start: usize,
    end: usize,
}

impl Match {
    /// The `id`, `start` and `end` that `p` gives for a match, under command `c`: an object id and
    /// two byte offsets, put in order as `text.editRange` orders its own.
    fn of(p: &Value, c: &str) -> Result<Self> {
        let whole = |key: &str| index_opt(p, key, c)?.ok_or_else(|| bad(c, format!("missing `{key}`")));
        let id = object_param(p, "id", c)?.ok_or_else(|| bad(c, "missing `id`"))?;
        let (start, end) = (whole("start")?, whole("end")?);
        Ok(Self { id, start: start.min(end), end: start.max(end) })
    }
}

fn find_next(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.findNext";
    let q = Query::of(p, C)?;
    let backwards = switch_or(p, "backwards", false, C)?;
    let (hidden, locked) = (switch_or(p, "hiddenLayers", false, C)?, switch_or(p, "lockedLayers", false, C)?);
    // A `from` that is no object gives no `id`, and is refused as one without it. A null `from`
    // starts at the first match, whatever is selected.
    let from = match p.get("from") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => Some(Some(Match::of(v, C)?)),
    };
    let st = s.doc()?;
    // The objects in the order the search visits them: from the top of the stacking order down,
    // or with Search Backwards from the bottom up.
    let mut order = searched_texts(&st.doc, hidden, locked);
    if !backwards {
        order.reverse();
    }
    // Every match in that order as (object's place, match): inside an object in reading order, or
    // with Search Backwards from its end.
    let mut all: Vec<(usize, Match)> = vec![];
    for (place, id) in order.iter().enumerate() {
        let Some(NodeKind::Text(t)) = st.doc.node(*id).map(|n| &n.kind) else { continue };
        let mut hits = q.matches(t);
        if backwards {
            hits.reverse();
        }
        all.extend(hits.into_iter().map(|(start, end)| (place, Match { id: *id, start, end })));
    }
    if all.is_empty() {
        return Ok(json!({ "id": null, "count": 0 }));
    }
    // The search goes on from `from`, or from the whole of the first selected type object it
    // visits, so that the same call again reaches the next object. From anywhere else it starts
    // at the first match.
    let from = from.unwrap_or_else(|| {
        st.selection.objects.iter().filter(|id| order.contains(id)).find_map(|id| match &st.doc.node(*id)?.kind {
            NodeKind::Text(t) => Some(Match { id: *id, start: 0, end: t.runs.iter().map(|r| r.text.len()).sum() }),
            _ => None,
        })
    });
    let after = |(place, m): &(usize, Match), at: usize, f: &Match| {
        *place > at || (*place == at && if backwards { m.end <= f.start } else { m.start >= f.end })
    };
    let k = from
        .and_then(|f| order.iter().position(|id| *id == f.id).map(|at| (at, f)))
        .and_then(|(at, f)| all.iter().position(|hit| after(hit, at, &f)))
        .unwrap_or(0);
    let Some((_, m)) = all.get(k).copied() else { return Ok(json!({ "id": null, "count": 0 })) };
    let count = all.len();
    // Type that a selection tool can't reach (on a hidden or locked layer) is found without being
    // selected.
    let selected = all_texts(&st.doc).contains(&m.id);
    if selected && st.selection.objects != [m.id] {
        s.select(|_, sel| sel.set([m.id]))?;
    }
    let index = if backwards { count - k } else { k + 1 };
    Ok(json!({ "id": m.id.0, "start": m.start, "end": m.end, "index": index, "count": count, "selected": selected }))
}

fn replace_one(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.replaceMatch";
    let q = Query::of(p, C)?;
    let rep = text_param(p, "replace", C)?.unwrap_or("").to_string();
    let m = Match::of(p, C)?;
    let st = s.doc()?;
    let t = match st.doc.node(m.id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => t,
        Some(_) => return Err(bad(C, format!("node {} is not text", m.id.0))),
        None => return Err(EngineError::NoNode(m.id)),
    };
    if !q.matches(t).contains(&(m.start, m.end)) {
        return Err(bad(C, format!("no match of `find` at bytes {}..{} of object {}", m.start, m.end, m.id.0)));
    }
    let end = m.start + rep.len();
    if t.plain_text().get(m.start..m.end) == Some(rep.as_str()) {
        return Ok(json!({ "id": m.id.0, "start": m.start, "end": end, "replaced": false }));
    }
    s.edit("Replace", |d, _| {
        let styles = TypeStyles::of(d);
        let Some(NodeKind::Text(t)) = d.node_mut(m.id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(m.id)) };
        replace_match(t, m.start, m.end, &rep, &styles);
        refresh_bounds(t);
        Ok(())
    })?;
    Ok(json!({ "id": m.id.0, "start": m.start, "end": end, "replaced": true }))
}

// ---------- Paste without Formatting ----------

/// Set the type in `n` in the attributes `plain`, in one run, but for its paints ([`PlainType::unpainted`]).
fn strip_formatting(n: &mut vectorcraft_doc::Node, plain: &PlainType) {
    if let NodeKind::Text(t) = &mut n.kind {
        let text = t.plain_text();
        t.runs = vec![TextRun { text, style: plain.unpainted(), inline: None }];
        t.set_all_paras(plain.para.clone());
        refresh_bounds(t);
    }
    // A graph keeps its labels' character and paragraph formats for each redraw: they go with the
    // labels' own formatting, and the labels are set in a new graph's label formats. The graph's generated
    // bounds follow its changed labels, so the next redraw does not read them as a move.
    if n.extras().graph.is_some() {
        super::graph::edit_graph_art(n, |n| super::graph::plain_labels(n, &|n| strip_formatting(n, plain)));
        return;
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            strip_formatting(std::sync::Arc::make_mut(c), plain);
        }
    }
}

fn paste_plain(s: &mut Session, p: &Value) -> Result<Value> {
    // Showing merged colors copies each object's mask.
    s.clipboard.check_mask_copies(1)?;
    let saved = s.clipboard.nodes.clone();
    // Pasted colors linked to a swatch merged with the document's show its color, so a pasted pie's legend labels take
    // the contrast of the wedges as pasted. A `swatchConflict` the paste refuses is left to its error.
    if let (Ok(choices), Ok(st)) = (super::clipboard::SwatchChoices::parse("edit.pasteWithoutFormatting", p), s.doc()) {
        let same_doc = s.clipboard.source_doc == Some(st.uid);
        let d = std::sync::Arc::clone(&st.doc);
        s.clipboard.show_merged_colors(&d, &choices, same_doc);
    }
    let paste = find_command("edit.paste").map(|c| c.run).ok_or_else(|| EngineError::Other("paste unavailable".into()))?;
    let d = std::sync::Arc::clone(&s.doc()?.doc);
    let plain = PlainType::of(&d);
    {
        // Measured in the fonts of the document, for the place it is pasted at.
        let _fonts = (!d.composite_fonts.is_empty()).then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        s.clipboard.nodes.iter_mut().for_each(|n| strip_formatting(n, &plain));
    }
    // The paste edits the document without a copy.
    drop(d);
    s.clipboard.unformatted = Some(std::sync::Arc::new(plain));
    let r = paste(s, p);
    s.clipboard.unformatted = None;
    s.clipboard.nodes = saved;
    if r.is_ok()
        && let Some(e) = s.active_mut().and_then(|d| d.history.undo.last_mut())
    {
        e.label = "Paste without Formatting".into();
    }
    r
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{TEXT_KINDS_FOUND, find_command, unicode_char};

    /// The type commands' enabled checks walk the selection once between them, and again after the
    /// selection changes and after an edit that keeps the selection.
    #[test]
    fn the_kinds_of_selected_type_are_found_once_for_each_document_and_selection() {
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
        let point = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "Point"})).unwrap()["id"].clone();
        let on = |s: &crate::Session| {
            ["text.areaOptions", "type.pathOptions", "type.convertToAreaType", "type.convertToPointType", "type.changeCase"]
                .map(|id| (find_command(id).unwrap().enabled)(s).is_ok())
        };
        let found = || TEXT_KINDS_FOUND.replace(0);
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();
        found();
        assert_eq!(on(&s), [false; 5]);
        assert_eq!(found(), 1, "five checks of one selection");
        s.execute("select.set", &json!({"ids": [point]})).unwrap();
        found();
        assert_eq!(on(&s), [false, false, true, false, true]);
        assert_eq!(found(), 1, "another selection");
        s.execute("type.convertToAreaType", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [point]})).unwrap();
        found();
        assert_eq!(on(&s), [true, false, false, true, true], "the same object is area type after the edit");
        assert_eq!(found(), 1, "an edited document");
    }

    #[test]
    fn unicode_char_rejects_sign_in_hex_digits() {
        assert_eq!(unicode_char("+B0"), None);
        assert_eq!(unicode_char("U++B0"), None);
        assert_eq!(unicode_char("U+"), None);
        assert_eq!(unicode_char("00B0"), Some('°'));
        assert_eq!(unicode_char("U+00B0"), Some('°'));
        assert_eq!(unicode_char("0x00B0"), Some('°'));
    }
}
