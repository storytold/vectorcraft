//! Rich text editing commands: range edits and range styling (what the Type tool and the
//! Character panel use while editing), creating area / on-path type from a path, and Fit Headline.

use craft_geom::{Affine, Point, Vec2};
use serde_json::{Value, json};
use unicode_normalization::char::is_combining_mark;
use vectorcraft_color::Paint;
use vectorcraft_doc::text::{FileFonts, TypeStyles, text_hash};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, Node, NodeId, NodeKind, ParaStyle, RubySpan, Selection, TextKind, TextObject, TextRun, TypeFragment,
};
use vectorcraft_text::{FontDb, FontFace, edit};

use super::fonts::font_unavailable;
use super::menucmds::whole_or;
use super::stroke::StrokeChange;
use super::textwrap_results::{warn_dropped, with_dropped};
use super::typecmd::{BASELINE_SHIFTS, CHAR_SCALES, CHAR_SPACINGS, area_text, refresh_bounds};
use super::typemenu::has_selected_text;
use super::{
    CommandSpec, EngineError, Result, Session, bad, bool_or, check_numbers, check_switches, cmd, color_value, finite_numbers, has_doc, has_selection,
    in_range, index, number_or, object_param, param_in, str_param, switch_or, targets, text_param,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "text.editRange",
            "Edit Text",
            [],
            None,
            "{id, start: byte, end: byte, insert?: string, runs?: [{text, style}], clear?: [id…] (other type objects whose whole text goes in the same edit, as when typing replaces a threaded story that Select All selected), paras?: [{…}…] (the attributes of the paragraphs the inserted text is in, one each, as a saved document's text object has them; default: the paragraph the range starts in and the ones the insertion starts keep its attributes), ruby?: [{start, end, text, position?, align?, sizePercent?, overhang?}…] (the object's ruby after the edit; default: the ruby it has moves with the text)} replace bytes start..end of the plain text (inserted text takes the replaced text's style unless styled `runs` are given) → {id, caret}",
            has_doc,
            edit_range
        ),
        cmd!(
            "text.paste",
            "Paste Text",
            [],
            None,
            "{id, start?: byte (default 0), end?: byte (default: the end of the text), clear?: [id…] (as text.editRange), swatchConflict?, profileMismatch? (as edit.paste)} put the characters the Type tool or a script copied last in place of bytes start..end of the plain text with their character and paragraph attributes and ruby, as one undo step, what the Type tool runs for characters copied from another document (or whose resources were taken out of this one since). A pasted paragraph that joins text of the paragraph it is pasted into takes that paragraph's attributes. The symbols of their inline graphics, patterns, swatches, character and paragraph styles, composite fonts and Kinsoku sets they use come in as edit.paste brings those of objects: one of the same name that differs comes in renamed, and by default a global or spot color whose name the document gives another color takes the document's. An error when the clipboard holds no characters copied from type → {id, caret, added, merged, renamed, warnings, profileMismatch? (as edit.paste)}",
            has_doc,
            paste_type
        ),
        cmd!(
            "text.startList",
            "Bullets and Numbering",
            [],
            None,
            "{id, at?: byte (default: the end of the text)} start a list from typed characters, what the Type tool runs when a space is typed on its own: when the text from the start of the paragraph that `at` is in up to `at` is \"1. \" or \"1) \" (a numbered list in 1, 2, 3), \"A. \" or \"A) \" (a numbered list in A, B, C), \"* \" (a bulleted list with the filled dot), \"+ \" (the hollow circle), \"# \" (the filled square) or \"> \" (the dash), and the paragraph is in no list, those characters are removed and the paragraph joins that list as one undo step (left and first-line indents of 0 become 18 and -18, as text.setFormat sets them); otherwise nothing changes → {id, started: bool, caret: byte (the paragraph's start when started, else `at`)}",
            has_doc,
            start_list
        ),
        cmd!(
            "text.setRangeStyle",
            "Character",
            [],
            None,
            "{id? (default: the text the Type tool edits, its selected characters when it has any, else the one selected type object), start?: byte, end?: byte (default: all text), typeSelection?: bool = false (true: the text named is what the Type tool has selected; an action leaves out `id`, `start`, `end` and `story` and styles the text selected when it plays, all the selected type objects when none is being edited), selectedText?: {ids} (the journal records those type objects here, for a replay), story?: bool = false (all the text of every frame of the threaded story `id` is a frame of, in one undo step; no `start` or `end`), font?, style?, size?: pt 0.1..1296 (outside it: an error), leading?: pt 0.1..5000|\"auto\" (on area type with Dynamic Text (Block) on, a leading change sets the frame's line gap to the new leading less the size of the first character changed, within -1296..1296 pt, as text.setStyle), keepLineGap?: bool = false (as text.setStyle), tracking?: 1/1000 em -1000..10000, kerning?: 1/1000 em -1000..10000|\"auto\"|\"optical\" (the space after each character), kerningBefore?: 1/1000 em -1000..10000 (the space before a character that starts a line by itself: the first character of the text, of a paragraph or after a forced line break; no effect elsewhere; 0 by default), caretKerning?: \"auto\"|\"optical\" (the kerning chosen at the start of a line, where it sets kerningBefore 0; an action sets it as kerning when it plays), baselineShift?: pt -1296..1296, hScale?, vScale?: % 1..10000 (a number outside its range is an error), rotation?: deg counter-clockwise (0: upright), fill?: colour|\"none\", stroke?: colour|\"none\" (#rrggbbaa and #rgba are refused in both; each also takes one of {swatch: name, tint?: %}, {gradient: {…}} and {pattern: name, patternMatrix?: [a, b, c, d, e, f]}, which paint the characters as paint.setFill and paint.setStroke do: a color keeps its link to a global or spot swatch, a gradient vector and patternMatrix are in document coordinates, and characters without a stroke weight get 1 pt unless the command gives a weight; any other key next to them is an error), keepSame?: bool = false (characters that already have the paint object given as fill or stroke keep it, with the angle and place of their gradient, and a stroke weight of 0), keepModel?: bool (fill and stroke, as paint.setFill), strokeWidth?: pt 0..1000, strokeOptions?: {weight? (0..1000), cap?, join?, miterLimit? (1..500), align?, dash?, dashOffset?, alignDashes?} (as stroke.set: the character stroke), underline?, strikethrough?, allCaps?: bool, smallCaps?: bool, position?: \"normal\"|\"superscript\"|\"subscript\" (sizes from Document Setup), features?: [\"dlig\", \"-liga\", \"salt=2\", …] (swsh, ss01–ss20, salt, titl, pnum, lnum, sups, subs, numr, dnom and aalt take the font's alternate number as `tag=N`, N 0–65535: \"salt=2\" draws the second alternate of each glyph that has one, \"salt\" is \"salt=1\", \"-salt\" and \"salt=0\" are off; \"hkna\" is H or V Style, kana in the font's forms for the writing direction, shaped as `vkna` in vertical type, and \"ital\" is Roman Italics, half-width alphanumerics in the font's italic forms, both on or off only; the range is shaped with its word, so a letter's alternate keeps it joined to its neighbours), featureChanges?: [\"tnum\", \"-onum\", \"salt=2\", …] (OpenType features turned on, or with - off, on top of each character's own, a value replacing the feature's last one; its other features are kept), charAlign?: \"romanBaseline\"|\"emBoxTop\"|\"emBoxCenter\"|\"emBoxBottom\"|\"icfTop\"|\"icfBottom\", proportionalMetrics?: bool (full-width glyphs on the font's proportional widths: `palt` in horizontal type, `vpal` in vertical type), tateChuYoko?: bool (Character panel menu › Tate-chu-yoko, with Show East Asian Options: in vertical type those characters stand side by side across one em of the column; kept on the characters and ignored in horizontal type), tcyUpDown?, tcyLeftRight?: pt -1296..1296 (Character panel menu › Tate-chu-yoko Settings: in vertical type a block of tate-chu-yoko characters moves up by a positive Up/Down and down by a negative one, right by a positive Left/Right and left by a negative one, as one piece with the values of its first character; on a vertical path a positive Up/Down moves it toward the path's start and a positive Left/Right to the path's left; 0 by default; automatic digit blocks and horizontal type do not move; neither turns tateChuYoko on), warichu?: bool (Character panel menu › Warichu, with Show East Asian Options: the characters are set at warichuScale percent of their size and stacked on warichuLines lines inside their line, one above the other in horizontal type and side by side in vertical type, the first line above or to the right; a stretch of them is one block with the settings of its first character that stays whole on one line and may run past its end; type on a path sets them at their own size), warichuLines?: 1..6 (default 2), warichuGap?: pt 0..100 (the space between the lines, default 0), warichuScale?: % 10..100 (default 50), warichuAlign?: \"auto\"|\"left\"|\"center\"|\"right\"|\"justifyLeft\"|\"justifyCenter\"|\"justifyRight\"|\"justifyAll\" (Warichu Settings: how the lines line up along the block, which is as long as its longest line; the justify values spread every line but the last, which is set left, centered or right, or spread with justifyAll; auto, the default, sets them as justifyLeft; left and right are top and bottom in vertical type; none of them turns warichu on), warichuCharsBefore?, warichuCharsAfter?: 1..10 (default 1; Warichu Settings › Line Breaking Options: the fewest characters a line of the block holds before a break to its next line and after one; a block too short for its warichuLines with them is set on fewer lines), akiLeft?, akiRight?: 1/1000 em 0..1000 (Character panel › Insert Aki Left and Right, with Show East Asian Options: space before and after each character in reading order, on its left and right in left-to-right type, on its right and left in right-to-left type, above and below it in vertical type; a ligature or a letter with its marks takes the values of its first character; line wrapping counts it, alignment keeps it at a line's ends and justification does not stretch or narrow it; 0 by default; a value that is not a number or is outside the range is refused, naming the key), tsume?: % 0..100 (Character panel › Tsume, with Show East Asian Options: the share of the blank space on each side of each character's ink, inside its own width, that is taken away, the glyph keeping its shape; 100 sets the ink edge to edge; a color glyph's ink is its color art or bitmap; a character without ink, such as a space, keeps its width; a ligature or a letter with its marks takes the value of its first character; tracking, kerning and Insert Aki are added after it, and justification keeps it; in vertical type an upright character is measured above and below its ink inside its cell down the column, a character lying on its side along its own width, and a tate-chu-yoko block's characters across the column, the block keeping its one em; 0 by default; a value that is not a number or is outside the range is refused), diacriticHorizontal?, diacriticVertical?: 1/1000 em -1000..1000 (Character panel › Adjust Horizontal and Vertical Diacritic Position, with Show Indic Options: the font's mark glyphs among the characters, those its GDEF table classes as marks such as Arabic harakat and Hebrew points, move right by a positive horizontal value and up by a positive vertical one, relative to their letters, in thousandths of the size; a harakat or Hebrew point styled apart from its letter takes its own values and stays attached to it, and another mark takes its letter's; letters and fonts without mark classes do not move; 0 by default; a value that is not a number or is outside the range is refused, naming the key), standardVerticalRoman?: bool (Character panel menu › Standard Vertical Roman Alignment, with Show East Asian Options: in vertical type those half-width characters, such as Latin letters and digits, stand upright one below the other instead of being rotated; spaces and tate-chu-yoko blocks are not changed; kept on the characters and ignored in horizontal type; off by default), noBreak?: bool (Character panel menu › No Break: these characters stay on one line, including across a space inside the run), kashidas?: bool (Character panel menu › Kashidas: selected characters allow insertion only when both joined neighbors have it on; on by default), charDirection?: \"default\"|\"leftToRight\"|\"rightToLeft\" (Character panel menu › Character Direction: the characters are set left to right or right to left inside their paragraph, as a Unicode bidi embedding; default: as the bidi algorithm sets them), digits?: \"default\"|\"arabic\"|\"hindi\"|\"farsi\"|\"devanagari\"|\"bengali\"|\"gurmukhi\"|\"gujarati\"|\"odia\"|\"tamil\"|\"telugu\"|\"kannada\"|\"malayalam\" (Character panel menu › Digits: the numeral system every digit is drawn in, whatever was typed: Western, Arabic-Indic (hindi), Eastern Arabic-Indic (farsi) or an Indic script's own digits), glyphForm?: \"traditional\"|\"expert\"|\"jis04\"|\"jis90\"|\"jis78\"|\"jis83\"|\"fullWidth\"|\"halfWidth\"|\"thirdWidth\"|\"quarterWidth\"|\"default\" (Glyphs panel menu, with Show East Asian Options: the characters are drawn in that form of the font, the OpenType feature trad, expt, jp04, jp90, jp78, jp83, fwid, hwid, twid or qwid, one form at a time; a character the font has no such glyph for keeps its own; \"default\", Revert To Default Forms, draws the font's default glyphs; a form other than \"default\" takes away the characters' glyph choice (text.setGlyphAlternate); with fullWidth, halfWidth, thirdWidth or quarterWidth, proportionalMetrics is kept but `palt` is not applied, and the font's pair kerning is turned off; another value is refused), fontHeightReference?: \"emBox\"|\"capHeight\"|\"xHeight\"|\"icfBox\" (Character panel › Set Font Height Reference: the height of the font that size measures, the em box by default; with a font that has no such height, or one outside 0.1 to 2 em, the em box), language?: name|tag (Character panel › Language: one of Document Setup's languages by name or BCP 47 tag, case-insensitive, such as \"Turkish\" or \"tr\"; the characters are shaped in it, so the font uses that language's forms (OpenType `locl`); saved as the tag, English: USA, the default, as none; new type takes the document's language), fontAxes?: {\"wght\": 650, …} (Character panel › Variable Font: the setting of each variation axis named, in the axis's units and clamped to its range; null: back to the style's own setting; other axes keep theirs; tags the font has no axis for are left out; a font or style change clears them; text.fontList {family, style} lists the axes), glyphAlternate?: null (takes away the glyph choice text.setGlyphAlternate made on the characters, in the same undo step as the other attributes; any other value is refused), glyphSpan?: [before, after] (non-negative counts of Unicode scalar values to include before and after the picked character when a glyph action plays. Stops at the text ends. Explicit start and end take precedence)} style a character range (size/leading/baselineShift are document points and hScale includes the object transform; runs are split at the range ends) → {id, runs, fontChanged?: bool (with font, as text.setStyle), warning?: text (the font or style set isn't available: its type is drawn in the fallback font or the family's closest style), warningDetails?: [each warning by itself]}",
            has_doc,
            set_range_style
        ),
        cmd!(
            "text.touchType",
            "Touch Type",
            [],
            None,
            "{id, start: byte (a character of it), dx?: pt, dy?: pt, hScale?, vScale?: % 1..10000 (outside it: an error), rotation?: deg counter-clockwise (0: upright)} change one character (a ligature, one glyph for several characters, as a whole) as a Touch Type tool drag does, as one undo step: dx moves it along its line in reading order by changing the kerning of the character before it on the line and its own kerning, and the characters after it stay where they are (an error for the first logical character of a line or at a reading-direction boundary; supported in either reading direction; limited to what kerning from -1000 to 10000 can give); dy raises it (baseline shift, up from its line whatever its rotation, also for a character that takes no dx); dx and dy are document points; hScale (including the object transform), vScale and rotation set its scales and rotation as text.setRangeStyle does. The kerning of the two characters also keeps the character and the ones after it where they were along the line when the font kerned them with their neighbors; a change in the character's advance from scaling or rotation moves the ones after it by that amount. An error for a character of type on an open path that is not drawn because it falls before the path's start → {id, start, end} (the character's bytes)",
            has_doc,
            touch_type
        ),
        cmd!(
            "text.setGlyphAlternate",
            "Glyphs",
            [],
            None,
            "{id, start: byte (a character of it), gid: glyph id|null, typeSelection?: bool = false (true: the character is the one the Type tool has selected; an action leaves out `id` and `start` and takes the one selected when it plays)} draw that one character with another glyph of its font as one undo step, what a double-click in the Glyphs panel's Show › Alternates for Current Selection does: gid is one of the glyphs text.glyphAlternates lists for it (a ligature, or the separate glyph of a character in one, is drawn by its inContext entry instead: here the first is an error and the second leaves the ligature), a glyph no character maps and no feature reaches whose name is not another letter's (`a.salt` for a), its own default glyph, or null, puts the default glyph back. The text keeps the character, and its other attributes do not change. The choice is saved with the character's style and names the face it was made in (PostScript name and version): set in another font or version, or after the font goes missing, the character takes its default glyph; typed characters take their default glyphs. Choosing the glyph the character already draws is not an edit. An error when the character's font is not available (including any font folder problems), the glyph is not one of those, or the character's style does not draw it (All Caps, Small Caps, another numeral system) → {id, start, end (the character's bytes), gid (the glyph drawn)}",
            has_doc,
            set_glyph_alternate
        ),
        cmd!(
            query "text.glyphAlternates",
            "Glyphs",
            [],
            None,
            "{id, start: byte (a character of it)} the alternate glyphs of that character in its font, what the Glyphs panel's Show › Alternates for Current Selection lists: from the font's OpenType GSUB table, the glyphs that single and alternate substitutions put in place of the character's default glyph, `aalt` first, then `salt`, `ss01` to `ss20`, `swsh`, `cv01` to `cv99`, `hist`, `jalt`, `nalt`, `ornm` and `titl`, each glyph once, the default glyph only when `aalt` lists it; and in inContext the glyphs that ligature and contextual substitutions draw for the character in its word with `aalt`, `salt`, `ss01` to `ss20`, `swsh`, `liga`, `dlig` or `calt` turned on or off: a ligature from its first character, the separate glyph of a character in a ligature, a contextual form or the glyph without it, and an alternate of a letter with combining marks on it, with a `liga` or `dlig` ligature of the letter and a mark off (not listed there for a character drawn in a fallback font) → {char, font: family, style: style, default: glyph id, chosen: glyph id (the glyph drawn now), alternates: [{gid, feature}], inContext: [{gid, feature, start, end, featureChanges}]} (both empty when the font has none for it; an inContext glyph is drawn by text.setRangeStyle {id, start, end, featureChanges, glyphAlternate: null} with its own start, end and featureChanges, which take in every character of a ligature; the first is the default glyph in its word when an alternate feature draws another one; an error that includes any font folder problems when the character's font is not available)",
            has_doc,
            glyph_alternates
        ),
        cmd!(
            query "text.getRange",
            "Get Text Range",
            [],
            None,
            "{id, start?, end?, effective?: bool = false, story?: bool = false (the whole text of the threaded story `id` is a frame of, its frames in thread order; no `start` or `end`)} → {text, runs: [{text, style, inline?}], length}; effective takes the type's scale into the runs: size, leading, baseline shift, stroke weight, dashes, contour gradient distance and the raise of an inline graphic are in document points, pattern tiles and placed gradients have the size they are drawn at, and the horizontal scale is the transformed one (under an uneven scale strokes, dashes and contour distances take the square root of the transform's absolute determinant, the geometric mean of the two scales when the type is not sheared; text.setRangeStyle takes stroke weights and dashes at the same scale), and characters with a collapsed transform, or with a length too large for a number at that size, are an error; default returns stored local styles for rich-text copying",
            has_doc,
            get_range
        ),
        cmd!(
            "text.createInPath",
            "Area / Path Type",
            [],
            None,
            "{path: id, mode?: \"area\"|\"onPath\" = \"area\", parent?: id (a shown, unlocked layer or group: the type goes on top of its contents; default: in the path's place; refused: the groups text.create's parent refuses, a hidden or locked path and a clip group's clipping path), text?: \"\", vertical?: bool = false, at?: [x, y] (on-path start: nearest point; anything but two numbers: an error), flip?: bool = false (onPath: the type goes on the other side of the path, which runs the other way, and still starts at `at`; true with area: an error), size?: pt 0.1..1296 (outside it: an error), font?, style?, color?, attrs?: {name: value}, keepModel? (as text.create), fit?: none|autoHeight|shrinkText|block, fitMinPercent?, wordGap?, lineGap? (area: as text.areaOptions; default autoHeight when the autoSizeAreaType preference is on), firstBaselineMeasure?: letters (as text.create), placeholder?: bool (placeholder text instead, as text.create), justify?, leadingModel?, charAlign?, charAlignFromInterface? (as text.create)} turn a path into an area-type frame or a type-on-a-path baseline (the path's paint is dropped) → {id, bounds: {x, y, width, height} (as text.create), overflow?: [id] (the text doesn't fit; left out when it fits), warning?, warningDetails? (as text.create)}",
            has_doc,
            create_in_path
        ),
        cmd!(
            "type.fitHeadline",
            "Fit Headline",
            ["Type"],
            None,
            "{ids?|id?} track the first line of area type so it fills the frame width → {ids, tracking}",
            has_selected_area_type,
            fit_headline
        ),
        cmd!(
            "type.step",
            "Step Type",
            [],
            None,
            "{attribute: \"size\"|\"leading\"|\"tracking\"|\"kerning\"|\"baselineShift\", by?: steps (1; negative steps down), id?, start?: byte, end?: byte, ids?: [id…] (instead of id), typeSelection?: bool = false (as text.setFormat)} step type by the Preferences › Type increments (size and leading: typeSizeIncrement, pt; tracking and kerning: trackingIncrement, 1/1000 em; baseline shift: baselineShiftIncrement, pt), what the Type tool's Alt+arrows do (Cmd/Ctrl too: five steps; horizontal: ←/→ kerning at the caret or tracking of the selection, ↑/↓ leading, Shift+↑/↓ baseline shift; vertical: ↓/↑ with or without Shift kerning or tracking, ←/→ leading, Shift+→/← baseline shift; mixed selected text objects use the horizontal mapping). The range of `id`, else the type objects in `ids`, else the text the Type tool has selected (at a caret: kerning steps the space after the character before it, or at the start of a line (of the text, a paragraph, or after a forced line break) the space before the character after it (kerningBefore, as text.setRangeStyle), and nothing at an empty line's start; leading its paragraph), else every selected type object. On area type with Dynamic Text (Block) on, a leading change sets the frame's line gap to the new leading less the size of the first character changed, within -1296..1296 pt, as text.setStyle → {ids}",
            has_doc,
            type_step
        ),
        cmd!(
            "type.size.increase",
            "Increase Font Size",
            [],
            Some("Cmd+Shift+."),
            "{by?: steps (1)} type.step {attribute: size}",
            has_selected_text,
            |s, p| type_step(s, &json!({"attribute": "size", "by": number_or(p, "by", 1.0, "type.size.increase")?}))
        ),
        cmd!(
            "type.size.decrease",
            "Decrease Font Size",
            [],
            Some("Cmd+Shift+,"),
            "{by?: steps (1)} type.step {attribute: size, by: -by}",
            has_selected_text,
            |s, p| type_step(s, &json!({"attribute": "size", "by": -number_or(p, "by", 1.0, "type.size.decrease")?}))
        ),
        cmd!(
            "type.size.increaseByFive",
            "Increase Font Size by Five Steps",
            [],
            Some("Cmd+Alt+Shift+."),
            "{} type.step {attribute: size, by: 5}: five times the Size/Leading increment (typeSizeIncrement)",
            has_selected_text,
            |s, _| type_step(s, &json!({"attribute": "size", "by": 5.0}))
        ),
        cmd!(
            "type.size.decreaseByFive",
            "Decrease Font Size by Five Steps",
            [],
            Some("Cmd+Alt+Shift+,"),
            "{} type.step {attribute: size, by: -5}: five times the Size/Leading increment (typeSizeIncrement)",
            has_selected_text,
            |s, _| type_step(s, &json!({"attribute": "size", "by": -5.0}))
        ),
        cmd!(
            "type.resetTracking",
            "Reset Tracking and Kerning",
            [],
            Some("Cmd+Alt+Q"),
            "{ids?: [id…]} set tracking to 0 and clear manual kerning (kerning and kerningBefore) without changing the automatic method in all the text of the type objects in `ids`, else in the text the Type tool has selected (at a caret: only the kerning there, as type.step steps it), else in every selected type object, as one undo step → {ids}",
            has_selected_text,
            reset_tracking
        ),
        cmd!(
            "type.resetHorizontalScale",
            "Reset Horizontal Scale",
            [],
            Some("Cmd+Shift+X"),
            "{ids?: [id…]} set the horizontal scale to 100% (as the Character panel shows it, the object's own transform included) in all the text of the type objects in `ids`, else in the text the Type tool has selected (nothing at a caret), else in every selected type object, as one undo step → {ids}",
            has_selected_text,
            reset_horizontal_scale
        ),
        cmd!(
            "text.discardEmpty",
            "Discard Empty Type",
            [],
            None,
            "{id} remove text object `id` if it has no characters (what the Type tool does with point type it placed when editing ends). When nothing but that text changed since the step that created it, discard its creation and later undo steps and clear redo → {removed}",
            has_doc,
            discard_empty
        ),
    ]
}

pub(crate) fn text_mut(d: &mut vectorcraft_doc::Document, id: NodeId) -> Option<&mut TextObject> {
    match d.node_mut(id).map(|n| &mut n.kind) {
        Some(NodeKind::Text(t)) => Some(t),
        _ => None,
    }
}

pub(crate) fn text_ref(s: &Session, id: NodeId) -> Result<TextObject> {
    match s.doc()?.doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Ok((**t).clone()),
        Some(_) => Err(EngineError::Other(format!("node {} is not text", id.0))),
        None => Err(EngineError::NoNode(id)),
    }
}

/// Replace a type object's whole content: the new text takes the replaced text's
/// style and paragraph styles follow, exactly as `text.editRange` over the full
/// range does. Dataset apply and friends share this so Variables edits behave
/// like Type tool edits.
pub(crate) fn set_plain_text(d: &mut vectorcraft_doc::Document, id: NodeId, text: &str) -> Result<()> {
    let len = match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => edit::runs_len(&t.runs),
        Some(_) => return Err(EngineError::Other(format!("node {} is not text", id.0))),
        None => return Err(EngineError::NoNode(id)),
    };
    let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
    t.splice_paras(0, len, text);
    edit::replace_range(&mut t.runs, 0, len, text);
    refresh_bounds(t);
    Ok(())
}

/// Replace the whole story of the type object `id` as [`set_plain_text`] replaces one type
/// object's content: for a frame of threaded text, every frame's text. The new text goes into the
/// thread's first frame and the other frames are emptied; the edit's reflow then pours it through
/// them. → the story's last frame, which holds any text that does not fit.
pub(crate) fn set_story_text(d: &mut vectorcraft_doc::Document, id: NodeId, text: &str) -> Result<NodeId> {
    let story = d.story_of(id);
    let (Some((&first, rest)), Some(&last)) = (story.split_first(), story.last()) else {
        return Err(EngineError::NoNode(id));
    };
    if rest.is_empty() {
        set_plain_text(d, id, text)?;
        return Ok(id);
    }
    let frames: Vec<TextObject> = story
        .iter()
        .filter_map(|f| match d.node(*f).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => Some((**t).clone()),
            _ => None,
        })
        .collect();
    let refs: Vec<&TextObject> = frames.iter().collect();
    // The first frame takes the whole story first, so the replace keeps the story's first style
    // and paragraph styles follow as for one type object.
    let t = text_mut(d, first).ok_or(EngineError::NoNode(first))?;
    if let Some(fonts) = same_story_fonts(&frames, text) {
        t.file_fonts = Some(fonts);
    }
    t.runs = vectorcraft_text::thread::story_placed(&refs, t.xf);
    t.set_paragraph_styles(vectorcraft_text::thread::story_paras(&refs, &[]));
    set_plain_text(d, first, text)?;
    // An emptied frame's paragraph takes the new text's last paragraph style, so it does not
    // restyle that paragraph when the story is joined again.
    let tail = match d.node(first).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => t.paragraph_styles().last().cloned().unwrap_or_default(),
        _ => Default::default(),
    };
    for f in rest {
        let t = text_mut(d, *f).ok_or(EngineError::NoNode(*f))?;
        t.runs.clear();
        t.set_paragraph_styles(vec![tail.clone()]);
        refresh_bounds(t);
    }
    Ok(last)
}

/// The fonts a file carries for the story of `frames`, for one frame to hold it whole, when `text` is
/// the text the story has and every frame with text is drawn in the same ones.
fn same_story_fonts(frames: &[TextObject], text: &str) -> Option<Box<FileFonts>> {
    let mut filled = frames.iter().filter(|t| t.runs.iter().any(|r| !r.text.is_empty()));
    let first = filled.next()?;
    let fonts = first.file_fonts_in_use();
    if fonts.is_empty() || !filled.all(|t| t.file_fonts_in_use() == fonts) {
        return None;
    }
    let story: String = frames.iter().flat_map(|t| &t.runs).map(|r| r.text.as_str()).collect();
    if story != text {
        return None;
    }
    let mut kept = first.file_fonts.clone()?;
    kept.text = text_hash([text]);
    Some(kept)
}

/// The byte offset that `k` holds, read with [`index`].
fn byte_param(p: &Value, k: &str) -> Option<usize> {
    p.get(k).and_then(Value::as_u64).map(index)
}

/// The byte offset that `p` gives for `k`, or `default` when `p` leaves it out. Any
/// other value that is not a whole number of at least 0, such as `"2"`, `-1` or `1.5`, is an error.
fn offset_or(p: &Value, k: &str, default: usize, cmd: &str) -> Result<usize> {
    Ok(offset_given(p, k, cmd)?.unwrap_or(default))
}

/// The byte offset that `p` gives for `k`, or `None` when `p` leaves it out. Any
/// other value that is not a whole number of at least 0, such as `"2"`, `-1` or `1.5`, is an error.
pub(crate) fn offset_given(p: &Value, k: &str, cmd: &str) -> Result<Option<usize>> {
    match crate::cmd::given(p, k) {
        None => Ok(None),
        Some(_) => Ok(Some(index(whole_or(p, k, 0, cmd)?))),
    }
}

/// The bytes `start..end` of `p` in text of `len` bytes, clamped and ordered (without them, all of
/// it). A `start` or `end` that is not a whole number of at least 0, such as `"2"`, `-1`
/// or `1.5`, is an error.
fn range_of(p: &Value, len: usize, cmd: &str) -> Result<(usize, usize)> {
    let a = offset_or(p, "start", 0, cmd)?.min(len);
    let b = offset_or(p, "end", len, cmd)?.min(len);
    Ok((a.min(b), a.max(b)))
}

pub(crate) fn edit_range(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.editRange";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let t = text_ref(s, id)?;
    let len = edit::runs_len(&t.runs);
    let (a, b) = range_of(p, len, C)?;
    let plain = t.plain_text();
    let (a, b) = (edit::floor_char(&plain, a), edit::floor_char(&plain, b));
    let styled: Option<Vec<TextRun>> = match crate::cmd::given(p, "runs") {
        None => None,
        Some(v) => {
            for run in v.as_array().into_iter().flatten() {
                // The reader also takes a run or a style as an array of its values, which has no keys to check.
                if !run.is_object() || run.get("style").is_some_and(|s| !s.is_object()) {
                    return Err(bad(C, "bad `runs`: each run must be an object {text, style}, with `style` an object"));
                }
                if let Some(style) = run.get("style").and_then(Value::as_object) {
                    CharStyle::check_whole_numbers(style).map_err(|e| bad(C, format!("bad `runs`: {e}")))?;
                }
            }
            Some(serde_json::from_value(v.clone()).map_err(|e| bad(C, format!("bad `runs`: {e}")))?)
        }
    };
    let insert = text_param(p, "insert", C)?.unwrap_or("").to_string();
    let clear = clear_param(s, p, id, C)?;
    let paras: Option<Vec<ParaStyle>> = match p.get("paras") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| bad(C, format!("bad `paras`: {e}")))?),
    };
    let ruby: Option<Vec<RubySpan>> = match p.get("ruby") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| bad(C, format!("bad `ruby`: {e}")))?),
    };
    if let Some(given) = paras.as_ref().map(Vec::len) {
        let breaks = |s: &str| s.bytes().filter(|&b| b == b'\n').count();
        let paragraphs = 1 + styled.as_ref().map_or_else(|| breaks(&insert), |r| r.iter().map(|r| breaks(&r.text)).sum());
        if given != paragraphs {
            return Err(bad(C, format!("`paras` must have one entry for each paragraph the inserted text is in ({paragraphs}), not {given}")));
        }
    }
    let caret = s.edit("Typing", |d, _| {
        clear_text(d, &clear)?;
        let type_styles = TypeStyles::of(d);
        let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
        let new = edit::Replacement { insert: &insert, runs: styled.as_deref(), paras, ruby };
        let caret = edit::replace_styled(t, a, b, new, &type_styles);
        refresh_bounds(t);
        Ok(caret)
    })?;
    Ok(json!({"id": id.0, "caret": caret}))
}

/// Remove the whole text of each type object of `clear`.
fn clear_text(d: &mut vectorcraft_doc::Document, clear: &[NodeId]) -> Result<()> {
    for other in clear {
        let t = text_mut(d, *other).ok_or(EngineError::NoNode(*other))?;
        let len = edit::runs_len(&t.runs);
        t.splice_paras(0, len, "");
        edit::replace_range(&mut t.runs, 0, len, "");
        t.ruby_after_replace(0, len, 0);
        refresh_bounds(t);
    }
    Ok(())
}

/// Whether a frame of the story `id` belongs to differs between the documents, once the story's text
/// has flowed again. The cached measurements of the text are not compared.
fn story_differs(before: &vectorcraft_doc::Document, after: &vectorcraft_doc::Document, id: NodeId) -> bool {
    let stored = |d: &vectorcraft_doc::Document, f: NodeId| match d.node(f).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => {
            let mut t = (**t).clone();
            (t.cached_bounds, t.cached_ink) = (None, None);
            t.cached_baselines.clear();
            Some(t)
        }
        _ => None,
    };
    after.story_of(id).into_iter().any(|f| stored(before, f) != stored(after, f))
}

/// The characters the clipboard holds on their way into a type object ([`type_paste`]).
pub(crate) struct TypePaste {
    id: NodeId,
    /// The bytes of the object's text they replace.
    range: std::ops::Range<usize>,
    /// The other type objects whose text goes with it.
    clear: Vec<NodeId>,
    /// The object's first paragraph starts in an earlier frame of its story, once `clear`'s text is out.
    first_continues: bool,
    /// The object's last paragraph goes on in a later frame of its story, once `clear`'s text is out.
    continues: bool,
    /// For each pasted paragraph, whether it joins text of the paragraph it is pasted into.
    joined: Vec<bool>,
    copied: std::sync::Arc<vectorcraft_doc::TypeFragment>,
    /// The characters as an object, with the resources they use there.
    pub clip: super::clipboard::Clipboard,
}

/// What `text.paste {id, start, end, clear?}` with the params `p` pastes, and where, for command
/// `cmd`. An error when the clipboard holds no characters copied from type.
pub(crate) fn type_paste(s: &Session, p: &Value, cmd: &str) -> Result<TypePaste> {
    let id = object_param(p, "id", cmd)?.ok_or_else(|| bad(cmd, "missing `id`"))?;
    let mut t = text_ref(s, id)?;
    let (a, b) = range_of(p, edit::runs_len(&t.runs), cmd)?;
    let plain = t.plain_text();
    let (a, b) = (edit::floor_char(&plain, a), edit::floor_char(&plain, b));
    let clear = clear_param(s, p, id, cmd)?;
    let copied = s.clipboard.type_range.clone().ok_or_else(|| bad(cmd, "the clipboard holds no characters copied from type"))?;
    let st = s.doc()?;
    // The first paragraph starts in an earlier frame of the story, and the last one goes on in a
    // later frame, unless `clear` takes the text of those frames out.
    let (first_continues, continues) = {
        let story = st.doc.story_of(id);
        let text = |f: &NodeId| super::threads::text_of(&st.doc, *f);
        let stays = |f: &&NodeId| !clear.contains(f);
        let (earlier, later) = story.split_at(story.iter().position(|f| *f == id).unwrap_or(story.len()));
        let later = later.get(1..).unwrap_or_default();
        let first = if earlier.iter().all(|f| stays(&f)) {
            t.first_para_continues
        } else {
            let texts: Vec<&TextObject> = earlier.iter().filter(stays).filter_map(text).chain([&t]).collect();
            vectorcraft_text::thread::continued(&texts).last() == Some(&true)
        };
        (first, vectorcraft_text::thread::joins_later(later.iter().filter(stays).filter_map(text)))
    };
    t.set_first_para_continues(first_continues);
    let joined = edit::joined_paragraphs(&t, a, b, &copied.text(), continues);
    let clip = s.clipboard.for_type(&copied, &joined);
    Ok(TypePaste { id, range: a..b, clear, first_continues, continues, joined, copied, clip })
}

/// `text.paste`: the characters the clipboard holds, in place of a range of a type object's text,
/// with the resources they use. A paste that leaves the document as it is makes no undo step.
fn paste_type(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.paste";
    let choices = super::clipboard::resources::SwatchChoices::parse(C, p)?;
    let profile = super::colormgmt::PasteProfile::param(p, C)?;
    let TypePaste { id, range, clear, first_continues, continues, joined, copied, clip } = type_paste(s, p, C)?;
    let (a, b) = (range.start, range.end);
    let st = s.doc()?;
    clip.check_paste_masks(st, 1)?;
    let same_doc = s.clipboard.source_doc == Some(st.uid);
    // Colors from another document take its profiles and color mode, as `edit.paste`'s do.
    let (converted, report) = super::colormgmt::paste_profiles(&clip, &st.doc, profile, true, same_doc);
    let clip = converted.unwrap_or(clip);
    let added = std::cell::Cell::new(false);
    let (caret, imported) = s.edit_validated(
        "Paste",
        |d, _| {
            let (mut f, imported) = clip.type_into(d, &choices, same_doc)?;
            // Without one entry for each paragraph, the text takes the attributes where it goes.
            if copied.paras.len() != joined.len() {
                f.paras.clear();
            }
            // The type is measured in the document's composite fonts, those that came with it
            // included, which are registered once the paste is done.
            let _fonts = (!d.composite_fonts.is_empty()).then(|| FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
            clear_text(d, &clear)?;
            let type_styles = TypeStyles::of(d);
            let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
            t.set_first_para_continues(first_continues);
            let f = t.fragment_from_document_at(f, if a == b { a.saturating_sub(1) } else { a });
            let around = edit::ParagraphEdit::of(t, a, b);
            let caret = edit::paste_range(t, a, b, &f, continues);
            around.follow(t, caret, f.runs.is_empty(), &type_styles);
            added.set(imported.added > 0);
            refresh_bounds(t);
            Ok((caret, imported))
        },
        |stage| {
            if let crate::session::EditValidation::BeforeCommit { before, doc, commit, .. } = stage {
                *commit = added.get() || std::iter::once(&id).chain(&clear).any(|f| story_differs(before, doc, *f));
            }
            Ok(())
        },
    )?;
    let mut reply = json!({
        "id": id.0,
        "caret": caret,
        "added": imported.added,
        "merged": imported.merged,
        "renamed": imported.renamed,
        "warnings": imported.warnings,
    });
    super::edit::report_paste_profiles(&mut reply, report);
    Ok(reply)
}

/// The `clear` param of `text.editRange`: other type objects whose text the edit removes, each
/// once. An error when it is not a list of ids of type objects other than `id`.
pub(crate) fn clear_param(s: &Session, p: &Value, id: NodeId, c: &str) -> Result<Vec<NodeId>> {
    let ids = match crate::cmd::given(p, "clear") {
        None => return Ok(vec![]),
        Some(Value::Array(ids)) => ids,
        Some(v) => return Err(bad(c, format!("`clear` must be a list of type object ids, not {v}"))),
    };
    let mut out = vec![];
    for v in ids {
        let other = v.as_u64().map(NodeId).ok_or_else(|| bad(c, format!("`clear` must be a list of type object ids, not {v}")))?;
        if other == id {
            return Err(bad(c, "`clear` must not list `id`"));
        }
        if !matches!(s.doc()?.doc.node(other).map(|n| &n.kind), Some(NodeKind::Text(_))) {
            return Err(bad(c, format!("`clear` must list type objects; {} is not one", other.0)));
        }
        if !out.contains(&other) {
            out.push(other);
        }
    }
    Ok(out)
}

fn start_list(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.startList";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let t = text_ref(s, id)?;
    let len = edit::runs_len(&t.runs);
    let at = offset_or(p, "at", len, C)?.min(len);
    let Some((start, list)) = t.typed_list_at(at) else {
        return Ok(json!({"id": id.0, "started": false, "caret": at}));
    };
    s.edit("Bullets and Numbering", |d, _| {
        let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
        t.splice_paras(start, at, "");
        edit::replace_range(&mut t.runs, start, at, "");
        t.ruby_after_replace(start, at, 0);
        let i = t.paragraphs_in(start, start).start;
        t.edit_paras(Some(i..i + 1), |para| {
            para.list = Some(list);
            para.add_list_indent();
        });
        refresh_bounds(t);
        Ok(())
    })?;
    Ok(json!({"id": id.0, "started": true, "caret": start}))
}

fn get_range(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "text.getRange")?.ok_or_else(|| bad("text.getRange", "missing `id`"))?;
    if switch_or(p, "story", false, "text.getRange")? {
        return get_story(s, p, id);
    }
    let t = text_ref(s, id)?;
    let len = edit::runs_len(&t.runs);
    let (a, b) = range_of(p, len, "text.getRange")?;
    let mut runs = edit::slice_runs(&t.runs, a, b);
    if switch_or(p, "effective", false, "text.getRange")? {
        runs = effective_runs(&t, runs)?;
    }
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    Ok(json!({"text": text, "runs": runs, "length": len}))
}

/// `runs` of `t` as `text.getRange {effective: true}` reports them: sizes, strokes, paint placement
/// and the raise of inline graphics at the size `t`'s transform draws them.
fn effective_runs(t: &TextObject, runs: Vec<TextRun>) -> Result<Vec<TextRun>> {
    let sizes: Option<Vec<CharStyle>> = runs.iter().map(|r| t.effective_char_style(&r.style)).collect();
    let sizes = sizes.ok_or_else(|| bad("text.getRange", "text transform is collapsed or unrepresentable"))?;
    let mut shown = t.fragment_to_document(TypeFragment { runs, ..Default::default() }).runs;
    // The fragment rounds the sizes. `text.setRangeStyle` divides a size by the scale, which gives the
    // stored one back more often from the product as it is.
    for (run, exact) in shown.iter_mut().zip(sizes) {
        let st = &mut run.style;
        (st.size, st.leading, st.h_scale) = (exact.size, exact.leading, exact.h_scale);
        (st.baseline_shift, st.warichu_gap) = (exact.baseline_shift, exact.warichu_gap);
        (st.tcy_up_down, st.tcy_left_right) = (exact.tcy_up_down, exact.tcy_left_right);
    }
    if !shown.iter().all(lengths_finite) {
        return Err(bad("text.getRange", "a stroke, dash, gradient or pattern length is too large at the size it is drawn at"));
    }
    Ok(shown)
}

/// Whether the lengths and placements of `run`'s strokes, paints and inline graphic are finite:
/// JSON has no other numbers.
fn lengths_finite(run: &TextRun) -> bool {
    let st = &run.style;
    st.stroke_width.is_finite()
        && st.stroke_dash.as_ref().is_none_or(|d| d.offset.is_finite() && d.pattern.iter().all(|v| v.is_finite()))
        && [&st.fill, &st.stroke].into_iter().all(super::gradient::paint_placement_finite)
        && run.inline.as_ref().is_none_or(|i| i.baseline_shift.is_finite())
}

/// `text.getRange {id, story: true}`: the whole text of the story `id` is a frame of, its thread's
/// frames in order (`id` alone when it is in no thread).
fn get_story(s: &mut Session, p: &Value, id: NodeId) -> Result<Value> {
    const C: &str = "text.getRange";
    if ["start", "end"].iter().any(|k| super::given(p, k).is_some()) {
        return Err(bad(C, "`story` takes the whole story: give no `start` or `end`"));
    }
    let effective = switch_or(p, "effective", false, C)?;
    let story = super::threads::story_of(&s.doc()?.doc, id);
    let frames = if story.is_empty() { vec![id] } else { story };
    let mut runs = vec![];
    for f in frames {
        let t = text_ref(s, f)?;
        let frame_runs = edit::slice_runs(&t.runs, 0, edit::runs_len(&t.runs));
        runs.extend(if effective { effective_runs(&t, frame_runs)? } else { frame_runs });
    }
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    let len = text.len();
    Ok(json!({"text": text, "runs": runs, "length": len}))
}

/// Keep `st`'s font style when its family has it, else take the family's closest one: a family
/// whose styles are numbered (W3, W6) has no Regular (#4128). A family that isn't installed keeps
/// the style as it is.
pub(crate) fn fit_font_style(st: &mut CharStyle) {
    let db = vectorcraft_text::FontDb::global();
    let styles = db.styles(&st.font_family);
    if !styles.is_empty()
        && !styles.iter().any(|s| s.eq_ignore_ascii_case(&st.font_style))
        && let Some(face) = db.face(&st.font_family, &st.font_style)
    {
        st.font_style = face.style.clone();
    }
}

/// Character attribute changes parsed from params (shared by range and whole-object styling).
#[derive(Clone, Default)]
pub(crate) struct CharChange {
    font: Option<String>,
    style: Option<String>,
    size: Option<f64>,
    leading: Option<Option<f64>>,
    tracking: Option<f64>,
    kerning: Option<Option<f64>>,
    /// The space before a character that starts a line by itself (`kerningBefore`).
    kerning_before: Option<f64>,
    optical_kerning: Option<bool>,
    baseline_shift: Option<f64>,
    h_scale: Option<f64>,
    v_scale: Option<f64>,
    rotation: Option<f64>,
    fill: Option<Paint>,
    stroke: Option<Paint>,
    /// Weight (`strokeWidth`), cap, join, miter limit and dashes of the character stroke.
    stroke_opts: StrokeChange,
    /// Document points per text-space point for a stroke edit.
    stroke_scale: Option<f64>,
    underline: Option<bool>,
    strikethrough: Option<bool>,
    all_caps: Option<bool>,
    features: Option<Vec<String>>,
    /// Features turned on or off on top of each character's own (`featureChanges`).
    feature_changes: Option<Vec<String>>,
    position: Option<vectorcraft_doc::CharPosition>,
    small_caps: Option<Option<f64>>,
    char_align: Option<vectorcraft_doc::CharAlign>,
    char_direction: Option<Option<vectorcraft_doc::ParaDirection>>,
    kashidas: Option<bool>,
    proportional_metrics: Option<bool>,
    tate_chu_yoko: Option<bool>,
    /// Tate-chu-yoko Settings › Up/Down and Left/Right, in points.
    tcy_up_down: Option<f64>,
    tcy_left_right: Option<f64>,
    warichu: Option<bool>,
    /// Warichu Settings › Lines, Line Gap (points), Scale (percent), Alignment and Line Breaking
    /// Options (characters before and after a break).
    warichu_lines: Option<u8>,
    warichu_gap: Option<f64>,
    warichu_scale: Option<f64>,
    warichu_align: Option<vectorcraft_doc::WarichuAlign>,
    warichu_chars_before: Option<u8>,
    warichu_chars_after: Option<u8>,
    /// Insert Aki Left and Right, in 1/1000 em.
    aki_left: Option<f64>,
    aki_right: Option<f64>,
    /// Tsume, in percent.
    tsume: Option<f64>,
    /// Adjust Horizontal and Vertical Diacritic Position, in 1/1000 em.
    diacritic_horizontal: Option<f64>,
    diacritic_vertical: Option<f64>,
    standard_vertical_roman: Option<bool>,
    no_break: Option<bool>,
    digits: Option<vectorcraft_doc::Digits>,
    glyph_form: Option<vectorcraft_doc::GlyphForm>,
    /// The language to set: a tag, or `None` for the default.
    language: Option<Option<String>>,
    font_axes: Option<AxisChange>,
    font_height_reference: Option<vectorcraft_doc::FontHeightReference>,
    /// Take away the glyph choice ([`CharStyle::glyph_alternate`]) of the characters (`glyphAlternate: null`).
    clear_glyph_alternate: bool,
}

/// `charDirection: "default"|"leftToRight"|"rightToLeft"` → the Character Direction to set (`None`
/// inside: Default).
pub(crate) fn char_direction_param(p: &Value, cmd: &str) -> Result<Option<Option<vectorcraft_doc::ParaDirection>>> {
    use vectorcraft_doc::ParaDirection;
    let Some(v) = crate::cmd::given(p, "charDirection") else { return Ok(None) };
    Ok(Some(match v.as_str() {
        Some("default") => None,
        Some("leftToRight") => Some(ParaDirection::LeftToRight),
        Some("rightToLeft") => Some(ParaDirection::RightToLeft),
        _ => return Err(bad(cmd, "`charDirection` must be \"default\", \"leftToRight\" or \"rightToLeft\"")),
    }))
}

/// `tcyUpDown` or `tcyLeftRight` (Tate-chu-yoko Settings): a number of points from -1296 to 1296.
/// Any other value is an error.
pub(crate) fn tcy_offset_param(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    let v = v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
    let (lo, hi) = (-1296.0, 1296.0);
    if (lo..=hi).contains(&v) { Ok(Some(v)) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// `warichuLines` (Warichu Settings › Lines): a whole number within
/// [`vectorcraft_doc::text::WARICHU_LINES`]. Any other value is an error.
pub(crate) fn warichu_lines_param(p: &Value, cmd: &str) -> Result<Option<u8>> {
    whole_param(p, "warichuLines", vectorcraft_doc::text::WARICHU_LINES, cmd)
}

/// `warichuCharsBefore` or `warichuCharsAfter` (Warichu Settings › Line Breaking Options): a whole
/// number within [`vectorcraft_doc::text::WARICHU_BREAK_CHARS`]. Any other value is an error.
pub(crate) fn warichu_break_param(p: &Value, key: &str, cmd: &str) -> Result<Option<u8>> {
    whole_param(p, key, vectorcraft_doc::text::WARICHU_BREAK_CHARS, cmd)
}

/// `key`: a whole number within `range`. Any other value is an error naming the key and the range.
fn whole_param(p: &Value, key: &str, range: std::ops::RangeInclusive<u8>, cmd: &str) -> Result<Option<u8>> {
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    let error = || bad(cmd, format!("`{key}` must be a whole number from {} to {}", range.start(), range.end()));
    // A whole number may be written 3 or 3.0.
    let n = v.as_f64().and_then(|v| range.clone().find(|n| f64::from(*n) == v)).ok_or_else(error)?;
    Ok(Some(n))
}

/// `warichuGap` (Warichu Settings › Line Gap, points from 0 to
/// [`vectorcraft_doc::text::MAX_WARICHU_GAP`]) or `warichuScale` (Warichu Settings › Scale, percent
/// within [`vectorcraft_doc::text::WARICHU_SCALE`]). Any other value is an error.
pub(crate) fn warichu_number_param(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    let v = v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
    let (lo, hi) = match key {
        "warichuScale" => (*vectorcraft_doc::text::WARICHU_SCALE.start(), *vectorcraft_doc::text::WARICHU_SCALE.end()),
        _ => (0.0, vectorcraft_doc::text::MAX_WARICHU_GAP),
    };
    if (lo..=hi).contains(&v) { Ok(Some(v)) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// `warichuAlign: "auto"|"left"|"center"|"right"|"justifyLeft"|"justifyCenter"|"justifyRight"|"justifyAll"`
/// ([`vectorcraft_doc::WarichuAlign::id`]) → the Warichu Settings Alignment.
pub(crate) fn warichu_align_param(p: &Value, cmd: &str) -> Result<Option<vectorcraft_doc::WarichuAlign>> {
    use vectorcraft_doc::WarichuAlign;
    let Some(v) = crate::cmd::given(p, "warichuAlign") else { return Ok(None) };
    let Some(a) = v.as_str().and_then(WarichuAlign::from_id) else {
        let ids: Vec<String> = WarichuAlign::ALL.iter().map(|a| format!("\"{}\"", a.id())).collect();
        return Err(bad(cmd, format!("`warichuAlign` must be one of {}", ids.join(", "))));
    };
    Ok(Some(a))
}

/// `akiLeft` or `akiRight` (Insert Aki Left and Right): a number of thousandths of an em from 0 to
/// [`vectorcraft_doc::text::MAX_AKI`]. Any other value is an error.
pub(crate) fn aki_param(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    let v = v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
    let (lo, hi) = (0.0, vectorcraft_doc::text::MAX_AKI);
    if (lo..=hi).contains(&v) { Ok(Some(v)) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// `diacriticHorizontal` or `diacriticVertical` (Adjust Horizontal and Vertical Diacritic
/// Position): a number of thousandths of an em within
/// [`vectorcraft_doc::text::MAX_DIACRITIC_POSITION`] either way. Any other value is an error.
pub(crate) fn diacritic_param(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    let v = v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
    let (lo, hi) = (-vectorcraft_doc::text::MAX_DIACRITIC_POSITION, vectorcraft_doc::text::MAX_DIACRITIC_POSITION);
    if (lo..=hi).contains(&v) { Ok(Some(v)) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// `tsume` (Tsume): a percentage from 0 to [`vectorcraft_doc::text::MAX_TSUME`]. Any other value is
/// an error.
pub(crate) fn tsume_param(p: &Value, cmd: &str) -> Result<Option<f64>> {
    let key = "tsume";
    let Some(v) = crate::cmd::given(p, key) else { return Ok(None) };
    let v = v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
    let (lo, hi) = (0.0, vectorcraft_doc::text::MAX_TSUME);
    if (lo..=hi).contains(&v) { Ok(Some(v)) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// `digits: "default"|"arabic"|"hindi"|"farsi"|"devanagari"|…` ([`Digits::id`]) → the numeral
/// system the digits are drawn in.
///
/// [`Digits::id`]: vectorcraft_doc::Digits::id
pub(crate) fn digits_param(p: &Value, cmd: &str) -> Result<Option<vectorcraft_doc::Digits>> {
    use vectorcraft_doc::Digits;
    let Some(v) = crate::cmd::given(p, "digits") else { return Ok(None) };
    let Some(d) = v.as_str().and_then(Digits::from_id) else {
        let ids: Vec<String> = Digits::ALL.iter().map(|d| format!("\"{}\"", d.id())).collect();
        return Err(bad(cmd, format!("`digits` must be one of {}", ids.join(", "))));
    };
    Ok(Some(d))
}

/// `glyphForm: "traditional"|"expert"|"jis04"|…|"default"` ([`GlyphForm::id`]) → the East Asian
/// glyph form the characters are drawn in.
///
/// [`GlyphForm::id`]: vectorcraft_doc::GlyphForm::id
pub(crate) fn glyph_form_param(p: &Value, cmd: &str) -> Result<Option<vectorcraft_doc::GlyphForm>> {
    use vectorcraft_doc::GlyphForm;
    let Some(v) = crate::cmd::given(p, "glyphForm") else { return Ok(None) };
    let Some(f) = v.as_str().and_then(GlyphForm::from_id) else {
        let ids: Vec<String> = GlyphForm::ALL.iter().map(|f| format!("\"{}\"", f.id())).collect();
        return Err(bad(cmd, format!("`glyphForm` must be one of {}", ids.join(", "))));
    };
    Ok(Some(f))
}

/// `language: name|tag` (one of Document Setup's languages, case-insensitive) → the language to
/// set ([`vectorcraft_doc::CharStyle::language`]: `None` inside for the default).
pub(crate) fn language_param(p: &Value, cmd: &str) -> Result<Option<Option<String>>> {
    let Some(v) = crate::cmd::given(p, "language") else { return Ok(None) };
    let l = v.as_str().ok_or_else(|| bad(cmd, "`language` must be a language name or tag, such as \"Turkish\" or \"tr\""))?;
    let tag = vectorcraft_doc::setup::char_language(l).map_err(|e| bad(cmd, e))?;
    Ok(Some(tag.map(str::to_string)))
}

/// Variable Font settings to change: by axis tag, a value in the axis's units, or `None` to go
/// back to the style's own setting of that axis.
pub(crate) type AxisChange = std::collections::BTreeMap<String, Option<f64>>;

/// `fontAxes: {"wght": 650, "wdth": null, …}` → the Variable Font settings to change. A tag is four
/// printable ASCII characters (`wght`); a value is a number, or null.
pub(crate) fn font_axes_param(p: &Value, cmd: &str) -> Result<Option<AxisChange>> {
    let Some(v) = crate::cmd::given(p, "fontAxes") else { return Ok(None) };
    let obj = v.as_object().ok_or_else(|| bad(cmd, "`fontAxes` must be an object of axis tags and values, such as {\"wght\": 650}"))?;
    let mut out = AxisChange::new();
    for (tag, value) in obj {
        if tag.len() != 4 || !tag.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            return Err(bad(cmd, format!("`{tag}` is not an axis tag: a tag is four characters, such as \"wght\"")));
        }
        let value = match value {
            Value::Null => None,
            v => Some(v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("the value of axis `{tag}` must be a number or null")))?),
        };
        out.insert(tag.clone(), value);
    }
    Ok(Some(out))
}

/// Change the Variable Font settings of `st` by `change`. With its font available, a value is
/// clamped to its axis's range, a tag its font has no axis for is left out, and a value equal to
/// the style's own setting is removed; with the font missing, the values are kept as given.
pub(crate) fn change_font_axes(st: &mut CharStyle, change: &AxisChange) {
    let db = vectorcraft_text::FontDb::global();
    let face = match db.resolve(&st.font_family, &st.font_style) {
        Some((f, m)) if m != vectorcraft_text::FontMatch::Missing => {
            Some(db.face_version(&st.font_family, &st.font_style, st.font_version.as_deref()).unwrap_or(f))
        }
        _ => None,
    };
    let axes = face.as_ref().map(|f| f.axes()).unwrap_or_default();
    for (tag, value) in change {
        let Some(v) = value else {
            st.font_axes.remove(tag);
            continue;
        };
        let Some(face) = &face else {
            st.font_axes.insert(tag.clone(), *v);
            continue;
        };
        let Some(axis) = axes.iter().find(|a| a.tag.as_slice() == tag.as_bytes()) else { continue };
        let v = v.clamp(f64::from(axis.min.min(axis.max)), f64::from(axis.max.max(axis.min)));
        if face.axis_value(axis.tag).is_some_and(|own| f64::from(own) == v) {
            st.font_axes.remove(tag);
        } else {
            st.font_axes.insert(tag.clone(), v);
        }
    }
}

/// `features: ["dlig", "-liga", "salt=2", …]` → the canonical tag list (differences from the
/// defaults; `salt=1` is written `salt`, `salt=0` and `-salt` leave it out).
pub(crate) fn features_param(p: &Value, cmd: &str) -> Result<Option<Vec<String>>> {
    let Some(v) = crate::cmd::given(p, "features") else { return Ok(None) };
    let not_tags = || bad(cmd, "features must be a list of tags");
    let tags: Vec<&str> = v.as_array().ok_or_else(not_tags)?.iter().map(|t| t.as_str().ok_or_else(not_tags)).collect::<Result<_>>()?;
    if let Some(t) = tags.iter().find(|t| !vectorcraft_text::OtFeatures::known_tag(t)) {
        return Err(bad(
            cmd,
            format!(
                "unknown OpenType feature `{t}` (liga, calt, dlig, smcp, frac, onum, tnum, ordn, swsh, ss01–ss20, salt, titl, pnum, lnum, sups, subs, numr, dnom, aalt, hkna, ital; prefix - to turn off; swsh, ss01–ss20, salt, titl, pnum, lnum, sups, subs, numr, dnom and aalt take an alternate's number as `tag=N` with N from 0 to {}, as `salt=2`)",
                vectorcraft_text::MAX_FEATURE_VALUE
            ),
        ));
    }
    Ok(Some(vectorcraft_text::OtFeatures::default().with_tags(tags).to_tags()))
}

/// The most entries a `featureChanges` list may have.
const MAX_FEATURE_CHANGES: usize = 256;

/// A feature tag without its `-` or `+` prefix and its `=N` value.
fn feature_name(tag: &str) -> &str {
    vectorcraft_text::OtFeatures::tag_name(tag)
}

/// `featureChanges: ["tnum", "-onum", …]` → the features to turn on (or, with `-`, off) on top of
/// each character's own, one change for each feature (the last one listed).
pub(crate) fn feature_changes_param(p: &Value, cmd: &str) -> Result<Option<Vec<String>>> {
    let Some(v) = crate::cmd::given(p, "featureChanges") else { return Ok(None) };
    let not_tags = || bad(cmd, "featureChanges must be a list of tags");
    let list = v.as_array().ok_or_else(not_tags)?;
    if list.len() > MAX_FEATURE_CHANGES {
        return Err(bad(cmd, format!("featureChanges lists at most {MAX_FEATURE_CHANGES} tags")));
    }
    let mut tags: Vec<String> = Vec::new();
    for t in list {
        let t = t.as_str().ok_or_else(not_tags)?;
        if !vectorcraft_text::OtFeatures::known_tag(t) || feature_name(t).starts_with(['-', '+']) {
            return Err(bad(cmd, format!("unknown OpenType feature `{t}` in featureChanges (the tags `features` takes)")));
        }
        tags.retain(|o| feature_name(o) != feature_name(t));
        tags.push(t.to_string());
    }
    Ok(Some(tags))
}

/// `features` with `changes` (a `featureChanges` list) made: the tags of the features `changes`
/// names are replaced by the ones that differ from the defaults, as `features` writes them, and
/// every other tag stays as it was. Standard ligatures turned on are written as `liga`, which keeps
/// them on in tracked type. The new tags go after the others. When the list would run past the
/// [`vectorcraft_text::MAX_STYLE_FEATURES`] entries that shaping reads, the other tags are first cut
/// to the ones shaping uses ([`vectorcraft_text::shaped_features`]).
pub(crate) fn change_features(features: &[String], changes: &[String]) -> Vec<String> {
    let named = |t: &String| changes.iter().any(|c| feature_name(c) == feature_name(t));
    let mut made = vectorcraft_text::OtFeatures::from_tags(changes.iter().map(String::as_str)).to_tags();
    if changes.iter().any(|c| c == "liga" || c == "+liga") {
        made.push("liga".into());
    }
    if features.iter().any(|tag| tag == vectorcraft_text::FILE_DISCRETIONARY_LIGATURE) && changes.iter().any(|tag| tag == "-dlig") {
        made.push("-dlig".into());
    }
    let mut kept: Vec<String> = features.iter().filter(|t| !named(t)).cloned().collect();
    if kept.len() + made.len() > vectorcraft_text::MAX_STYLE_FEATURES {
        kept = vectorcraft_text::shaped_features(features);
        kept.retain(|t| !named(t));
    }
    kept.extend(made);
    kept
}

/// `charAlign: "romanBaseline"|"emBoxTop"|"emBoxCenter"|"emBoxBottom"|"icfTop"|"icfBottom"` (Character Alignment).
pub(crate) fn char_align_param(p: &Value, cmd: &str) -> Result<Option<vectorcraft_doc::CharAlign>> {
    use vectorcraft_doc::CharAlign;
    let Some(v) = crate::cmd::given(p, "charAlign") else { return Ok(None) };
    Ok(Some(match v.as_str() {
        Some("romanBaseline") => CharAlign::RomanBaseline,
        Some("emBoxTop") => CharAlign::EmBoxTop,
        Some("emBoxCenter") => CharAlign::EmBoxCenter,
        Some("emBoxBottom") => CharAlign::EmBoxBottom,
        Some("icfTop") => CharAlign::IcfTop,
        Some("icfBottom") => CharAlign::IcfBottom,
        _ => {
            return Err(bad(
                cmd,
                "`charAlign` must be \"romanBaseline\", \"emBoxTop\", \"emBoxCenter\", \"emBoxBottom\", \"icfTop\" or \"icfBottom\"",
            ));
        }
    }))
}

/// `fontHeightReference: "emBox"|"capHeight"|"xHeight"|"icfBox"` (Character panel › Set Font Height
/// Reference): the height of the font that the font size measures.
pub(crate) fn font_height_reference_param(p: &Value, cmd: &str) -> Result<Option<vectorcraft_doc::FontHeightReference>> {
    use vectorcraft_doc::FontHeightReference;
    let Some(v) = crate::cmd::given(p, "fontHeightReference") else { return Ok(None) };
    Ok(Some(match v.as_str() {
        Some("emBox") => FontHeightReference::EmBox,
        Some("capHeight") => FontHeightReference::CapHeight,
        Some("xHeight") => FontHeightReference::XHeight,
        Some("icfBox") => FontHeightReference::IcfBox,
        _ => return Err(bad(cmd, "`fontHeightReference` must be \"emBox\", \"capHeight\", \"xHeight\" or \"icfBox\"")),
    }))
}

fn paint_param(p: &Value, k: &str, cmd: &str) -> Result<Option<Paint>> {
    match crate::cmd::given(p, k) {
        None => Ok(None),
        Some(Value::String(n)) if n.eq_ignore_ascii_case("none") => Ok(Some(Paint::None)),
        Some(v) => Ok(Some(Paint::solid(color_value(v).ok_or_else(|| bad(cmd, format!("bad {k} colour")))?))),
    }
}

/// The leading `p` gives: `None` when left out, `Some(None)` for "auto", or a number in
/// [`LEADINGS`](super::typecmd::LEADINGS). Any other value is an error.
fn leading_param(p: &Value, cmd: &str) -> Result<Option<Option<f64>>> {
    let key = "leading";
    match crate::cmd::given(p, key) {
        None => Ok(None),
        Some(Value::String(a)) if a.eq_ignore_ascii_case("auto") => Ok(Some(None)),
        Some(v) => {
            let leading = v.as_f64().ok_or_else(|| bad(cmd, format!("{key} must be a number or \"auto\"")))?;
            in_range(leading, key, super::typecmd::LEADINGS, cmd).map(|v| Some(Some(v)))
        }
    }
}

impl CharChange {
    /// `setup` gives the superscript, subscript and small caps proportions.
    pub(crate) fn parse(p: &Value, cmd: &str, setup: &vectorcraft_doc::DocSetup) -> Result<Self> {
        check_numbers(p, &["size", "rotation"], cmd)?;
        check_switches(
            p,
            &[
                "underline",
                "strikethrough",
                "allCaps",
                "proportionalMetrics",
                "tateChuYoko",
                "warichu",
                "standardVerticalRoman",
                "noBreak",
                "kashidas",
            ],
            cmd,
        )?;
        let num = |k: &str| p.get(k).and_then(Value::as_f64);
        let (position, small_caps) = super::docsetup::script_params(p, setup, cmd)?;
        let flag = |k: &str| p.get(k).and_then(Value::as_bool);
        let mut stroke_opts = match crate::cmd::given(p, "strokeOptions") {
            None => StrokeChange::default(),
            Some(o) if o.is_object() => StrokeChange::parse(o, cmd)?,
            Some(_) => return Err(bad(cmd, "strokeOptions must be an object of stroke.set options")),
        };
        if let Some(w) = super::typecmd::given_stroke_width(p, cmd)? {
            stroke_opts.weight = Some(w);
        }
        let c = Self {
            font: text_param(p, "font", cmd)?.map(str::to_string),
            style: text_param(p, "style", cmd)?.map(str::to_string),
            size: num("size").map(|v| super::typecmd::given_type_size(v, cmd)).transpose()?,
            leading: leading_param(p, cmd)?,
            tracking: param_in(p, "tracking", CHAR_SPACINGS, cmd)?,
            kerning: match crate::cmd::given(p, "kerning") {
                None => None,
                // Auto and Optical both clear manual pair values.
                Some(Value::String(v)) if v.eq_ignore_ascii_case("optical") || v.eq_ignore_ascii_case("auto") => Some(None),
                Some(v) => {
                    let v = v.as_f64().ok_or_else(|| bad(cmd, "kerning must be a number, \"auto\", or \"optical\""))?;
                    Some(Some(in_range(v, "kerning", CHAR_SPACINGS, cmd)?))
                }
            },
            kerning_before: param_in(p, "kerningBefore", CHAR_SPACINGS, cmd)?,
            optical_kerning: match p.get("kerning") {
                Some(Value::String(v)) if v.eq_ignore_ascii_case("optical") => Some(true),
                Some(Value::String(v)) if v.eq_ignore_ascii_case("auto") => Some(false),
                _ => None,
            },
            baseline_shift: param_in(p, "baselineShift", BASELINE_SHIFTS, cmd)?,
            h_scale: param_in(p, "hScale", CHAR_SCALES, cmd)?,
            v_scale: param_in(p, "vScale", CHAR_SCALES, cmd)?,
            rotation: num("rotation"),
            fill: paint_param(p, "fill", cmd)?,
            stroke: paint_param(p, "stroke", cmd)?,
            stroke_opts,
            stroke_scale: None,
            underline: flag("underline"),
            strikethrough: flag("strikethrough"),
            all_caps: flag("allCaps"),
            features: features_param(p, cmd)?,
            feature_changes: feature_changes_param(p, cmd)?,
            position,
            small_caps,
            char_align: char_align_param(p, cmd)?,
            char_direction: char_direction_param(p, cmd)?,
            kashidas: flag("kashidas"),
            proportional_metrics: flag("proportionalMetrics"),
            tate_chu_yoko: flag("tateChuYoko"),
            tcy_up_down: tcy_offset_param(p, "tcyUpDown", cmd)?,
            tcy_left_right: tcy_offset_param(p, "tcyLeftRight", cmd)?,
            warichu: flag("warichu"),
            warichu_lines: warichu_lines_param(p, cmd)?,
            warichu_gap: warichu_number_param(p, "warichuGap", cmd)?,
            warichu_scale: warichu_number_param(p, "warichuScale", cmd)?,
            warichu_align: warichu_align_param(p, cmd)?,
            warichu_chars_before: warichu_break_param(p, "warichuCharsBefore", cmd)?,
            warichu_chars_after: warichu_break_param(p, "warichuCharsAfter", cmd)?,
            aki_left: aki_param(p, "akiLeft", cmd)?,
            aki_right: aki_param(p, "akiRight", cmd)?,
            tsume: tsume_param(p, cmd)?,
            diacritic_horizontal: diacritic_param(p, "diacriticHorizontal", cmd)?,
            diacritic_vertical: diacritic_param(p, "diacriticVertical", cmd)?,
            standard_vertical_roman: flag("standardVerticalRoman"),
            no_break: flag("noBreak"),
            digits: digits_param(p, cmd)?,
            glyph_form: glyph_form_param(p, cmd)?,
            language: language_param(p, cmd)?,
            font_axes: font_axes_param(p, cmd)?,
            font_height_reference: font_height_reference_param(p, cmd)?,
            clear_glyph_alternate: match p.get("glyphAlternate") {
                None => false,
                Some(Value::Null) => true,
                Some(_) => {
                    return Err(bad(cmd, "`glyphAlternate` takes only null, which takes a glyph choice away (text.setGlyphAlternate makes one)"));
                }
            },
        };
        Ok(c)
    }

    /// The `fill` and `stroke` colors as the document stores them: an RGB color in a CMYK
    /// document becomes CMYK through the color settings ([`super::paint::new_color`]).
    fn store_colors(&mut self, s: &Session, p: &Value) {
        for paint in [&mut self.fill, &mut self.stroke].into_iter().flatten() {
            if let Paint::Solid { color, .. } = paint {
                *color = super::paint::new_color(s, p, *color);
            }
        }
    }

    /// Whether the change sets a font family or style.
    pub(super) fn sets_font(&self) -> bool {
        self.font.is_some() || self.style.is_some()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.font.is_none()
            && self.style.is_none()
            && self.size.is_none()
            && self.leading.is_none()
            && self.tracking.is_none()
            && self.kerning.is_none()
            && self.kerning_before.is_none()
            && self.optical_kerning.is_none()
            && self.baseline_shift.is_none()
            && self.h_scale.is_none()
            && self.v_scale.is_none()
            && self.rotation.is_none()
            && self.fill.is_none()
            && self.stroke.is_none()
            && self.stroke_opts.is_empty()
            && self.underline.is_none()
            && self.strikethrough.is_none()
            && self.all_caps.is_none()
            && self.features.is_none()
            && self.feature_changes.is_none()
            && self.position.is_none()
            && self.small_caps.is_none()
            && self.char_align.is_none()
            && self.char_direction.is_none()
            && self.kashidas.is_none()
            && self.proportional_metrics.is_none()
            && self.tate_chu_yoko.is_none()
            && self.tcy_up_down.is_none()
            && self.tcy_left_right.is_none()
            && self.warichu.is_none()
            && self.warichu_lines.is_none()
            && self.warichu_gap.is_none()
            && self.warichu_scale.is_none()
            && self.warichu_align.is_none()
            && self.warichu_chars_before.is_none()
            && self.warichu_chars_after.is_none()
            && self.aki_left.is_none()
            && self.aki_right.is_none()
            && self.tsume.is_none()
            && self.diacritic_horizontal.is_none()
            && self.diacritic_vertical.is_none()
            && self.standard_vertical_roman.is_none()
            && self.no_break.is_none()
            && self.digits.is_none()
            && self.glyph_form.is_none()
            && self.language.is_none()
            && self.font_axes.is_none()
            && self.font_height_reference.is_none()
            && !self.clear_glyph_alternate
    }

    pub(crate) fn localize(&mut self, t: &TextObject, cmd: &str) -> Result<()> {
        use super::typecmd::local_type_value;
        self.size = self.size.map(|v| local_type_value(t, v, (0.1, 1296.0), false, cmd)).transpose()?;
        self.leading = self.leading.map(|v| v.map(|v| local_type_value(t, v, (0.1, 5000.0), false, cmd)).transpose()).transpose()?;
        self.baseline_shift = self.baseline_shift.map(|v| local_type_value(t, v, (-1296.0, 1296.0), false, cmd)).transpose()?;
        self.tcy_up_down = self.tcy_up_down.map(|v| local_type_value(t, v, (-1296.0, 1296.0), false, cmd)).transpose()?;
        self.tcy_left_right = self.tcy_left_right.map(|v| local_type_value(t, v, (-1296.0, 1296.0), false, cmd)).transpose()?;
        self.warichu_gap = self.warichu_gap.map(|v| local_type_value(t, v, (0.0, vectorcraft_doc::text::MAX_WARICHU_GAP), false, cmd)).transpose()?;
        self.h_scale = self.h_scale.map(|v| local_type_value(t, v, (1.0, 10000.0), true, cmd)).transpose()?;
        self.stroke_scale = Some(self.stroke_opts.char_scale(t, cmd)?);
        Ok(())
    }

    /// What a graph keeps of this change to a label: all but the font when some of the label's
    /// characters kept theirs (`font_kept`).
    fn for_kept(&self, font_kept: bool) -> Self {
        let change = self.clone();
        if font_kept { Self { font: None, style: None, font_axes: None, ..change } } else { change }
    }

    /// The font family, style and Variable Font settings of [`Self::apply`].
    fn apply_font(&self, st: &mut CharStyle) {
        if let Some(f) = &self.font {
            st.font_family = f.clone();
            // Keep the style when the new family has it, else its closest match.
            if self.style.is_none() {
                fit_font_style(st);
            }
        }
        if let Some(v) = &self.style {
            st.font_style = v.clone();
        }
        // Another font: none of the old one's versions or Variable Font settings.
        if self.font.is_some() || self.style.is_some() {
            st.font_version = None;
            st.font_postscript = None;
            st.font_axes.clear();
        }
        if let Some(v) = &self.font_axes {
            change_font_axes(st, v);
        }
    }

    /// The character alignment, direction, diacritic positions and East Asian settings of
    /// [`Self::apply`].
    fn apply_cjk(&self, st: &mut CharStyle) {
        if let Some(v) = self.char_align {
            st.choose_char_align(v);
        }
        if let Some(v) = self.char_direction {
            st.char_direction = v;
        }
        if let Some(v) = self.kashidas {
            st.kashidas = v;
        }
        if let Some(v) = self.proportional_metrics {
            st.proportional_metrics = v;
        }
        if let Some(v) = self.tate_chu_yoko {
            st.tate_chu_yoko = v;
        }
        if let Some(v) = self.tcy_up_down {
            st.tcy_up_down = v;
        }
        if let Some(v) = self.tcy_left_right {
            st.tcy_left_right = v;
        }
        if let Some(v) = self.warichu {
            st.warichu = v;
        }
        if let Some(v) = self.warichu_lines {
            st.warichu_lines = v;
        }
        if let Some(v) = self.warichu_gap {
            st.warichu_gap = v;
        }
        if let Some(v) = self.warichu_scale {
            st.warichu_scale = v;
        }
        if let Some(v) = self.warichu_align {
            st.warichu_align = v;
        }
        if let Some(v) = self.warichu_chars_before {
            st.warichu_chars_before = v;
        }
        if let Some(v) = self.warichu_chars_after {
            st.warichu_chars_after = v;
        }
        if let Some(v) = self.aki_left {
            st.aki_left = v;
        }
        if let Some(v) = self.aki_right {
            st.aki_right = v;
        }
        if let Some(v) = self.tsume {
            st.tsume = v;
        }
        if let Some(v) = self.diacritic_horizontal {
            st.diacritic_horizontal = v;
        }
        if let Some(v) = self.diacritic_vertical {
            st.diacritic_vertical = v;
        }
        if let Some(v) = self.standard_vertical_roman {
            st.standard_vertical_roman = v;
        }
    }

    pub(crate) fn apply(&self, st: &mut CharStyle) {
        self.apply_font(st);
        if let Some(v) = self.size {
            st.size = v;
        }
        if let Some(v) = self.leading {
            st.leading = v;
        }
        if let Some(v) = self.tracking {
            st.tracking = v.clamp(-1000.0, 10000.0);
        }
        if let Some(v) = self.kerning {
            st.kerning = v.map(|k| k.clamp(-1000.0, 10000.0));
        }
        if let Some(v) = self.kerning_before {
            st.kerning_before = v.clamp(-1000.0, 10000.0);
        }
        if let Some(v) = self.optical_kerning {
            st.optical_kerning = v;
        }
        if let Some(v) = self.baseline_shift {
            st.baseline_shift = v;
        }
        if let Some(v) = self.h_scale {
            st.h_scale = v;
        }
        if let Some(v) = self.v_scale {
            st.v_scale = v.clamp(1.0, 10000.0);
        }
        if let Some(v) = self.rotation {
            st.rotation = (v + 180.0).rem_euclid(360.0) - 180.0;
        }
        if let Some(v) = &self.fill {
            st.fill = v.clone();
        }
        if let Some(v) = &self.stroke {
            if !v.is_none() {
                super::gradient::run_stroke_weight(st);
            }
            st.stroke = v.clone();
        }
        if !self.stroke_opts.is_empty() {
            self.stroke_opts.apply_char_scaled(st, self.stroke_scale.unwrap_or(1.0));
        }
        if let Some(v) = self.underline {
            st.underline = v;
        }
        if let Some(v) = self.strikethrough {
            st.strikethrough = v;
        }
        if let Some(v) = self.all_caps {
            st.all_caps = v;
        }
        if let Some(v) = &self.features {
            st.features = v.clone();
        }
        if let Some(v) = &self.feature_changes {
            st.features = change_features(&st.features, v);
        }
        if let Some(v) = self.position {
            st.position = v;
        }
        if let Some(v) = self.small_caps {
            st.small_caps = v;
        }
        self.apply_cjk(st);
        if let Some(v) = self.no_break {
            st.no_break = v;
        }
        if let Some(v) = self.digits {
            st.digits = v;
        }
        if let Some(v) = self.glyph_form {
            st.set_glyph_form(v);
        }
        if let Some(v) = self.font_height_reference {
            st.font_height_reference = v;
        }
        if let Some(v) = &self.language {
            st.choose_language(v.clone());
        }
        if self.clear_glyph_alternate {
            st.glyph_alternate = None;
        }
    }
}

/// Do `styles`, those of a cluster's characters, all shape and draw them as one run?
fn one_style<'a>(mut styles: impl Iterator<Item = &'a CharStyle>) -> bool {
    let first = styles.next();
    styles.all(|style| first.is_some_and(|first| std::ptr::eq(first, style) || first == style))
}

/// The letter that a mark changed from style `old` to `new` joins again once it has its old font
/// back, with the marks between the two. `earlier` gives the characters before the mark, the nearest
/// first, with their old and new styles. Empty when they have other styles or hold no letter.
fn letter_before_mark<'a>(earlier: impl Iterator<Item = (char, &'a CharStyle, &'a CharStyle)>, old: &CharStyle, new: &CharStyle) -> String {
    let mut restored = new.clone();
    restore_font(&mut restored, old);
    let mut joined = vec![];
    for (c, before, after) in earlier {
        if !std::ptr::eq(before, old) || *after != restored {
            return String::new();
        }
        joined.push(c);
        if !is_combining_mark(c) {
            return joined.into_iter().rev().collect();
        }
    }
    String::new()
}

/// The marks that follow a mark changed from style `old` to `new` in one run with it once it has its
/// old font back. `later` gives the characters after the mark with their old and new styles.
fn marks_after<'a>(later: impl Iterator<Item = (char, &'a CharStyle, &'a CharStyle)>, old: &CharStyle, new: &CharStyle) -> String {
    let mut restored = new.clone();
    restore_font(&mut restored, old);
    later.take_while(|(c, before, after)| is_combining_mark(*c) && std::ptr::eq(*before, old) && **after == restored).map(|(c, ..)| c).collect()
}

/// Restores the old font where it covers glyphs the new font lacks, including carried faces.
/// Keeps letters and their marks together where possible and returns the protected byte ranges.
pub(crate) fn protect_missing_glyphs(before: &TextObject, after: &mut TextObject) -> Vec<(usize, usize)> {
    type RunFont<'a> = (&'a CharStyle, Option<&'a FontFace>);
    fn chars<'a>(runs: &'a [TextRun], file: &'a [Option<std::sync::Arc<FontFace>>]) -> impl Iterator<Item = (usize, char, RunFont<'a>)> {
        runs.iter()
            .enumerate()
            .scan(0, move |at, (i, r)| {
                let start = *at;
                *at += r.text.len();
                let font = (&r.style, file.get(i).and_then(Option::as_deref));
                Some(r.text.char_indices().map(move |(i, c)| (start + i, c, font)))
            })
            .flatten()
    }
    let db = FontDb::global();
    let old_file = db.file_faces(before);
    let new_file = db.file_faces(after);
    let mut faces = std::collections::HashMap::new();
    let mirrored = vectorcraft_text::MirroredBytes::of(after);
    // Does the font draw all of `drawn`, characters of the cluster at byte `at`, which are `whole` in one run?
    let mut covers = |(st, carried): RunFont<'_>, first: char, at: usize, drawn: &str, whole: bool| {
        let draws = |face: &FontFace| face.undrawn_in_cluster(drawn, whole, mirrored.holds(at)).is_empty();
        if let Some(face) = carried {
            return Some(draws(face));
        }
        let part = st.file_font_id.is_none().then(|| db.composite_resolve(&st.font_family, first)).flatten();
        if let Some((face, _)) = part {
            return Some(draws(&face));
        }
        // Use one lookup per run style while the source and edited runs are borrowed.
        let face = faces.entry(std::ptr::from_ref(st)).or_insert_with(|| db.style_face(st));
        face.as_ref().map(|f| draws(f))
    };
    let runs = &mut after.runs;
    let text: Vec<_> = chars(&before.runs, &old_file).zip(chars(runs, &new_file)).map(|((at, c, old), (_, _, new))| (at, c, old, new)).collect();
    let mut rest = text.as_slice();
    fn key((st, carried): RunFont<'_>) -> (&str, &str, Option<u32>) {
        (&st.font_family, &st.font_style, carried.map(FontFace::id).or(st.file_font_id))
    }
    let same_face = |a: RunFont<'_>, b: RunFont<'_>| key(a) == key(b) && a.0.font_version == b.0.font_version;
    let same_font = |a: RunFont<'_>, b: RunFont<'_>| {
        same_face(a, b) && a.0.file_font_id == b.0.file_font_id && a.0.font_postscript == b.0.font_postscript && a.0.font_axes == b.0.font_axes
    };
    let is_composite = |(st, carried): RunFont<'_>| carried.is_none() && st.file_font_id.is_none() && db.composite_font(&st.font_family).is_some();
    let mut keep: Vec<(usize, usize, RunFont<'_>)> = vec![];
    for (len, capitals) in vectorcraft_text::drawn_clusters(runs) {
        let earlier = text.get(..text.len() - rest.len()).unwrap_or_default();
        let (cluster, after) = rest.split_at(len.min(rest.len()));
        rest = after;
        let Some(&(cluster_at, first, first_old, first_new)) = cluster.first() else { continue };
        if cluster.iter().all(|(_, c, old, new)| c.is_whitespace() || c.is_control() || same_face(*old, *new)) {
            continue;
        }
        // A mark changed on its own joins its letter again when its old font makes their styles
        // equal, and the letter then chooses the part of a composite font.
        let mut letter = String::new();
        if is_combining_mark(first) {
            letter = letter_before_mark(earlier.iter().rev().map(|(_, c, old, new)| (*c, old.0, new.0)), first_old.0, first_new.0);
        }
        let old_first = letter.chars().next().unwrap_or(first);
        // Both fonts are checked for the characters drawn after the change: the digit of the
        // numeral system, and the capitals in All Caps and Small Caps.
        let drawn = |piece: &[(usize, char, RunFont<'_>, RunFont<'_>)]| -> String {
            let typed: String = piece.iter().map(|(_, c, ..)| *c).collect();
            let digits = piece.first().map(|(.., new)| new.0.digits).unwrap_or_default();
            vectorcraft_text::cased_text(&typed, digits, capitals)
        };
        let old_whole = one_style(cluster.iter().map(|(_, _, old, _)| old.0));
        let new_whole = one_style(cluster.iter().map(|(.., new)| new.0));
        // A composite font can select a different part at the start of each run.
        let can_join = |first: RunFont<'_>, font: RunFont<'_>| std::ptr::eq(first.0, font.0) || (same_font(first, font) && !is_composite(font));
        // The new font can draw a letter and its marks with one glyph and lack the marks alone.
        let new_joins = cluster.iter().all(|(.., new)| can_join(first_new, *new));
        if new_joins && covers(first_new, first, cluster_at, &drawn(cluster), new_whole) == Some(true) {
            continue;
        }
        let keep_together = new_joins
            && cluster.iter().all(|(_, _, old, _)| can_join(first_old, *old))
            && covers(first_old, old_first, cluster_at, &drawn(cluster), old_whole) == Some(true);
        // The old font can draw the letter with its marks, those after the change included, and lack
        // the marks alone.
        let rejoins = !letter.is_empty() && old_whole && {
            let small = first_new.0.small_caps.is_some() && old_first.is_lowercase();
            let later = marks_after(rest.iter().map(|(_, c, old, new)| (*c, old.0, new.0)), first_old.0, first_new.0);
            let cased = |text: &str| vectorcraft_text::cased_text(text, first_new.0.digits, capitals || small);
            covers(first_old, old_first, cluster_at, &(cased(&letter) + &drawn(cluster) + &cased(&later)), true) == Some(true)
        };
        // Composite layout splits each run into graphemes independently.
        let (mut old_start, mut new_start) = ((first_old.0, old_first, cluster_at), (first_new.0, first));
        for piece in cluster.chunks(if keep_together { len.max(1) } else { 1 }) {
            let ([(at, c, old, new), ..], [.., (last_at, last, ..)]) = (piece, piece) else { continue };
            if !std::ptr::eq(old_start.0, old.0) {
                old_start = (old.0, *c, *at);
            }
            if !std::ptr::eq(new_start.0, new.0) {
                new_start = (new.0, *c);
            }
            let blank = piece.iter().all(|(_, c, ..)| c.is_whitespace() || c.is_control());
            let drawn = drawn(piece);
            if blank
                || covers(*new, new_start.1, *at, &drawn, new_whole) != Some(false)
                || !(rejoins || covers(*old, old_start.1, *at, &drawn, old_whole) == Some(true))
            {
                continue;
            }
            // A mark restored on its own to the old composite font can select a different part.
            if *at != old_start.2 && is_composite(*old) {
                continue;
            }
            let (at, end) = (*at, last_at + last.len_utf8());
            match keep.last_mut() {
                Some((_, e, st)) if *e == at && same_font(*st, *old) => *e = end,
                _ => keep.push((at, end, *old)),
            }
        }
    }
    let kept = keep.iter().map(|(a, b, _)| (*a, *b)).collect();
    for (a, b, (old, _)) in keep {
        edit::style_range(runs, a, b, |st| restore_font(st, old));
    }
    kept
}

/// Gives `st` the font of `old`, and keeps the rest of its style.
fn restore_font(st: &mut CharStyle, old: &CharStyle) {
    st.font_family.clone_from(&old.font_family);
    st.font_style.clone_from(&old.font_style);
    st.file_font_id = old.file_font_id;
    st.font_version.clone_from(&old.font_version);
    st.font_postscript.clone_from(&old.font_postscript);
    st.font_axes.clone_from(&old.font_axes);
}

/// The runs of `runs` from byte `a` to `b`, leaving out the ranges `kept` (in order) that Missing
/// Glyph Protection gave their earlier font: the characters a font command set its font on.
pub(crate) fn unprotected_runs(runs: &[TextRun], a: usize, b: usize, kept: &[(usize, usize)]) -> Vec<TextRun> {
    let mut out = vec![];
    let mut at = a;
    for &(k0, k1) in kept {
        if k1 <= at {
            continue;
        }
        if k0 >= b {
            break;
        }
        if k0 > at {
            out.extend(edit::slice_runs(runs, at, k0));
        }
        at = k1;
    }
    if at < b {
        out.extend(edit::slice_runs(runs, at, b));
    }
    out
}

/// The settings a `fill` or `stroke` of `text.setRangeStyle` given as a paint object takes.
const RUN_PAINT_KEYS: [&str; 5] = ["swatch", "tint", "gradient", "pattern", "patternMatrix"];

/// A `fill` or `stroke` of `text.setRangeStyle` given as a swatch, a gradient or a pattern.
struct RunPaint {
    paint: Paint,
    /// The params it was given with, by which [`super::gradient::place_run_paint`] places it.
    given: Value,
}

impl RunPaint {
    /// The paint object `p` gives for `key`, or `None` when it gives none: `key` left out, null, or
    /// a color.
    fn parse(s: &Session, p: &Value, key: &str, cmd: &str) -> Result<Option<Self>> {
        let Some(value @ Value::Object(o)) = crate::cmd::given(p, key) else { return Ok(None) };
        let named = super::paint::named_paint_count(value);
        if named == 0 {
            return Ok(None);
        }
        if named > 1 {
            return Err(bad(cmd, format!("{key}: give one of `swatch`, `gradient` and `pattern`")));
        }
        if let Some(k) = o.keys().find(|k| !RUN_PAINT_KEYS.contains(&k.as_str())) {
            return Err(bad(cmd, format!("{key}: unknown setting `{k}` (a paint takes {})", RUN_PAINT_KEYS.join(", "))));
        }
        let mut given = Value::Object(o.clone());
        if let Some(keep) = p.get("keepModel") {
            given["keepModel"] = keep.clone();
        }
        let by_swatch = super::paint::names_swatch(&given);
        if super::paint::tint_param(&given, cmd)?.is_some() && !by_swatch {
            return Err(bad(cmd, format!("{key}: `tint` goes with a global or spot `swatch`")));
        }
        let Some(paint) = super::paint::paint_from(s, &given)? else { return Ok(None) };
        // As `paint.setStroke`: a gradient swatch keeps its own dither.
        if key == "stroke" && !by_swatch && matches!(&paint, Paint::Gradient(g) if g.gradient.dither) {
            return Err(bad(cmd, "`dither` applies to gradient fills"));
        }
        Ok(Some(Self { paint, given }))
    }

    /// Whether characters painted with `now`, in the text space `xf` maps from, have this paint. The
    /// angle and place of a gradient count only when the params give them.
    fn matches(&self, now: &Paint, xf: Affine, bounds: craft_geom::Rect) -> bool {
        match (&self.paint, now) {
            (Paint::Gradient(given), Paint::Gradient(stored)) => {
                let placed = super::gradient::place_run_paint(&self.paint, &self.given, xf, bounds);
                let inline = self.given.get("gradient").filter(|_| !super::paint::names_swatch(&self.given));
                if inline
                    .is_some_and(|g| ["angle", "aspect", "start", "end", "focal", "focalOffset", "freeform"].into_iter().any(|k| g.get(k).is_some()))
                {
                    return placed == *now;
                }
                let Paint::Gradient(placed) = placed else { return false };
                placed.swatch == stored.swatch
                    && (placed.gradient == stored.gradient || (given.swatch.is_some() && given.gradient == stored.gradient))
                    && placed.contour() == stored.contour()
            }
            (Paint::Pattern { pattern, xf: to }, Paint::Pattern { pattern: stored_pattern, xf: stored }) => {
                self.placed_over(now, xf, craft_geom::Rect::ZERO) == *now
                    || (pattern == stored_pattern
                        && super::paint::names_pattern(&self.given)
                        && super::gradient::same_placement(xf, *stored, *to, xf * *stored))
            }
            _ => self.paint == *now,
        }
    }

    /// This paint as it replaces `now` on characters whose paint fits `bounds`, in the text space `xf`
    /// maps from. A pattern swatch keeps the placement of a pattern it replaces.
    fn placed_over(&self, now: &Paint, xf: Affine, bounds: craft_geom::Rect) -> Paint {
        let paint = super::paint::keep_pattern_xf(&self.paint, &self.given, Some(now));
        super::gradient::place_run_paint(&paint, &self.given, xf, bounds)
    }
}

/// The `fill` and `stroke` of `text.setRangeStyle` that are given as paint objects.
struct RunPaints {
    fill: Option<RunPaint>,
    stroke: Option<RunPaint>,
    keep_same: bool,
}

impl RunPaints {
    fn parse(s: &Session, p: &Value, keep_same: bool, cmd: &str) -> Result<Self> {
        Ok(Self { fill: RunPaint::parse(s, p, "fill", cmd)?, stroke: RunPaint::parse(s, p, "stroke", cmd)?, keep_same })
    }

    fn is_empty(&self) -> bool {
        self.fill.is_none() && self.stroke.is_none()
    }

    /// Returns an error if a document-space pattern or gradient cannot be placed in finite text coordinates.
    fn check_place(&self, t: &TextObject, cmd: &str) -> Result<()> {
        for (key, paint) in [("fill", &self.fill), ("stroke", &self.stroke)] {
            if let Some(f) = paint
                && !super::gradient::places_on_run(&f.paint, &f.given, t.xf)
            {
                return Err(bad(cmd, format!("{key}: the paint cannot be placed in the space of the type")));
            }
        }
        Ok(())
    }

    /// `p` without these paints, for [`CharChange::parse`], which reads colors.
    fn left_out_of<'a>(&self, p: &'a Value) -> std::borrow::Cow<'a, Value> {
        if self.is_empty() {
            return std::borrow::Cow::Borrowed(p);
        }
        let mut rest = p.clone();
        if let Some(o) = rest.as_object_mut() {
            for (key, paint) in [("fill", &self.fill), ("stroke", &self.stroke)] {
                if paint.is_some() {
                    o.remove(key);
                }
            }
        }
        std::borrow::Cow::Owned(rest)
    }

    /// Paints bytes `a..b` of `t`, whose layout is current, placing each paint in the text space of
    /// `t`. Characters without a stroke weight get 1 pt with a stroke, unless `weight_given`. With
    /// `keep_same`, characters that have a paint already keep it, and their stroke weight.
    fn apply(&self, t: &mut TextObject, a: usize, b: usize, weight_given: bool) {
        if self.is_empty() {
            return;
        }
        let (xf, bounds) = (t.xf, t.local_bounds());
        edit::restyle_range(&mut t.runs, a, b, |st| {
            if let Some(f) = &self.fill
                && !(self.keep_same && f.matches(&st.fill, xf, bounds))
            {
                st.fill = f.placed_over(&st.fill, xf, bounds);
            }
            if let Some(f) = &self.stroke {
                let around = vectorcraft_doc::appearance::stroke_paint_bounds(bounds, st.stroke_width);
                if !(self.keep_same && f.matches(&st.stroke, xf, around)) {
                    let width = if !f.paint.is_none() && !weight_given && st.stroke_width == 0.0 { 1.0 } else { st.stroke_width };
                    let around = vectorcraft_doc::appearance::stroke_paint_bounds(bounds, width);
                    st.stroke_width = width;
                    st.stroke = f.placed_over(&st.stroke, xf, around);
                }
            }
        });
        refresh_bounds(t);
    }

    /// Whether [`Self::apply`] leaves the fill and the stroke of every character of `t` as they are,
    /// because `keep_same` is set and they have these paints already.
    fn held_by(&self, t: &TextObject) -> [bool; 2] {
        if !self.keep_same || self.is_empty() {
            return [false; 2];
        }
        let (xf, bounds) = (t.xf, t.local_bounds());
        let around = |st: &CharStyle| vectorcraft_doc::appearance::stroke_paint_bounds(bounds, st.stroke_width);
        let all = |has: &dyn Fn(&CharStyle) -> bool| t.runs.iter().filter(|r| !r.text.is_empty()).all(|r| has(&r.style));
        [
            all(&|st| self.fill.as_ref().is_some_and(|f| f.matches(&st.fill, xf, bounds))),
            all(&|st| self.stroke.as_ref().is_some_and(|f| f.matches(&st.stroke, xf, around(st)))),
        ]
    }

    /// Keep `change` and these paints, which graph label `id` took on all of its text, for its kind of
    /// label. A graph keeps a paint without its place, and a paint the label held
    /// ([`Self::held_by`]) is left out. Returns whether what the graph keeps changed.
    fn keep_for_label(&self, d: &mut Document, id: NodeId, change: CharChange, [fill_held, stroke_held]: [bool; 2]) -> bool {
        let fill = self.fill.as_ref().filter(|_| !fill_held);
        let stroke = self.stroke.as_ref().filter(|_| !stroke_held);
        if (change.is_empty() && fill.is_none() && stroke.is_none()) || super::graph::graph_labels_among(d, &[id]).is_empty() {
            return false;
        }
        // A kind that keeps no stroke weight takes the label's with a new stroke, as the label shows it:
        // the graph draws its labels again without the label's own scale.
        let strokes = [stroke.map(|f| &f.paint), change.stroke.as_ref()].into_iter().flatten().any(|p| !p.is_none());
        let weight = if strokes && change.stroke_opts.weight.is_none() { shown_stroke_weight(d, id) } else { None };
        super::graph::capture_label_styles_given(d, &[id], &|st| {
            if let Some(weight) = weight.filter(|_| st.stroke_width == 0.0) {
                st.stroke_width = weight;
            }
            change.apply(st);
            if let Some(f) = fill {
                st.fill = super::paint::label_paint(&f.paint, &f.given);
            }
            if let Some(f) = stroke {
                st.stroke = super::paint::label_paint(&f.paint, &f.given);
            }
        })
    }
}

/// The stroke weight of the first character of type object `id` as the page shows it.
pub(super) fn shown_stroke_weight(d: &Document, id: NodeId) -> Option<f64> {
    let NodeKind::Text(t) = &d.node(id)?.kind else { return None };
    let first = t.runs.iter().find(|r| !r.text.is_empty())?;
    Some(first.style.stroke_width * crate::inspect::char_stroke_scale(t))
}

/// Whether two styles are set in one family, which either can give by any of its names.
pub(super) fn same_family(a: &CharStyle, b: &CharStyle) -> bool {
    let stored = |st: &CharStyle| FontDb::global().stored_family(&st.font_family, &st.font_style);
    a.font_family.eq_ignore_ascii_case(&b.font_family) || stored(a).is_some_and(|family| stored(b) == Some(family))
}

/// Whether some characters take the family a font command gives, found over all the type objects it
/// styles: the `fontChanged` of its reply.
#[derive(Default)]
pub(super) struct FamilyTaken {
    /// The new family draws a visible character that took it, on its own or composed with a mark.
    drawn: bool,
    /// Something else took it: a space, a line break, an invisible character, a character the new
    /// family has no glyph for, or empty text, which is then typed in it.
    other: bool,
    /// Missing Glyph Protection kept characters in their earlier font.
    kept: bool,
}

/// The cluster of `len` characters starting at `at`, if it fits in one run and has several characters.
fn cluster_in_run(run: &TextRun, at: usize, len: usize) -> Option<&str> {
    if len < 2 {
        return None;
    }
    let tail = run.text.get(at..)?;
    let (last, c) = tail.char_indices().nth(len - 1)?;
    tail.get(..last + c.len_utf8())
}

/// Whether the new family draws this visible character: with a glyph of its own, or composed with
/// the others of `cluster`, a whole cluster in one run. `cluster_drawn` keeps the cluster's result.
/// `mirrored`: a bracket there is drawn as the one that mirrors it ([`vectorcraft_text::MirroredBytes`]).
fn family_draws(
    db: &FontDb,
    st: &CharStyle,
    face: Option<&FontFace>,
    carried: Option<&FontFace>,
    (c, mirrored): (char, bool),
    cluster: Option<(&str, bool)>,
    cluster_drawn: &mut Option<bool>,
) -> bool {
    let mut utf8 = [0; 4];
    let mut glyphs = vectorcraft_text::cased_chars(c.encode_utf8(&mut utf8), st).peekable();
    if c.is_whitespace() || c.is_control() || vectorcraft_text::is_format_control(c) || glyphs.peek().is_none() {
        return false;
    }
    let part = |first| carried.is_none().then(|| db.composite_resolve(&st.font_family, first)).flatten().map(|(part, _)| part);
    let face = carried.or(face);
    if part(c).as_deref().or(face).is_some_and(|face| glyphs.all(|c| face.draws_char(c, mirrored))) {
        return true;
    }
    let Some((cluster, capitals)) = cluster else { return false };
    *cluster_drawn.get_or_insert_with(|| {
        let part = cluster.chars().next().and_then(part);
        part.as_deref().or(face).is_some_and(|face| {
            let drawn = vectorcraft_text::cased_text(cluster, st.digits, capitals);
            face.undrawn_in_cluster(&drawn, true, mirrored).is_empty()
        })
    })
}

impl FamilyTaken {
    /// Adds the type object `text`, whose runs were `before` with the same characters, with the
    /// ranges `kept` in their earlier font.
    pub(super) fn add(&mut self, before: &[TextRun], text: &TextObject, kept: &[(usize, usize)]) {
        fn chars(runs: &[TextRun]) -> impl Iterator<Item = (usize, &TextRun, usize, char)> {
            runs.iter().enumerate().flat_map(|(i, r)| r.text.char_indices().map(move |(at, c)| (i, r, at, c)))
        }
        let after = text.runs.as_slice();
        self.kept |= !kept.is_empty();
        if before.iter().all(|r| r.text.is_empty()) {
            self.other |= before.first().zip(after.first()).is_some_and(|(old, new)| !same_family(&old.style, &new.style));
            return;
        }
        if self.drawn {
            return;
        }
        let db = FontDb::global();
        // The fonts of the text's file that its runs are drawn in.
        let carried = db.file_faces(text);
        // The last pair of runs looked up: whether their families differ, and the face of the second.
        let mut last = None;
        let mut chars = chars(before).zip(chars(after)).peekable();
        let mirrored = vectorcraft_text::MirroredBytes::of(text);
        let mut end = 0;
        for (len, capitals) in vectorcraft_text::drawn_clusters(after) {
            let mirrored = mirrored.holds(end);
            let cluster = chars.peek().and_then(|&(_, (_, run, at, _))| cluster_in_run(run, at, len)).map(|cluster| (cluster, capitals));
            let mut cluster_drawn = None;
            for ((i, old, _, c), (j, new, ..)) in chars.by_ref().take(len) {
                end += c.len_utf8();
                let (differs, face) = match &last {
                    Some((runs, differs, face)) if *runs == (i, j) => (*differs, face),
                    _ => {
                        let differs = !same_family(&old.style, &new.style);
                        let face = if differs { db.style_face(&new.style) } else { None };
                        let (_, differs, face) = last.insert(((i, j), differs, face));
                        (*differs, &*face)
                    }
                };
                if differs {
                    let carried = carried.get(j).and_then(Option::as_deref);
                    if family_draws(db, &new.style, face.as_deref(), carried, (c, mirrored), cluster, &mut cluster_drawn) {
                        self.drawn = true;
                        return;
                    }
                    self.other = true;
                }
            }
        }
    }

    /// Characters without a glyph of their own count only when protection kept none.
    pub(super) fn any(&self) -> bool {
        self.drawn || (self.other && !self.kept)
    }
}

fn set_range_style(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.setRangeStyle";
    // With no text named and none being edited, `typeSelection` takes the frames of all the selected stories.
    let named = ["id", "start", "end", "story"].iter().any(|key| super::type_selection::names_target(p, key));
    let selected = if named { Vec::new() } else { super::type_selection::recorded_frames(s, p, C)? };
    // The type object given, else the one selected (#785).
    let id = match (crate::cmd::given(p, "id"), selected.first()) {
        (Some(v), _) => v.as_u64().map(NodeId).ok_or_else(|| bad(C, format!("`id` must be an object id, not {v}")))?,
        (None, Some(first)) => *first,
        (None, None) => match super::typecmd::text_targets(s, &json!({}), C)?.as_slice() {
            [one] => *one,
            _ => return Err(bad(C, "missing `id`: give one, or select one type object")),
        },
    };
    let story = switch_or(p, "story", false, C)?;
    let keep_line_gap = switch_or(p, "keepLineGap", false, C)?;
    let keep_same = switch_or(p, "keepSame", false, C)?;
    if story && ["start", "end"].iter().any(|k| super::given(p, k).is_some()) {
        return Err(bad(C, "`story` styles the whole story: give no `start` or `end`"));
    }
    let frames = match super::threads::story_of(&s.doc()?.doc, id) {
        all if story && !all.is_empty() => all,
        _ if !selected.is_empty() => selected,
        _ => vec![id],
    };
    super::paint::check_keep_model(p, C)?;
    let paints = RunPaints::parse(s, p, keep_same, C)?;
    let plain = paints.left_out_of(p);
    // Each frame's change (sizes are in its own text space) and range.
    let mut parts = Vec::with_capacity(frames.len());
    // The change with its sizes as the page shows them, for the styles that graphs keep.
    let mut shown = CharChange::default();
    for f in frames {
        let mut change = CharChange::parse(&plain, C, &s.doc()?.doc.setup)?;
        change.store_colors(s, p);
        if change.is_empty() && paints.is_empty() {
            return Err(bad(C, "nothing to change"));
        }
        let t = text_ref(s, f)?;
        shown.clone_from(&change);
        change.localize(&t, C)?;
        paints.check_place(&t, C)?;
        let (a, b) = if story { (0, edit::runs_len(&t.runs)) } else { range_of(p, edit::runs_len(&t.runs), C)? };
        parts.push((f, change, a, b));
    }
    // Type with no transform: the sizes are limited and stay in points.
    shown.localize(&TextObject::point(Point::ZERO, "", CharStyle::default()), C)?;
    // Whether it styles the whole text of one type object, for which a graph keeps the change when that
    // is a label. Labels are point type, so no frame of a longer story is one.
    let whole = match parts.as_slice() {
        [(f, _, a, b)] => a < b && !super::gradient::wholly_selected(&s.doc()?.doc, &[(*f, *a, *b)]).is_empty(),
        _ => false,
    };
    let sets_font = parts.first().is_some_and(|(_, change, _, _)| change.font.is_some() || change.style.is_some());
    let protect = s.prefs.missing_glyph_protection && sets_font;
    // The fonts the styled characters are set in, for the warning.
    let mut set = std::collections::BTreeSet::new();
    let mut taken = FamilyTaken::default();
    let styled: Vec<NodeId> = parts.iter().map(|(f, ..)| *f).collect();
    // Attributes the characters already have are no undo step.
    let n = super::typecmd::edit_if_nodes_changed(s, "Character", &styled, |d| {
        let mut n = 0;
        let mut labels = false;
        for (f, change, a, b) in &parts {
            let (a, b) = (*a, *b);
            let t = text_mut(d, *f).ok_or(EngineError::NoNode(*f))?;
            if a == b && !t.plain_text().is_empty() {
                // An empty range inside text styles nothing (Illustrator keeps it for the next typing).
                n = if *f == id { t.runs.len() } else { n };
                continue;
            }
            let before = sets_font.then(|| t.clone());
            let mut font_kept = false;
            edit::restyle_range(&mut t.runs, a, b, |st| change.apply(st));
            if let Some(before) = before {
                let kept = if protect { protect_missing_glyphs(&before, t) } else { Vec::new() };
                taken.add(&before.runs, t, &kept);
                font_kept = !kept.is_empty();
                // Empty text has one run, which the empty range styles. Characters that kept their font aren't the command's.
                let styled = if a == b { t.runs.clone() } else { unprotected_runs(&t.runs, a, b, &kept) };
                set.extend(styled.iter().flat_map(super::fonts::run_fonts));
                set.extend(super::fonts::changed_ruby_fonts(t, &before.runs));
            }
            // With Block on, the leading goes to the frame's line gap.
            match change.leading.filter(|_| !keep_line_gap).and_then(|l| super::typecmd::styled_start(t, a, b).map(|at| (at, l))) {
                Some((at, l)) => super::typecmd::refresh_with_leading(t, at, l),
                None if !change.is_empty() || paints.is_empty() => refresh_bounds(t),
                None => {}
            }
            // Place gradients with an aspect and no vector using the current layout bounds.
            let held = paints.held_by(t);
            paints.apply(t, a, b, change.stroke_opts.weight.is_some());
            n = if *f == id { t.runs.len() } else { n };
            if whole {
                labels = paints.keep_for_label(d, *f, shown.for_kept(font_kept), held);
            }
        }
        Ok((n, labels))
    })?;
    let mut out = json!({"id": id.0, "runs": n});
    if parts.first().is_some_and(|(_, change, _, _)| change.font.is_some()) {
        out["fontChanged"] = json!(taken.any());
    }
    super::fonts::warn_set_fonts(&mut out, set);
    if let Some(kerning) = super::typecmd::kerning_result(p) {
        out["kerning"] = kerning;
    }
    Ok(out)
}

/// The em a laid-out glyph's kerning and tracking are measured in, in text space: the size it
/// was shaped at (superscript, small caps and Shrink Text to Fit included), in horizontal type
/// as its Horizontal Scale draws it ([`vectorcraft_text::spacing_scale`]), and standing upright in
/// vertical type as its Vertical Scale does ([`vectorcraft_text::upright_spacing_scale`]).
fn glyph_em(db: &vectorcraft_text::FontDb, t: &TextObject, g: &vectorcraft_text::PositionedGlyph) -> Option<f64> {
    let face = db.face_by_id(g.font_id)?;
    let runs = edit::slice_runs(&t.runs, g.byte, g.byte + g.len);
    let style = &runs.first()?.style;
    // The glyph's own scale takes in the Horizontal Scale.
    let h_scale = style.h_scale / 100.0;
    let [a, b, ..] = g.xf.as_coeffs();
    let spacing = if g.upright { vectorcraft_text::upright_spacing_scale(style) } else { vectorcraft_text::spacing_scale(style, t.vertical) };
    Some(a.hypot(b) * face.units_per_em() / h_scale * spacing).filter(|em| em.is_finite() && *em > 0.0)
}

/// The current pair correction in thousandths of an em, including an automatic correction.
pub fn effective_kerning(db: &vectorcraft_text::FontDb, t: &TextObject, lay: &vectorcraft_text::TextLayout, x: usize, y: usize) -> f64 {
    if let Some(value) = edit::slice_runs(&t.runs, x, y).first().and_then(|r| r.style.kerning) {
        return value;
    }
    // Measure both layouts without wrapping so the same pair stays on one line.
    let mut trial = t.clone();
    trial.kind = TextKind::Point;
    let unwrapped = (!matches!(t.kind, TextKind::Point)).then(|| vectorcraft_text::layout(db, &trial));
    let original = unwrapped.as_ref().unwrap_or(lay);
    edit::style_range(&mut trial.runs, x, y, |st| st.kerning = Some(0.0));
    let base = vectorcraft_text::layout(db, &trial);
    let owner = original.glyphs.iter().find(|g| g.byte == x);
    let rtl = owner.is_some_and(|g| g.rtl);
    let drawn_gap = |layout: &vectorcraft_text::TextLayout| {
        let first = layout.glyphs.iter().find(|g| g.byte == if rtl { y } else { x })?;
        let following = layout.glyphs.iter().find(|g| g.byte == if rtl { x } else { y })?;
        if first.line != following.line {
            return None;
        }
        let axis = craft_geom::Vec2::new(first.angle.cos(), first.angle.sin());
        let along = if rtl { -axis } else { axis };
        let drawn = |g: &vectorcraft_text::PositionedGlyph| {
            let [_, _, _, _, tx, ty] = g.xf.as_coeffs();
            Point::new(tx, ty)
        };
        Some((drawn(following) - drawn(first)).dot(along))
    };
    let em = owner.and_then(|g| glyph_em(db, t, g)).unwrap_or(0.0);
    if em > 0.0 { drawn_gap(original).zip(drawn_gap(&base)).map_or(0.0, |(a, b)| (a - b) * 1000.0 / em) } else { 0.0 }
}

/// The character at byte `start` of `p` in text object `t`, its bytes and its font's face. An error
/// when there is no character there, it is an inline graphic, or its font is not available.
fn glyph_target(t: &TextObject, p: &Value, c: &str) -> Result<(char, std::ops::Range<usize>, std::sync::Arc<vectorcraft_text::FontFace>)> {
    let start = offset_given(p, "start", c)?.ok_or_else(|| bad(c, "missing `start` (the byte offset of a character)"))?;
    let mut at = 0;
    for run in &t.runs {
        let end = at + run.text.len();
        if (at..end).contains(&start) {
            let ch = run.text.get(start - at..).and_then(|s| s.chars().next()).ok_or_else(|| bad(c, format!("no character at byte {start}")))?;
            if run.inline.is_some() {
                return Err(bad(c, "an inline graphic has no glyphs"));
            }
            let db = vectorcraft_text::FontDb::global();
            let face = match db.composite_resolve_at(&run.style.font_family, &run.text, start - at) {
                // Type in a composite font: the character is drawn in the font of the part its
                // grapheme cluster falls in.
                Some((face, m)) => (m != vectorcraft_text::FontMatch::Missing).then_some(face),
                None => db.style_face(&run.style).filter(|_| db.has_family(&run.style.font_family)),
            };
            let face = face.ok_or_else(|| font_unavailable(c, format!("the font {} is not available", run.style.font_family)))?;
            return Ok((ch, start..start + ch.len_utf8(), face));
        }
        at = end;
    }
    Err(bad(c, format!("no character at byte {start}")))
}

/// The glyph of `face` that `lay` draws for the character `ch` at `bytes` of `plain`, the laid-out
/// text; `None` when the character is not laid out (overflowing text). A character that starts a
/// longer grapheme (a letter and its combining marks) is drawn in the grapheme's cluster. Of a
/// cluster of several glyphs (a mark, a vowel sign drawn before the letter), the character's glyph
/// is the first in cluster order that is its default glyph or one of its alternates and not the
/// default glyph of another character of the grapheme; else the first that is its default glyph or
/// one of its alternates; else the first glyph that is not the default glyph or an alternate of
/// another character of the grapheme (a ligature of the letter and a mark). `Some(None)` when the
/// cluster holds none of these.
fn own_glyph(
    plain: &str,
    lay: &vectorcraft_text::TextLayout,
    ch: char,
    bytes: &std::ops::Range<usize>,
    face: &vectorcraft_text::FontFace,
) -> Option<Option<u32>> {
    lay.glyphs.iter().find(|g| g.byte <= bytes.start && bytes.start < g.byte.saturating_add(g.len))?;
    let grapheme = edit::next_cluster(plain, bytes.start).max(bytes.end) - bytes.start;
    let cluster: Vec<u32> = lay
        .glyphs
        .iter()
        .filter(|g| g.byte == bytes.start && [bytes.len(), grapheme].contains(&g.len) && g.font_id == face.id())
        .map(|g| g.gid)
        .collect();
    Some(match cluster[..] {
        [one] => Some(one),
        _ => {
            // The glyphs of each character are looked up once: a grapheme can repeat a mark.
            let glyphs_of = |c: char| face.alternates(c).iter().map(|a| a.gid).chain([face.glyph_for(c)]).collect::<Vec<u32>>();
            // In cluster order: a conjunct's half form comes before the default glyph of its
            // second consonant, which can be the same character. A glyph drawn for another
            // character (a vowel sign drawn first) is skipped even when the font lists it as an
            // alternate of this one.
            let own = glyphs_of(ch);
            let mut others: Vec<char> = plain.get(bytes.end..bytes.start + grapheme).unwrap_or_default().chars().filter(|&c| c != ch).collect();
            others.sort_unstable();
            others.dedup();
            let their_defaults: Vec<u32> = others.iter().map(|&c| face.glyph_for(c)).collect();
            cluster
                .iter()
                .copied()
                .find(|g| own.contains(g) && !their_defaults.contains(g))
                .or_else(|| cluster.iter().copied().find(|g| own.contains(g)))
                .or_else(|| {
                    let theirs: Vec<u32> = others.iter().flat_map(|&c| glyphs_of(c)).collect();
                    cluster.iter().copied().find(|g| !theirs.contains(g))
                })
        }
    })
}

/// The glyph of `face` drawn for the character `ch` at `bytes` of `t` when the character is shaped
/// alone in the writing direction of `t`, with its paragraph's composer and the direction the
/// paragraph sets it in, with the rest of its grapheme in the grapheme's own styles: the glyph of
/// a character that is not laid out (overflowing text). Also the glyph drawn for the character in
/// whatever face draws it ([`drawn_glyph`]).
fn shaped_alone(t: &TextObject, ch: char, bytes: &std::ops::Range<usize>, face: &vectorcraft_text::FontFace) -> (Option<u32>, Option<u32>) {
    use vectorcraft_doc::ParaDirection;
    let plain = t.plain_text();
    let end = edit::next_cluster(&plain, bytes.start).max(bytes.end);
    let mut single = TextObject::point(Point::ZERO, "", CharStyle::default());
    single.runs = edit::slice_runs(&t.runs, bytes.start, end);
    single.vertical = t.vertical;
    // The bidi level of the character in its paragraph (a parenthesis is mirrored at an odd one).
    let before = plain.get(..bytes.start).unwrap_or_default();
    let (paragraph, start) = (before.matches('\n').count(), before.rfind('\n').map_or(0, |i| i + 1));
    let stop = plain.get(bytes.start..).and_then(|after| after.find('\n')).map_or(plain.len(), |i| bytes.start + i);
    let para = t.para_at(paragraph);
    let rtl = vectorcraft_text::char_is_rtl(plain.get(start..stop).unwrap_or_default(), para.direction, bytes.start - start);
    // A Standard composer sets a complex script glyph by glyph.
    single.para.composer = para.composer;
    single.para.direction = Some(if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight });
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &single);
    let (alone, at) = (single.plain_text(), 0..bytes.len());
    (own_glyph(&alone, &lay, ch, &at, face).flatten(), drawn_glyph(&alone, &lay, ch, &at, face))
}

/// The glyph `lay` draws for the character `ch` at `bytes` of `plain` in whatever face draws it:
/// the glyph of `face` ([`own_glyph`]); else, when a fallback face draws the character, that face's
/// glyph for it by the same rule (its vowel sign drawn first is not reported); else the first glyph
/// drawn for the character. `None` when the character is not laid out.
fn drawn_glyph(
    plain: &str,
    lay: &vectorcraft_text::TextLayout,
    ch: char,
    bytes: &std::ops::Range<usize>,
    face: &vectorcraft_text::FontFace,
) -> Option<u32> {
    if let Some(own) = own_glyph(plain, lay, ch, bytes, face).flatten() {
        return Some(own);
    }
    let first = lay.glyphs.iter().find(|g| g.byte <= bytes.start && bytes.start < g.byte.saturating_add(g.len))?;
    let fallback = (first.font_id != face.id()).then(|| vectorcraft_text::FontDb::global().face_by_id(first.font_id)).flatten();
    fallback.and_then(|f| own_glyph(plain, lay, ch, bytes, &f).flatten()).or(Some(first.gid))
}

fn set_glyph_alternate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.setGlyphAlternate";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let gid = match p.get("gid") {
        None => return Err(bad(C, "missing `gid` (a glyph id, or null for the default glyph)")),
        Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().and_then(|g| u32::try_from(g).ok()).ok_or_else(|| bad(C, format!("`gid` must be a glyph id, not {v}")))?),
    };
    let t = text_ref(s, id)?;
    let (ch, bytes, face) = glyph_target(&t, p, C)?;
    let db = vectorcraft_text::FontDb::global();
    let context = std::cell::OnceCell::new();
    let contextual = || context.get_or_init(|| vectorcraft_text::alternates_in_context(db, &t, bytes.start));
    let holder = t
        .runs
        .iter()
        .scan(0, |at, r| {
            let start = *at;
            *at += r.text.len();
            Some((start..*at, r))
        })
        .find(|(bytes_of_run, _)| bytes_of_run.contains(&bytes.start));
    let styled =
        holder.as_ref().is_some_and(|(_, r)| r.style.all_caps || (r.style.small_caps.is_some() && ch.is_lowercase()) || r.style.digits.map(ch) != ch);
    // The glyph the character is drawn with when it holds no choice, drawn alone in its face: a
    // feature of its style (`salt`, a stylistic set) can draw another glyph than the default one.
    // The default glyph is then kept as a choice, so that it is drawn. A character that is not laid
    // out (overflowing text) is shaped alone in its writing direction, with the rest of its grapheme
    // in the grapheme's own styles.
    let plain = t.plain_text();
    let mut probe = t.clone();
    edit::style_range(&mut probe.runs, bytes.start, bytes.end, |st| st.glyph_alternate = None);
    let probe_lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe);
    // Choices belong to the supplying face, including fallback for a missing grapheme. When the
    // character overflows, the contextual probe finds that face in an unconstrained frame.
    let face = probe_lay
        .glyphs
        .iter()
        .find(|g| g.byte <= bytes.start && bytes.start < g.byte.saturating_add(g.len))
        .and_then(|g| db.face_by_id(g.font_id))
        .or_else(|| contextual().as_ref().and_then(|f| db.face_by_id(f.font_id)))
        .unwrap_or(face);
    let default = face.glyph_for(ch);
    let unchosen = holder
        .as_ref()
        .filter(|_| !styled)
        .and_then(|_| own_glyph(&plain, &probe_lay, ch, &bytes, &face).unwrap_or_else(|| shaped_alone(&probe, ch, &bytes, &face).0));
    let substituted = unchosen.is_some_and(|g| g != default);
    let choice = match gid.filter(|g| *g != default || substituted) {
        None => None,
        Some(g)
            if g == default
                || face.alternates(ch).iter().any(|a| a.gid == g)
                || face.is_unlisted_alternate(ch, g)
                || contextual().as_ref().is_some_and(|f| {
                    // A ligature stands for more than this character.
                    let own = |a: &vectorcraft_text::ContextAlternate| a.change.as_ref().is_none_or(|c| c.bytes == bytes);
                    f.font_id == face.id() && f.alternates.iter().any(|a| a.gid == g && own(a))
                }) =>
        {
            Some(face.choice(ch, g))
        }
        Some(g) => return Err(bad(C, format!("glyph {g} is not an alternate of {ch} in {} {}", face.family, face.style))),
    };
    // Without a choice, the glyph drawn in whatever face draws the character, as
    // `text.glyphAlternates` reports it (a fallback face's glyph, the capital of All Caps).
    let drawn = match &choice {
        Some(c) => c.gid,
        None => drawn_glyph(&plain, &probe_lay, ch, &bytes, &face).or_else(|| shaped_alone(&probe, ch, &bytes, &face).1).unwrap_or(default),
    };
    // The run holding the character. The request changes nothing when the choice is the one the
    // character's run holds and that run holds the character alone; otherwise the edit splits the
    // run, so that the following text does not take the character into a ligature.
    let held = holder.as_ref().filter(|(bytes_of_run, _)| bytes_of_run.start == bytes.start).and_then(|(_, r)| r.style.glyph_alternate.clone());
    let alone = holder.as_ref().is_some_and(|(bytes_of_run, _)| *bytes_of_run == bytes);
    // A choice that the character's style keeps from being drawn (All Caps, Small Caps, another
    // numeral system) is an error, not an edit that leaves the page as it was. The style decides
    // for a character outside its frame too; one that is laid out is checked in the layout.
    if let Some(c) = &choice {
        let shown = || {
            let mut probe = t.clone();
            edit::style_range(&mut probe.runs, bytes.start, bytes.end, |st| st.glyph_alternate = Some(c.clone()));
            own_glyph(&plain, &vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe), ch, &bytes, &face)
        };
        if styled || shown().is_some_and(|g| g != Some(c.gid)) {
            return Err(bad(
                C,
                format!("glyph {} is not drawn for {ch} with the character's style (such as All Caps, Small Caps or a numeral system)", c.gid),
            ));
        }
    }
    if held == choice && (choice.is_none() || alone) {
        // The text is left as it is, so the glyph is the one the unchanged text draws. The probe
        // splits a run that holds an earlier character's choice, and the split can break a ligature
        // that takes in this character.
        let drawn = match &choice {
            None if probe.runs != t.runs => {
                let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
                drawn_glyph(&plain, &lay, ch, &bytes, &face).or_else(|| shaped_alone(&t, ch, &bytes, &face).1).unwrap_or(default)
            }
            _ => drawn,
        };
        return Ok(json!({"id": id.0, "start": bytes.start, "end": bytes.end, "gid": drawn}));
    }
    s.edit("Glyphs", |d, _| {
        let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
        edit::style_range(&mut t.runs, bytes.start, bytes.end, |st| st.glyph_alternate = choice.clone());
        refresh_bounds(t);
        Ok(())
    })?;
    Ok(json!({"id": id.0, "start": bytes.start, "end": bytes.end, "gid": drawn}))
}

fn glyph_alternates(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.glyphAlternates";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let t = text_ref(s, id)?;
    let (ch, bytes, face) = glyph_target(&t, p, C)?;
    let default = face.glyph_for(ch);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    // A character that is not laid out (overflowing text) reports the glyph it is drawn with when
    // it is shaped alone, as `text.setGlyphAlternate` finds it; a fallback face's glyph when it is
    // drawn in one.
    let chosen = drawn_glyph(&t.plain_text(), &lay, ch, &bytes, &face).or_else(|| shaped_alone(&t, ch, &bytes, &face).1).unwrap_or(default);
    let alternates: Vec<Value> = face.alternates(ch).iter().map(|a| json!({"gid": a.gid, "feature": String::from_utf8_lossy(&a.feature)})).collect();
    // The glyph ids are the face's: a fallback face's are left out, as `alternates` leaves them out.
    let entry = |gid: u32, feature: &str, c: vectorcraft_text::FeatureChange| {
        let vectorcraft_text::FeatureChange { bytes, changes } = c;
        json!({"gid": gid, "feature": feature, "start": bytes.start, "end": bytes.end, "featureChanges": changes})
    };
    let mut in_context: Vec<Value> = vec![];
    if let Some(found) =
        vectorcraft_text::alternates_in_context(vectorcraft_text::FontDb::global(), &t, bytes.start).filter(|found| found.font_id == face.id())
    {
        if let Some(c) = found.reset {
            let feature = c.changes.first().map(|tag| feature_name(tag).to_string()).unwrap_or_default();
            in_context.push(entry(found.default, &feature, c));
        }
        in_context.extend(found.alternates.into_iter().filter_map(|a| Some(entry(a.gid, &String::from_utf8_lossy(&a.feature), a.change?))));
    }
    Ok(json!({
        "char": ch.to_string(),
        "font": face.family,
        "style": face.style,
        "default": default,
        "chosen": chosen,
        "alternates": alternates,
        "inContext": in_context,
    }))
}

fn touch_type(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.touchType";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let start = offset_given(p, "start", C)?.ok_or_else(|| bad(C, "missing `start` (the byte offset of a character)"))?;
    if !["dx", "dy", "hScale", "vScale", "rotation"].iter().any(|k| super::given(p, k).is_some()) {
        return Err(bad(C, "nothing to change: give dx, dy, hScale, vScale or rotation"));
    }
    let num = |k: &str| match crate::cmd::given(p, k) {
        None => Ok(0.0),
        Some(v) => v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(C, format!("`{k}` must be a number"))),
    };
    let (dx, dy) = (num("dx")?, num("dy")?);
    let look = super::passed_on(p, &["hScale", "vScale", "rotation"]);
    let mut change = CharChange::parse(&look, C, &s.doc()?.doc.setup)?;
    let t = text_ref(s, id)?;
    change.localize(&t, C)?;
    let points = t.style_scale().ok_or_else(|| bad(C, "text transform is collapsed or unrepresentable"))?.points;
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let holds = |g: &&vectorcraft_text::PositionedGlyph| g.byte <= start && start < g.byte + g.len;
    let first = lay.glyphs.iter().find(holds).ok_or_else(|| bad(C, format!("no character at byte {start}")))?;
    // A character before an open path's start is not drawn; one whose glyphs straddle the start
    // is changed by its first drawn glyph.
    let g = lay
        .glyphs
        .iter()
        .filter(holds)
        .find(|g| !g.off_path)
        .ok_or_else(|| bad(C, format!("the character at byte {start} is not drawn: it falls before its path's start")))?;
    let (a, b) = (g.byte, g.byte + g.len);
    // The same glyph of the character in another layout of the type: its place among the glyphs
    // of the character.
    let nth = lay.glyphs.iter().filter(|h| h.byte == a && h.len > 0).position(|h| std::ptr::eq(h, g)).unwrap_or(0);
    let same = |l: &vectorcraft_text::TextLayout| l.glyphs.iter().filter(|h| h.byte == a && h.len > 0).nth(nth).cloned();
    // The line's direction in reading order.
    let d = Vec2::new(g.angle.cos(), g.angle.sin());
    let along = if g.rtl { -d } else { d };
    let linear = |m: Affine, v: Vec2| m * (Point::ZERO + v) - m * Point::ZERO;
    // Document points per text-space point along `v`.
    let doc_len = |v: Vec2| linear(t.xf, v).hypot() / v.hypot();
    let limit = 1296.0 / points;
    // A list marker's glyphs (length 0) stand for no character.
    let prev = lay.glyphs.iter().find(|h| h.line == g.line && h.len > 0 && h.byte + h.len == a && h.rtl == g.rtl);
    let pr = prev.map(|h| (h.byte, h.byte + h.len));
    let db = vectorcraft_text::FontDb::global();
    // A combining mark has no cell of its own in vertical type: the letter it is set on has the em.
    let em = glyph_em(db, &t, first).ok_or_else(|| bad(C, "the character's size can't be measured"))?;
    let em_prev = match prev {
        Some(h) => Some(glyph_em(db, &t, h).ok_or_else(|| bad(C, "the character's size can't be measured"))?),
        None if dx != 0.0 => return Err(bad(C, "the first character of a line has no character before it to kern: it moves only up and down (dy)")),
        None => None,
    };
    let kerning_in = |(x, y): (usize, usize)| effective_kerning(db, &t, &lay, x, y);
    let original_before = pr.map(kerning_in);
    let original_own = kerning_in((a, b));
    // The move along the line, in text space, limited to what kerning from -1000 to 10000 (1/1000
    // em) on the character before it and on the character itself can give.
    let mut moved = dx / doc_len(along);
    if let (Some(_range), Some(ep)) = (pr, em_prev) {
        let (kp, kc) = (original_before.unwrap_or(0.0), original_own);
        let hi = ((10000.0 - kp) * ep).min((kc + 1000.0) * em) / 1000.0;
        let lo = ((-1000.0 - kp) * ep).max((kc - 10000.0) * em) / 1000.0;
        if lo <= hi {
            moved = moved.clamp(lo, hi);
        }
    }
    // The character's scales, rotation and baseline shift, and kerning added to the character
    // before it (`before`) and to the character itself (`own`), in 1/1000 em.
    let touch = |t: &mut TextObject, before: Option<f64>, own: Option<f64>, raise: f64| {
        for (range, by) in [(pr, before), (Some((a, b)), own)] {
            if let (Some((x, y)), Some(by)) = (range, by) {
                let original = if (x, y) == (a, b) { original_own } else { original_before.unwrap_or(0.0) };
                edit::style_range(&mut t.runs, x, y, |st| st.kerning = Some((original + by).clamp(-1000.0, 10000.0)));
            }
        }
        edit::style_range(&mut t.runs, a, b, |st| {
            if raise != 0.0 {
                st.baseline_shift = (st.baseline_shift + raise).clamp(-limit, limit);
            }
            change.apply(st);
        });
    };
    // The baseline shift that raises the character `dy` document points. Baseline shift moves it
    // up from its line, whatever its rotation, by a length that the object transform, Shrink Text
    // to Fit and a path effect such as Skew scale: two layouts with the call's other changes and shifts one step apart, both within the range,
    // measure that length. Neither shift is one that a run already has, so the character's run
    // splits off alike in both.
    let drawn_move = g.rtl && moved != 0.0;
    let up = Vec2::new(d.y, -d.x);
    let (mut raise, baseline_step) = if dy == 0.0 && !drawn_move {
        (0.0, 0.0)
    } else {
        let shift = edit::slice_runs(&t.runs, a, b).first().map_or(0.0, |r| r.style.baseline_shift);
        let from = shift.clamp(-limit, limit);
        let free = |v: f64| v.abs() <= limit && t.runs.iter().all(|r| r.style.baseline_shift != v);
        // A step of a quarter of the range at most leaves room for two steps up or down.
        let unit = (limit / 4.0).min(1.0);
        let step =
            [1.0, -1.0, 0.75, -0.75].into_iter().map(|f| f * unit).find(|p| free(from + p) && free(from + 2.0 * p)).unwrap_or(-unit.copysign(from));
        // The character's pen with its baseline shift set to `to`.
        let pen_at = |to: f64| {
            let mut trial = t.clone();
            // Hold kerning fixed: Optical spacing can change along the line as the baseline
            // rises, which would make its horizontal drift count as baseline movement.
            touch(&mut trial, pr.map(|_| 0.0), Some(0.0), to - shift);
            let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &trial);
            same(&l).map(|h| h.xf * Point::ZERO)
        };
        let (per_step, across) = match (pen_at(from + step), pen_at(from + 2.0 * step)) {
            (Some(p), Some(q)) => (linear(t.xf, q - p).hypot() / step.abs(), (q - p).dot(up) / step),
            _ => (0.0, 0.0),
        };
        (dy / per_step, across)
    };
    if !raise.is_finite() {
        return Err(bad(C, "the character's size can't be measured"));
    }
    // Along-line RTL movement must measure the drawn glyph: turning off automatic kerning can
    // also remove font placement, and Character Rotation turns that placement across the line.
    let pen = |h: &vectorcraft_text::PositionedGlyph| {
        let at = if drawn_move {
            h.xf * Point::ZERO
        } else if h.rtl {
            h.origin + Vec2::new(h.angle.cos(), h.angle.sin()) * h.width_start
        } else {
            h.origin
        };
        at.to_vec2().dot(along)
    };
    // Scaling or rotation in the same call may intentionally turn the glyph's font placement
    // about its pen, and the pen about the middle of the character. Keep that change while
    // compensating placement lost to manual kerning.
    let intrinsic_delta = if drawn_move && ["hScale", "vScale", "rotation"].iter().any(|key| super::given(p, key).is_some()) {
        let mut trial = t.clone();
        touch(&mut trial, None, None, 0.0);
        let l = vectorcraft_text::layout(db, &trial);
        let intrinsic = |h: &vectorcraft_text::PositionedGlyph, turned: bool| {
            let pen = h.xf * h.unturned * h.pivot;
            // A turned character is centered in its cell: measure from the start of its width.
            let start = if turned { (h.origin - pen).dot(d) + h.width_start } else { 0.0 };
            h.xf * Point::ZERO - (pen + d * start)
        };
        same(&l).map_or(Vec2::ZERO, |h| {
            let turned = [&h, g].iter().any(|g| g.unturned != Affine::IDENTITY);
            intrinsic(&h, turned) - intrinsic(g, turned)
        })
    } else {
        Vec2::ZERO
    };
    // Measure the advance change from scale and rotation in point type of the same orientation.
    let grown = {
        let mut alone = TextObject { kind: TextKind::Point, runs: edit::slice_runs(&t.runs, a, b), paras: Vec::new(), ..t.clone() };
        let advance = |o: &TextObject| {
            vectorcraft_text::layout(vectorcraft_text::FontDb::global(), o).glyphs.iter().filter(|h| h.len > 0).map(|h| h.advance).sum::<f64>()
        };
        let old = advance(&alone);
        edit::style_range(&mut alone.runs, 0, b - a, |st| change.apply(st));
        (advance(&alone) - old) * lay.fit_scale
    };
    // Move the character by `moved` and the next one by the change in advance. A right-to-left
    // character's pen is at its far end, which the change moves too.
    let goal = pen(g) + moved + intrinsic_delta.dot(along) + if g.rtl { grown } else { 0.0 };
    let next_goal = lay.glyphs.iter().find(|h| h.byte == b && h.len > 0 && h.line == g.line).map(|h| pen(h) + grown);
    let prev_goal = prev.map(pen);
    let mut k = if moved != 0.0 { (em_prev.map(|ep| moved / ep * 1000.0), Some(-moved / em * 1000.0)) } else { (None, None) };
    if drawn_move {
        if !baseline_step.is_finite() || baseline_step.abs() <= 1e-12 {
            return Err(bad(C, "the character's size can't be measured"));
        }
        let mut trial = t.clone();
        touch(&mut trial, k.0, k.1, raise);
        let l = vectorcraft_text::layout(db, &trial);
        let h = same(&l).ok_or_else(|| bad(C, "the character's size can't be measured"))?;
        let across_goal = (g.xf * Point::ZERO).to_vec2().dot(up) + dy / doc_len(up) + intrinsic_delta.dot(up);
        raise += (across_goal - (h.xf * Point::ZERO).to_vec2().dot(up)) / baseline_step;
        if !raise.is_finite() {
            return Err(bad(C, "the character's size can't be measured"));
        }
    }
    // Keep both neighbors: alignment can pin either end of an RTL line, making one neighbor
    // insensitive to kerning even though the other one moves. The two spacing values must place
    // the selected character and keep every available neighbor in place.
    let miss = |k: (Option<f64>, Option<f64>)| {
        let mut trial = t.clone();
        touch(&mut trial, k.0, k.1, raise);
        let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &trial);
        let h = same(&l)?;
        let next = match (l.glyphs.iter().find(|n| n.byte == b && n.len > 0 && n.line == h.line), next_goal) {
            (Some(n), Some(at)) => pen(n) - at,
            _ => 0.0,
        };
        let previous = match (pr.and_then(|(byte, _)| l.glyphs.iter().find(|n| n.byte == byte && n.len > 0 && n.line == h.line)), prev_goal) {
            (Some(n), Some(at)) => pen(n) - at,
            _ => 0.0,
        };
        Some([pen(&h) - goal, next, previous])
    };
    let placed = |m: [f64; 3]| m.iter().all(|v| v.abs() <= 1e-9);
    // A manual kerning value turns off the font's kerning for its character, each style run is
    // shaped apart, and centered, right-aligned and justified lines move as their width changes, so
    // the first values can miss. Layouts then measure what each kerning value does to the two
    // characters, and the values are solved for with a bounded set of layouts.
    if miss(k).is_some_and(|m| !placed(m)) {
        k = (pr.map(|_| k.0.unwrap_or(0.0)), Some(k.1.unwrap_or(0.0)));
        if let Some(mut m) = miss(k) {
            const STEP: f64 = 10.0;
            let column = |dk: (f64, f64)| miss((k.0.map(|v| v + dk.0), k.1.map(|v| v + dk.1))).map(|n| std::array::from_fn(|i| (n[i] - m[i]) / STEP));
            let by_before = if k.0.is_some() { column((STEP, 0.0)) } else { None };
            let by_own = column((0.0, STEP));
            // The kerning changes that cancel the misses `m`.
            let solve = |m: [f64; 3]| {
                let dot = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
                let (p, q) = (by_before.unwrap_or([0.0; 3]), by_own.unwrap_or([0.0; 3]));
                let (pp, pq, qq) = (dot(p, p), dot(p, q), dot(q, q));
                let (pm, qm) = (dot(p, m), dot(q, m));
                let det = pp * qq - pq * pq;
                if det > 1e-12 * pp * qq {
                    ((pq * qm - qq * pm) / det, (pq * pm - pp * qm) / det)
                } else if pp >= qq && pp > 1e-24 {
                    (-pm / pp, 0.0)
                } else if qq > 1e-24 {
                    (0.0, -qm / qq)
                } else {
                    (0.0, 0.0)
                }
            };
            for _ in 0..2 {
                if placed(m) {
                    break;
                }
                let (dp, dq) = solve(m);
                k = (k.0.map(|v| v + dp), k.1.map(|v| v + dq));
                match miss(k) {
                    Some(n) => m = n,
                    None => break,
                }
            }
        }
    }
    s.edit("Touch Type", |d, _| {
        let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
        touch(t, k.0, k.1, raise);
        refresh_bounds(t);
        Ok(())
    })?;
    Ok(json!({"id": id.0, "start": a, "end": b}))
}

/// Takes the path `pid` out of the document and puts the type `n` made from it on top of the contents
/// of `parent`. The Intertwine and Live Paint groups the path leaves are settled as `node.move`
/// settles them. Refuses type that `parent` can't intertwine, and a path whose leaving would make an
/// ordinary group named as a tracing one.
fn type_out_of_path(d: &mut Document, sel: &mut Selection, pid: NodeId, parent: NodeId, n: Node) -> Result<()> {
    const C: &str = "text.createInPath";
    if let Some(what) = super::intertwine::refused_in(d, Some(parent), &n) {
        return Err(bad(C, format!("{what} can't be intertwined")));
    }
    let from = d.parent_of(pid);
    let is_tracing = |d: &Document| from.and_then(|f| d.node(f)).is_some_and(super::is_trace_group);
    let was_tracing = is_tracing(d);
    let live_paint = super::buildcmds::LivePaintMove::plan(d, &[pid], Some(parent), false)?;
    let left = super::intertwine::groups_of(d, &[pid]);
    let before = (!left.is_empty()).then(|| d.clone());
    let id = n.id;
    d.keep_template_sources(&[pid], |d| {
        d.remove(pid)?;
        d.insert(Some(parent), usize::MAX, n)
    })?;
    if is_tracing(d) && !was_tracing {
        return Err(bad(C, "Only Image Trace can make a tracing: rename the group the path is in first"));
    }
    let wraps = super::intertwine::settle_members(d, &[], &left)?;
    live_paint.finish(d, sel, &[id])?;
    wraps.fit(before.as_ref(), d)
}

fn create_in_path(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.createInPath";
    let pid = object_param(p, "path", C)?.ok_or_else(|| bad(C, "missing `path` (a path object id)"))?;
    let on_path = match text_param(p, "mode", C)?.unwrap_or("area") {
        "area" => false,
        "onPath" | "path" => true,
        o => return Err(bad(C, format!("mode must be area|onPath, got {o}"))),
    };
    let node = s.doc()?.doc.node(pid).cloned().ok_or(EngineError::NoNode(pid))?;
    let NodeKind::Path { path, .. } = &node.kind else { return Err(bad(C, "`path` must be a path object")) };
    if path.is_empty() {
        return Err(bad(C, "the path is empty"));
    }
    let parent = super::create::art_parent(s, p, C)?;
    if parent.is_some() {
        let d = &s.doc()?.doc;
        if !d.is_editable(pid) {
            return Err(bad(C, "the path is hidden or locked"));
        }
        // Type made of the clipping path goes on clipping, so it can't go elsewhere.
        if d.parent_of(pid).and_then(|p| d.node(p)).and_then(Node::clipping_path).is_some_and(|clip| clip.id == pid) {
            return Err(bad(C, "the clipping path stays in its clip group; release the clipping mask first"));
        }
    }
    if !on_path && !path.is_closed() && path.bounds().is_none_or(|b| b.width() < 1.0 || b.height() < 1.0) {
        return Err(bad(C, "area type needs a path that encloses an area"));
    }
    super::paint::check_keep_model(p, C)?;
    check_switches(p, &["vertical", "placeholder"], C)?;
    let measure = super::typecmd::first_baseline_measure(s, p, C)?;
    super::color_param(p, "color", C)?;
    let style = super::create::new_type_style(s, p, C)?;
    let text = text_param(p, "text", C)?.unwrap_or("").to_string();
    let at = match crate::cmd::given(p, "at") {
        None => None,
        Some(v) => Some(finite_numbers::<2>(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be a point: [x, y]"))?),
    };
    let flip = switch_or(p, "flip", false, C)?;
    if flip && !on_path {
        return Err(bad(C, "`flip` is for type along a path: it needs `mode` onPath"));
    }
    let kind = if on_path { TextKind::OnPath { path: path.clone(), start: 0.0, end: None } } else { TextKind::Area { frame: path.clone() } };
    let mut t = TextObject {
        vertical: switch_or(p, "vertical", false, C)?,
        kind,
        xf: Affine::IDENTITY,
        runs: vec![TextRun { text, style, inline: None }],
        ruby: Vec::new(),
        para: super::create::new_type_para(),
        paras: Vec::new(),
        first_para_continues: false,
        first_para_lead: None,
        polytonic_ends: Default::default(),
        area: Default::default(),
        path_effect: Default::default(),
        path_align: Default::default(),
        path_spacing: 0.0,
        dynamic_text: false,
        wrap: Vec::new(),
        optical_margin: false,
        anti_alias: Default::default(),
        system_layout: false,
        fractional_widths: true,
        whole_width: 1.0,
        list_count: 0,
        file_fonts: None,
        placed_composite_fonts: None,
        source_lines: None,
        cap_height_lines: !on_path,
        source_spacing: None,
        list_level_counts: Vec::new(),
        type_path_paint: None,
        fitted: None,
        cached_bounds: None,
        cached_baselines: Vec::new(),
        cached_ink: None,
        cached_fit: None,
    };
    // The type starts at the point of the path nearest `at` as the path runs, flipped or not.
    if flip {
        t.flip_on_path();
    }
    if let (Some(at), TextKind::OnPath { path, start, .. }) = (at, &mut t.kind) {
        *start = craft_geom::ArcPath::new(path).fraction_at(at).unwrap_or(0.0);
    }
    super::create::new_type_alignment(s, p, C, &mut t)?;
    if !on_path {
        t.area.first_baseline_measure = measure;
        super::typecmd::note_first_baseline(s, measure);
        super::create::new_area_fit(s, p, C, &mut t)?;
    }
    t.system_layout = s.doc()?.doc.setup.system_layout;
    if bool_or(p, "placeholder", false) {
        super::typemenu::fill_with_placeholder(&mut t);
    } else {
        refresh_bounds(&mut t);
    }
    let replace_path = |d: &mut Document, sel: &mut Selection| {
        let id = d.alloc_id();
        let mut n = Node::new(id, NodeKind::Text(Box::new(t)));
        n.appearance = Appearance::default().into();
        n.opacity = node.opacity;
        n.name = node.name.clone();
        match parent {
            Some(parent) => type_out_of_path(d, sel, pid, parent, n)?,
            None => {
                let (par, idx, _) = d.position(pid).ok_or(EngineError::NoNode(pid))?;
                super::object::mark_replacement(d, &[pid], &mut n);
                d.remove(pid)?;
                d.insert(par, idx, n)?;
            }
        }
        sel.set([id]);
        Ok(id)
    };
    let label = if on_path { "Type on a Path" } else { "Area Type" };
    let (id, wrap_dropped) = with_dropped(|| s.edit(label, replace_path))?;
    let mut made = super::typecmd::with_bounds(s, Some(id), json!({"id": id.0}));
    warn_dropped(&mut made, wrap_dropped);
    let made = super::typecmd::with_overflow(s, &[id], made);
    super::create::with_new_type_font_warnings(s, p, C, Some(id), made)
}

/// What `type.step` changes.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Size,
    Leading,
    Tracking,
    Kerning,
    BaselineShift,
}

/// The Type tool's selected text while it edits (its typing session ends first: one undo step,
/// with typing that isn't in the document yet applied first).
pub(crate) fn editing_range(s: &mut Session) -> Result<Option<(NodeId, usize, usize)>> {
    let Some(range) = selected_range(s) else { return Ok(None) };
    if super::edit::typing_in_progress(s) {
        s.set_tool_option("commitTyping", &Value::Bool(true));
        super::edit::settle_interaction(s)?;
    }
    Ok(Some(range))
}

/// The Type tool's selected text while it edits, as [`editing_range`] reads it, with its typing
/// session left running.
pub(crate) fn selected_range(s: &Session) -> Option<(NodeId, usize, usize)> {
    selection_scope(s).map(|(id, start, end, _)| (id, start, end))
}

/// The current character range, with the flag for Select All across a threaded story. None when an
/// earlier step of a batch took the edited type out of the selection: the tool ends the edit when the
/// batch ends. Type that is no longer in the document is still named, so a reader can report it.
pub(crate) fn selection_scope(s: &Session) -> Option<(NodeId, usize, usize, bool)> {
    if !s.tool_has_text_selection() {
        return None;
    }
    let o = s.tool_options();
    let id = o.get("editing").and_then(Value::as_u64).map(NodeId)?;
    let st = s.active()?;
    if st.doc.node(id).is_some() && !std::iter::successors(Some(id), |id| st.doc.parent_of(*id)).any(|id| st.selection.contains(id)) {
        return None;
    }
    let at = |k: &str| byte_param(&o, k).unwrap_or(0);
    let story = o.get("story").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty());
    Some((id, at("start"), at("end"), story))
}

/// An ordered character range, or None at a caret. During typing, the tool's byte offsets
/// refer to text that may not be in the document yet. Otherwise, local ranges round down
/// to character boundaries when both offsets are within the document text.
pub(crate) fn selected_characters(s: &Session) -> Option<(NodeId, usize, usize, bool)> {
    let (id, a, b, story) = selection_scope(s)?;
    if super::edit::typing_in_progress(s) {
        return (a != b).then_some((id, a.min(b), a.max(b), story));
    }
    round_character_scope(s, (id, a, b, story))
}

fn round_character_scope(s: &Session, (id, a, b, story): (NodeId, usize, usize, bool)) -> Option<(NodeId, usize, usize, bool)> {
    if a == b {
        return None;
    }
    let (start, end) = (a.min(b), a.max(b));
    // After Select All in threaded text the range stands for the whole text of every frame.
    let doc = &s.active()?.doc;
    let story = story && !super::threads::story_of(doc, id).is_empty();
    let runs = match doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) if !story => &t.runs,
        _ => return Some((id, start, end, story)),
    };
    let (mut offset, mut rounded_start, mut rounded_end) = (0, None, None);
    for run in runs {
        let next = offset + run.text.len();
        if rounded_start.is_none() && start <= next {
            rounded_start = Some(offset + edit::floor_char(&run.text, start - offset));
        }
        if end <= next {
            rounded_end = Some(offset + edit::floor_char(&run.text, end - offset));
            break;
        }
        offset = next;
    }
    let Some(rounded_end) = rounded_end else {
        return Some((id, start, end, story));
    };
    let (start, end) = (rounded_start.unwrap_or(rounded_end), rounded_end);
    (start < end).then_some((id, start, end, story))
}

/// The characters [`selected_characters`] reads, for an edit: the typing session ends first, as for
/// [`editing_range`].
pub(crate) fn editing_characters(s: &mut Session) -> Result<Option<(NodeId, usize, usize)>> {
    let raw = selection_scope(s);
    editing_range(s)?;
    Ok(raw.and_then(|scope| round_character_scope(s, scope)).map(|(id, start, end, _)| (id, start, end)))
}

/// The frames of the story whose whole text the Type tool has selected after Select All in a
/// frame of threaded text, in thread order; empty when its selection is in one type object.
pub(crate) fn editing_story(s: &Session) -> Vec<NodeId> {
    let Some((id, _, _, true)) = selection_scope(s) else { return vec![] };
    s.active().map(|st| super::threads::story_of(&st.doc, id)).unwrap_or_default()
}

/// A text range a type shortcut changes: its type object, its bytes, and the caret's byte when it
/// came from a caret ([`type_ranges`]).
pub(crate) type TypeRange = (NodeId, usize, usize, Option<usize>);

/// The text ranges a type shortcut changes: the range of `id`, else all the text of the type
/// objects in `ids`, else the text the Type tool has selected (all the text of every frame of the
/// story after Select All in threaded text, [`editing_story`]), else all the text of every selected
/// type object. At a caret, `at_caret` gives the range from the plain text and the caret's byte
/// (None: nothing changes there). Each range comes with the caret's byte when it came from a caret.
pub(crate) fn type_ranges(s: &mut Session, p: &Value, c: &str, at_caret: impl Fn(&str, usize) -> Option<(usize, usize)>) -> Result<Vec<TypeRange>> {
    // (text, its range; None: all of it).
    let targets: Vec<(NodeId, Option<(usize, usize)>)> = match super::object_param(p, "id", c)? {
        // An object that isn't type is refused as `ids` of it is.
        Some(id) if s.doc()?.doc.node(id).is_some_and(|n| !matches!(n.kind, NodeKind::Text(_))) => {
            return Err(bad(c, "no text objects selected"));
        }
        Some(id) => vec![(id, Some(range_of(p, edit::runs_len(&text_ref(s, id)?.runs), c)?))],
        None => {
            let editing = editing_range(s)?.filter(|_| crate::cmd::given(p, "ids").is_none());
            let story = if editing.is_some() { editing_story(s) } else { vec![] };
            match editing {
                // Select All in threaded text: every frame's text.
                Some(_) if !story.is_empty() => story.into_iter().map(|id| (id, None)).collect(),
                Some((id, a, b)) => vec![(id, Some((a.min(b), a.max(b))))],
                None => super::typecmd::text_targets(s, p, c)?.into_iter().map(|id| (id, None)).collect(),
            }
        }
    };
    let mut ranges = vec![];
    for (id, range) in targets {
        let text = text_ref(s, id)?.plain_text();
        let (a, b) = range.map_or((0, text.len()), |(a, b)| (a.min(text.len()), b.min(text.len())));
        let (a, b, caret) = if a < b {
            (a, b, None)
        } else {
            match at_caret(&text, a) {
                Some((x, y)) => (x, y, Some(a)),
                None => continue,
            }
        };
        if a < b {
            ranges.push((id, a, b, caret));
        }
    }
    Ok(ranges)
}

fn type_step(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.step";
    let step = match str_param(p, "attribute") {
        Some("size") => Step::Size,
        Some("leading") => Step::Leading,
        Some("tracking") => Step::Tracking,
        Some("kerning") => Step::Kerning,
        Some("baselineShift") => Step::BaselineShift,
        _ => return Err(bad(C, "attribute must be size|leading|tracking|kerning|baselineShift")),
    };
    let by = number_or(p, "by", 1.0, C)?;
    if !by.is_finite() {
        return Err(bad(C, "by must be a number"));
    }
    let prefs = &s.prefs;
    let inc = by.clamp(-1000.0, 1000.0)
        * match step {
            Step::Size | Step::Leading => prefs.type_size_increment,
            Step::Tracking | Step::Kerning => prefs.tracking_increment,
            Step::BaselineShift => prefs.baseline_shift_increment,
        };
    // The ranges stepped. At a caret: kerning is the space after the character before it, or at
    // the start of a line the space before the character after it (#5111), leading the
    // paragraph's; the rest wait for a selection.
    let ranges = type_ranges(s, p, C, |text, a| match step {
        Step::Kerning => edit::caret_kerning_target(text, a).map(|(r, _)| (r.start, r.end)),
        Step::Leading => {
            let para = edit::paragraph_at(text, a);
            Some((para.start, para.end))
        }
        _ => None,
    })?;
    // At a caret, the kerning stepped: (whether it is the space before the character, its value).
    let mut caret_kerning = Vec::with_capacity(ranges.len());
    for &(id, a, b, caret) in &ranges {
        let value = match caret {
            Some(c) if matches!(step, Step::Kerning) => {
                let t = text_ref(s, id)?;
                if edit::caret_kerning_target(&t.plain_text(), c).is_some_and(|(_, before)| before) {
                    Some((true, edit::style_at(&t.runs, a + 1).kerning_before))
                } else {
                    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
                    Some((false, effective_kerning(vectorcraft_text::FontDb::global(), &t, &lay, a, b)))
                }
            }
            _ => None,
        };
        caret_kerning.push(value);
    }
    if !ranges.is_empty() {
        s.edit("Character", |d, _| {
            for (range_index, &(id, a, b, _)) in ranges.iter().enumerate() {
                let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
                let points = if matches!(step, Step::Size | Step::Leading | Step::BaselineShift) {
                    t.style_scale().ok_or_else(|| bad(C, "text transform is collapsed or unrepresentable"))?.points
                } else {
                    1.0
                };
                let mut runs = edit::slice_runs(&t.runs, a, b);
                // Auto leading steps from the leading its paragraph's Justification › Auto Leading
                // sets, so each run covers one paragraph and knows which.
                let mut paras = vec![];
                if matches!(step, Step::Leading) {
                    let plain = t.plain_text();
                    let mut para = plain.get(..a).map_or(0, |s| s.bytes().filter(|&c| c == b'\n').count());
                    let mut split = Vec::with_capacity(runs.len());
                    for run in runs {
                        if run.inline.is_some() || !run.text.contains('\n') {
                            paras.push(para);
                            para += run.text.bytes().filter(|&c| c == b'\n').count();
                            split.push(run);
                            continue;
                        }
                        for piece in run.text.split_inclusive('\n') {
                            paras.push(para);
                            para += usize::from(piece.ends_with('\n'));
                            split.push(TextRun::new(piece, run.style.clone()));
                        }
                    }
                    runs = split;
                }
                for (i, run) in runs.iter_mut().enumerate() {
                    let st = &mut run.style;
                    match step {
                        Step::Size => st.size = super::typecmd::local_type_value(t, st.size * points + inc, (0.1, 1296.0), false, C)?,
                        Step::Leading => {
                            // With Auto leading the step starts from the leading the lines are set with:
                            // the paragraph's Auto Leading share of the em size the font height reference
                            // gives the characters. An inline graphic keeps its size.
                            let em = if run.inline.is_some() { st.size } else { vectorcraft_text::FontDb::global().em_size(st, t.vertical) };
                            let leading = t.para_at(paras.get(i).copied().unwrap_or(0)).effective_leading(&CharStyle { size: em, ..st.clone() });
                            st.leading = Some(super::typecmd::local_type_value(t, leading * points + inc, (0.1, 5000.0), false, C)?);
                        }
                        Step::Tracking => st.tracking = (st.tracking + inc).clamp(-1000.0, 10000.0),
                        Step::Kerning => match caret_kerning.get(range_index).copied().flatten() {
                            Some((true, current)) => st.kerning_before = (current + inc).clamp(-1000.0, 10000.0),
                            caret => {
                                let current = caret.map_or_else(|| st.kerning.unwrap_or(0.0), |(_, v)| v);
                                st.kerning = Some((current + inc).clamp(-1000.0, 10000.0));
                            }
                        },
                        Step::BaselineShift => {
                            st.baseline_shift = super::typecmd::local_type_value(t, st.baseline_shift * points + inc, (-1296.0, 1296.0), false, C)?;
                        }
                    }
                }
                edit::replace_range_styled(&mut t.runs, a, b, &runs);
                // With Block on, the step goes to the frame's line gap.
                match runs.first().filter(|_| matches!(step, Step::Leading)) {
                    Some(first) => super::typecmd::refresh_with_leading(t, a, first.style.leading),
                    None => refresh_bounds(t),
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "ids": ranges.iter().map(|(id, ..)| id.0).collect::<Vec<_>>() }))
}

/// Cmd/Ctrl+Alt+Q: tracking 0 and manual kerning cleared in the type objects in
/// `ids`, else in the Type tool's selected text, else in every selected type object. At a caret,
/// only the kerning there changes, as Alt+←/→ in horizontal type or Alt+↓/↑ in vertical type kerns
/// there: of the character before it, or at the start of a line the space before the character
/// after it ([`edit::caret_kerning_target`]). The automatic method remains selected.
fn reset_tracking(s: &mut Session, p: &Value) -> Result<Value> {
    let ranges = type_ranges(s, p, "type.resetTracking", |text, a| edit::caret_kerning_target(text, a).map(|(r, _)| (r.start, r.end)))?;
    if !ranges.is_empty() {
        s.edit("Reset Tracking and Kerning", |d, _| {
            for &(id, a, b, caret) in &ranges {
                let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
                let before = caret.and_then(|c| edit::caret_kerning_target(&t.plain_text(), c)).map(|(_, before)| before);
                edit::style_range(&mut t.runs, a, b, |st| match before {
                    Some(true) => st.kerning_before = 0.0,
                    Some(false) => st.kerning = None,
                    None => {
                        st.kerning = None;
                        st.kerning_before = 0.0;
                        st.tracking = 0.0;
                    }
                });
                refresh_bounds(t);
            }
            Ok(())
        })?;
    }
    Ok(json!({ "ids": ranges.iter().map(|(id, ..)| id.0).collect::<Vec<_>>() }))
}

/// Cmd/Ctrl+Shift+X: horizontal scale 100% (the Character panel's value, which includes the
/// object's own transform) in the type objects in `ids`, else in the Type tool's selected text,
/// else in every selected type object. At a caret the command leaves the text as it is.
fn reset_horizontal_scale(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.resetHorizontalScale";
    let ranges = type_ranges(s, p, C, |_, _| None)?;
    if !ranges.is_empty() {
        s.edit("Reset Horizontal Scale", |d, _| {
            for &(id, a, b, _) in &ranges {
                let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
                let h_scale = super::typecmd::local_type_value(t, 100.0, (1.0, 10000.0), true, C)?;
                edit::style_range(&mut t.runs, a, b, |st| st.h_scale = h_scale);
                refresh_bounds(t);
            }
            Ok(())
        })?;
    }
    Ok(json!({ "ids": ranges.iter().map(|(id, ..)| id.0).collect::<Vec<_>>() }))
}

/// Tracking (1/1000 em) that makes the first paragraph of `t` exactly `target` wide, if it fits
/// on one line at all.
fn headline_tracking(t: &TextObject, target: f64) -> Option<f64> {
    let plain = t.plain_text();
    let end = plain.find('\n').unwrap_or(plain.len());
    if end == 0 {
        return None;
    }
    let head = edit::slice_runs(&t.runs, 0, end);
    let measure = |tr: f64| {
        let mut h = TextObject {
            vertical: t.vertical,
            kind: TextKind::Point,
            xf: Affine::IDENTITY,
            runs: head.clone(),
            // Ruby over the counted part; the layout clamps it to `head`.
            ruby: t.ruby.clone(),
            para: Default::default(),
            paras: Vec::new(),
            first_para_continues: false,
            first_para_lead: None,
            polytonic_ends: Default::default(),
            area: Default::default(),
            path_effect: Default::default(),
            path_align: Default::default(),
            path_spacing: 0.0,
            dynamic_text: false,
            wrap: Vec::new(),
            optical_margin: false,
            anti_alias: Default::default(),
            system_layout: t.system_layout,
            fractional_widths: t.fractional_widths,
            whole_width: t.whole_width,
            list_count: 0,
            file_fonts: None,
            placed_composite_fonts: None,
            source_lines: None,
            cap_height_lines: false,
            source_spacing: None,
            list_level_counts: Vec::new(),
            type_path_paint: None,
            fitted: None,
            cached_bounds: None,
            cached_baselines: Vec::new(),
            cached_ink: None,
            cached_fit: None,
        };
        // The headline is spaced as the whole text is.
        if let Some(spacing) = t.source_spacing_in_use() {
            h.keep_source_spacing(spacing.optical.clone(), spacing.separate);
        }
        for r in &mut h.runs {
            r.style.tracking = tr;
        }
        let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &h);
        l.lines.first().map_or(0.0, |li| li.x1 - li.x0)
    };
    // Width is linear in tracking: w(tr) = w0 + tr * slope.
    let (w0, w1) = (measure(0.0), measure(100.0));
    let slope = (w1 - w0) / 100.0;
    if slope <= 1e-9 {
        return None;
    }
    // A hair under the target so the line doesn't wrap.
    Some(((target - w0) / slope - 0.05).clamp(-1000.0, 10000.0))
}

/// Why `type.fitHeadline` is off, or refused, for objects that are not area type.
const NO_AREA_TYPE: &str = "select area type";

/// `type.fitHeadline` is enabled while area type itself is selected: it does not look into groups.
fn has_selected_area_type(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let found = st.selection.objects.iter().any(|id| area_text(st.doc.node(*id)).is_some());
    if found { Ok(()) } else { Err(NO_AREA_TYPE.into()) }
}

fn fit_headline(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.fitHeadline";
    let ids: Vec<NodeId> = {
        let st = s.doc()?;
        targets(s, p)?.into_iter().filter(|id| area_text(st.doc.node(*id)).is_some()).collect()
    };
    if ids.is_empty() {
        return Err(bad(C, NO_AREA_TYPE));
    }
    let mut applied = vec![];
    s.edit("Fit Headline", |d, _| {
        for id in &ids {
            let Some(t) = text_mut(d, *id) else { continue };
            let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            let Some(first) = lay.lines.first() else { continue };
            let target = first.avail.1 - first.avail.0;
            let Some(tr) = headline_tracking(t, target) else { continue };
            let end = t.plain_text().find('\n').unwrap_or(t.plain_text().len());
            edit::style_range(&mut t.runs, 0, end, |st| st.tracking = tr);
            refresh_bounds(t);
            applied.push(tr);
        }
        Ok(())
    })?;
    Ok(json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "tracking": applied}))
}

fn discard_empty(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.discardEmpty";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    if edit::runs_len(&text_ref(s, id)?.runs) > 0 {
        return Ok(json!({"removed": false}));
    }
    // The newest step whose document lacks the text created it: when the document now is that one
    // plus the text (and its id), roll back to it without a trace. Intervening identity edits
    // keep their history even when the palette's final values match the earlier snapshot. When a
    // script run emptied the text, the discard joins the run's step, so Undo gives the text back.
    let st = s.doc_mut()?;
    let first = st.undo_group.as_ref().and_then(|group| group.first.as_ref());
    let run_step = st.history.undo.last().filter(|e| e.label == crate::script::STEP_LABEL);
    let joins_run = first.zip(run_step).is_some_and(|(first, e)| std::sync::Arc::ptr_eq(&e.doc, first));
    if st.interaction.is_none()
        && !joins_run
        && let Some(k) = st.history.undo.iter().rposition(|e| e.doc.node_uncached(id).is_none())
        && let Some(created) = st.history.undo.get(k)
        && st.history.undo[k..].iter().all(|e| e.swatch_edits.is_empty())
    {
        let mut now = (*st.doc).clone();
        let mut before = (*created.doc).clone();
        before.alloc_id();
        if now.remove(id).is_ok() && now == before {
            let previous_next_id = st.doc.peek_next_id();
            st.doc = created.doc.clone();
            st.take_freed_svg_source_targets(previous_next_id);
            st.history.undo.truncate(k);
            st.history.clear_redo(None);
            st.prune_bookmarks();
            st.selection.prune(&st.doc);
            super::globaledit::follow_history(st);
            st.revision += 1;
            st.rollbacks += 1;
            return Ok(json!({"removed": true}));
        }
    }
    s.edit("Discard Empty Type", |d, _| d.remove(id).map(|_| ()).map_err(|_| EngineError::NoNode(id)))?;
    Ok(json!({"removed": true}))
}
