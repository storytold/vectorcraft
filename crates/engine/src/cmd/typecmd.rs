//! Type menu: Create Outlines, and the Character/Paragraph panel setters (`text.setText`,
//! `text.setStyle`).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use craft_geom::{Affine, PathData, Vec2};
use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{
    Appearance, AppearanceItem, AreaFit, AreaOptions, ChangedMasks, Document, FirstBaseline, FirstBaselineMeasure, Justify, Node, NodeId, NodeKind,
    PerspectiveAttachment, RubyAlign, RubyPosition, RubySpan, TextObject,
};
use vectorcraft_flatten::own_paint::{PaintScope, outlines_add_shapes};

use super::edit::selected_roots;
use super::expand::{LEFT_AS_THEY_ARE, before_changing, report_left_because};
use super::faces::KeptFaces;
use super::flatten::Clips;
use super::oncanvas::{holding, on_canvas, stored_offset};
use super::pathops::{drop_copied_attributes, length_given, number_given, shape_node, stand_in_once, with_trim_param};
use super::textwrap_results::{append_warning, fit_made_wraps, note_dropped, take_joinable_wrap, warn_dropped, with_dropped};
use super::typemenu::{has_selected_text, has_selected_text_kind};
use super::{
    CommandSpec, EngineError, Result, Session, bad, cmd, color_value, f64_req, has_doc, has_selection, in_range, index, index_opt, number_or,
    object_param, ok, param_in, switch_or, targets, text_param,
};
use crate::session::{each_text_in, each_text_in_trees, each_text_where, each_text_with, has_text_where};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "type.orientation.vertical",
            "Vertical",
            ["Type", "Orientation"],
            None,
            "{ids?|id?} set vertical writing for the selected type and every frame of its threads; no undo step when every object is already vertical → {vertical, ids}",
            has_selected_text,
            |s, p| orientation(s, p, true)
        ),
        cmd!(
            "type.orientation.horizontal",
            "Horizontal",
            ["Type", "Orientation"],
            None,
            "{ids?|id?} set horizontal writing for the selected type and every frame of its threads; no undo step when every object is already horizontal → {vertical, ids}",
            has_selected_text,
            |s, p| orientation(s, p, false)
        ),
        cmd!(
            "type.createOutlines",
            "Create Outlines",
            ["Type"],
            Some("Cmd+Shift+O"),
            "{trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} convert the selected text to groups of compound paths (one per glyph); on type scaled unevenly, sheared or flattened, each glyph's stroke becomes a filled path over it, shaped as the canvas strokes it; the type object's own fills and strokes (not its characters') go on paths of its whole outline, below or above the glyphs as its Characters row places them; the group keeps the object's transparency, opacity mask and effects, once, and retains the type's hidden and locked states; frame paint becomes a path behind the glyphs; type that clips a group or layer goes on clipping by its letters alone or, with visible geometry effects of its own, by paths of the letters of its runs, without its bars, that paint nothing and keep the type's id and its effects live on non-projected type (in perspective and not outlined on its plane: by the region those effects make), what it paints (bars, strokes and frame included) becoming art of that group or layer. Clipping type stays editable when the geometry effects needed for its painted outlines cannot be applied in full; when geometry effects on a group in the clipping path or on the clipping group or layer itself reshape the type, its outlines are one path per run of characters, without its bars; geometry effects on the clipping container still use the clipping region as their reference box after the frame or stroke is separated; and a live object in a clipping path that holds type becomes a path of the region it clips to if every consumed text has complete ruby layout (refused, left editable, when the live object makes too many objects); type without glyphs or frame paint goes, except that type that clips becomes an empty clipping path; perspective text with stored frame paint is refused until detached; type on a perspective plane is outlined as drawn on the plane, its visible geometry effects applied (then one path per run of characters) and its hidden ones dropped, and stays attached to it (with a visible 3D effect: its flat outlines, the effect live), and is refused, left editable, when the type object's geometry effects are too complex to apply in full or their plug-in fails, is missing or is turned off, or when the art of an inline graphic they reshape cannot be made in full; a frame of threaded text leaves its thread with the text it shows; a dimension whose label is outlined becomes a plain group of its art; type that a Repeater fills becomes one path of its letters in place, with its id and the paint of its first character that has an outline; if that text has visible geometry effects, expand them first when the text is in perspective or the conversion would omit paint or parts. Where the outlines hold more than the letters (frame paint, the strokes of unevenly scaled type, color glyphs), the own fills and strokes of a group or layer around the type become paths among its members first; where they can't, the type stays, and the command fails when no other type is outlined. So does type in an object with a 3D effect whose faces would change: type in more than one fill or stroke, type with inline graphics, color glyphs or a painted frame or type path, and under an effect that builds solids type with its own fills and strokes both below and above its characters → {ids, leftLive?: [the type that stays for that], warning?: a stroke outline was too complex to trim, type stayed for the paint of a group or the faces of a 3D effect around it, outlines lost the type's text wrap options because wrapping text around them would take too much work, or text that a Repeater fills lost other paint or parts, joined by \"; \", warningDetails?: with type left, or lost options, paint or parts, the same warnings as separate strings}",
            create_outlines_enabled,
            create_outlines
        ),
        cmd!(
            "type.scaleTextAttributes",
            "Scale Text Attributes",
            ["Type"],
            None,
            "{ids?|id?} bake each selected type object's transform scale into its character sizes (leading, baseline shift and horizontal scale included), its paragraphs' indents, tab stops and spacing, and its area or path options, leaving rotation and position in the affine. Vertical type, type on a path, area type with an inset, and type with inline graphics, a Character Rotation (other than 180°) or Optical kerning take the vertical scale into their sizes and keep any uneven stretch in the affine. Whole-point advances (Fractional Widths off, System Layout) keep the width they are drawn at. The strokes, pattern tiles and placed gradients of characters keep the size they are drawn at; under an uneven scale a stroke takes the mean of the two scales, and a placed conic, diamond or freeform gradient takes the nearest placement, as object.scale gives an object's own. Under an uneven scale a gradient fitted to the type gets a placement of its own where it is drawn if fitting it again would reshape it, and later text edits do not refit it; on type that draws nothing, such as empty type, it stays fitted. A bake that cannot preserve a character contour is refused for that object. An error when no selected type has a scale its attributes can take → {ids, changed, skipped?: [{id, reason}], warning?}",
            scale_text_attributes_enabled,
            scale_text_attributes
        ),
        cmd!(
            "type.opticalMarginAlignment",
            "Optical Margin Alignment",
            ["Type"],
            None,
            "{ids?|id?, on?: bool} turn Optical Margin Alignment on or off for the selected type and every frame of its threads (on omitted: the opposite of the first object's setting): in every paragraph of point and area type, quotation marks, hyphens, full stops and commas at a line's start or end hang wholly outside the margin there; asterisks, tildes, ellipses, en and em dashes, colons and semicolons hang by half; and A, V, W, Y, v, w and y hang by a tenth of their advance; a left-aligned line hangs at its left margin, a right-aligned line hangs at its right margin, and centered and justified lines hang at both; Auto aligns a right-to-left line at its right; type on a path hangs at the start bracket when its line is placed there, hangs at the end bracket when the line is placed there, and hangs at both when it is centered; no undo step when every object already has the setting → {on, ids}",
            has_selected_text,
            optical_margin_alignment
        ),
        cmd!(
            "type.systemLayout",
            "System Layout",
            [],
            None,
            "{on?: bool} turn System Layout on or off for the document (on omitted: the opposite of the document's setting) and every text object in it. On, each character that takes any space advances by a whole number of points, at least one, so small type does not run together; a character with no width stays at none. Off (the default, and what a document from before it reads as), spacing uses fractions of a point. New point, area and path type inherits the document's setting. No undo step when the document and every text object already have the setting → {on}",
            has_doc,
            system_layout
        ),
        cmd!(
            "type.fractionalWidths",
            "Fractional Widths",
            [],
            None,
            "{ids?|id?, on?: bool} turn Fractional Widths on or off for the selected type and every frame of its threads (on omitted: the opposite of the first object's setting). On (the default, and what a document from before it reads as), spacing between characters uses fractions of a point. Off, each character that takes any space advances by a whole number of points, at least one, so small type does not run together; a character with no width stays at none. The setting is the whole type object, not a range of characters. No undo step when every object already has the setting → {on, ids}",
            has_selected_text,
            fractional_widths
        ),
        cmd!(
            "text.setText",
            "Set Text",
            [],
            None,
            "{id?|ids?, text} replace the contents of text objects (keeps the first run's style); no undo step when no object changes (each already has the text in one style, every paragraph with the first one's attributes, and no ruby) → {ids, overflow?: [id…] (area type and type on a path whose text no longer fits; left out when all fits)}",
            has_doc,
            set_text
        ),
        cmd!(
            "text.areaOptions",
            "Area Type Options…",
            ["Type"],
            None,
            "{ids?|id?, width?, height?: pt 1..100000, rows?, columns? (whole numbers 1..100), gutter?: pt (gutter, rowGutter, inset and firstBaselineMin: 0..10000; a number outside its range is an error, except a size or length that one of the frames has already, which every frame of the call then gets; between rows and columns), rowGutter?: pt|null (between rows when it differs from gutter, which is then between columns; gutter given alone sets both; the reply gives the rows' gutter either way), inset?: pt, firstBaseline?: ascent|capHeight|xHeight|leading|emBoxHeight|fixed|fontAscent|fontEmBoxHeight (what the first line sets at the top of the type area inside the inset, the largest on the line: ascent, the top of the letter d in each character's font and size, whether or not the line has a d; emBoxHeight, the top of the em box, which is an ideograph's cell or, in a font without one, half the sum of one em and the cap height above the baseline; fontAscent, the ascent the font gives; fontEmBoxHeight, as emBoxHeight, but 0.88 em in a font without that cell; type whose document names no measure reports these two for ascent and emBoxHeight, and vertical type is laid out with them), firstBaselineMeasure?: letters (the journal's step of a call that set ascent or emBoxHeight has it; a saved step without it sets fontAscent or fontEmBoxHeight), firstBaselineMin?: pt (the least distance from that top to the first baseline; with fixed, the distance), verticalAlign?: top|center|bottom|justify, flow?: columns|rows (Text Flow: down each column's rows, then across, the default; or across each row's columns, then down), fit?: none|autoHeight|shrinkText|block, fitMinPercent?: 10..100, wordGap?: % 0..1000, lineGap?: pt -1296..1296, keepOwnSize?: bool (true in the journal's step of a call that kept a size past its limit because the frame had it, so a replay keeps it too while one of the frames has it), …the keys of its own reply (it can be passed back; the values it only reports are ignored)} set the selected area type's options (each frame takes the options given over its own and keeps the rest; fit resolves against each frame's own; options that change nothing add no undo step); width and height size the type area from its top-left corner, along the type's own axes, and the text reflows at its size (with fit autoHeight, Auto Size, the frame's height follows the text after every edit and height is ignored; setting the height by hand turns it off); fit shrinkText scales overflowing text down (size, leading, baseline shift) by the largest factor down to fitMinPercent % (default 50) that makes it fit; fit block is Dynamic Text's Block, as type.dynamicText sets it (in place of Auto Size and Shrink Text to Fit; threaded frames are refused; another fit turns it off, keeping the sizes it wrote), and wordGap and lineGap set its gaps (kept while Block is off; out of range is an error; a leading change on the text also sets lineGap, as type.dynamicText says) (none given: query) → the first object's options, plus wordGap and lineGap, overflow (the text doesn't fit its frame) and fitScale (Shrink Text's factor, 1 unshrunk)",
            |s| has_selected_text_kind(s, |kinds| kinds.area, "select area type (text in a frame)"),
            area_options
        ),
        cmd!(
            "text.reshapeArea",
            "Reshape Type Area",
            [],
            None,
            "{id, anchors: [[subpath, anchor]…], dx, dy, drawn?: bool (false; true: (dx, dy) is a move on the canvas, as in path.moveAnchors), guides?: [dx, dy] (the selected ruler guides move by this offset on the canvas too, in the same step; without it they stay)} or {items: [{id, anchors}…], dx, dy, drawn?, guides?} move anchors of area type's frame (the type area) by dx, dy points, with their handles; the text reflows at its size, through its thread too (what Direct Selection does dragging a frame corner or edge, or the frame anchors its marquee selected, and the arrow keys nudging those); with items, every listed frame moves in one step; no undo step when no frame or guide changes (every offset 0)",
            has_doc,
            reshape_area
        ),
        cmd!(
            "text.reshapePath",
            "Reshape Type Path",
            [],
            None,
            "{id, anchors: [[subpath, anchor]…], dx, dy, drawn?: bool (false; true: (dx, dy) is a move on the canvas, as in path.moveAnchors)} move anchors of type on a path's path by dx, dy points, with their handles; the start and end brackets keep their fractions of the path and the text reflows along it (what Direct Selection does dragging an anchor of the path); no undo step when the path does not change (dx and dy both 0)",
            has_doc,
            |s, p| on_canvas(s, p, "text.reshapePath", reshape_path)
        ),
        cmd!(
            "text.setPathHandle",
            "Move Type Path Handle",
            [],
            None,
            "{id, subpath?, anchor, which: \"in\"|\"out\", x, y, independent?: bool, symmetric?: bool, proportional?: bool, drawn?: bool (false; true: as in path.moveAnchor)} move a direction handle of an anchor of type on a path's path to (x, y), as path.setHandle moves a path's (independent: that side only, the anchor becomes a corner; symmetric: mirror the other handle about the anchor without changing its kind, except at an open end of the path; proportional: keep the handle on its line, at the point nearest (x, y), and scale the other along its own by the same factor; no two of the three can be true; all default false); the start and end brackets keep their fractions of the path and the text reflows along it (what Direct Selection does dragging a handle of the path); no undo step when the handle is already there and the path does not change",
            has_doc,
            |s, p| on_canvas(s, p, "text.setPathHandle", set_path_handle)
        ),
        cmd!(
            "text.fitHeadline",
            "Fit Headline",
            ["Type"],
            None,
            "{ids?|id?} track the first line of area type so it fills the frame width; no undo step when the first line already has that tracking → {tracking}",
            |s| has_selected_text_kind(s, |kinds| kinds.area, "select area type whose first line can fit its frame"),
            fit_headline
        ),
        cmd!(
            "text.setStyle",
            "Character",
            [],
            None,
            "{ids?|id?, font?, style? (font alone: the style is kept when the new family has it, else its closest), size?: pt 0.1..1296 (outside it: an error), leading?: pt 0.1..5000|\"auto\" (any other value, null included, is an error), keepLineGap?: bool = false (true: Dynamic Text (Block) keeps the frame's line gap, as Reset Panel does), tracking?: 1/1000 em -1000..10000 (outside it: an error), justify?: \"auto\" (the start of each paragraph's direction)|\"left\"|\"center\"|\"right\"|\"justifyLeft\"|\"justifyCenter\"|\"justifyRight\"|\"justifyAll\", keepPosition?: bool = false (with justify, true: point type moves so the longest of all its lines stays where it is, instead of staying on its anchor; the other attributes of the call change the type about its anchor first; area type and type on a path are only aligned; the keepPointTypeInPlace preference is not read here), fill?: colour|\"none\", stroke?: colour|\"none\" (characters without a stroke weight get 1 pt; #rrggbbaa and #rgba are refused in both), keepModel?: bool (fill and stroke, as paint.setFill), strokeWidth?: pt 0..1000 (the character stroke's weight, in document points as stroke.set), features?: [\"dlig\", \"-liga\", \"salt=2\", …] OpenType (swsh, ss01–ss20, salt, titl, pnum, lnum, sups, subs, numr, dnom and aalt take the font's alternate number as `tag=N`, N 0–65535: \"salt=2\" draws the second alternate of each glyph that has one, \"salt\" is \"salt=1\", \"-salt\" and \"salt=0\" are off; \"hkna\" is H or V Style, kana in the font's forms for the writing direction, shaped as `vkna` in vertical type, and \"ital\" is Roman Italics, half-width alphanumerics in the font's italic forms, both on or off only), featureChanges?: [\"tnum\", \"-onum\", \"salt=2\", …] (OpenType features turned on, or with - off, on top of each character's own, a value replacing the feature's last one; its other features are kept), start?: byte, end?: byte, typeSelection?: bool = false (as text.setFormat)} (size/leading are document points after object scaling; on area type with Dynamic Text (Block) on, a leading change sets the frame's line gap (text.areaOptions lineGap) to the new leading less the size of the first character changed, within -1296..1296 pt, so every line spreads or tightens by the change, unless keepLineGap is true; with a range: the character attributes style that range and justify the paragraphs it touches; without: all the text; no undo step when no character, paragraph or graph label style changes) → {ids, overflow?: [id…] (area type and type on a path whose text no longer fits; left out when all fits), fontChanged?: bool (with font: whether any characters, or empty text, took that family; false when they had it already, whatever their style, or when Missing Glyph Protection kept some in their earlier font and the new font draws none of the others), warning?: text (the font or style set isn't available: its type is drawn in the fallback font or the family's closest style), warningDetails?: [each warning by itself]}",
            has_doc,
            set_style
        ),
        cmd!(
            "type.ruby",
            "Ruby…",
            [],
            None,
            "{ids?|id?, start?: byte, end?: byte, text?: reading, position?: above|below (vertical type: right|left), align?: start|center|end, size?: 1–100 (percent of the base text's size, default 50), overhang?: bool (default true), optionsOnly?: bool (set only the options given, on the readings the range touches, and no reading), remove?: bool, typeSelection?: bool = false (as text.setFormat)} set the ruby (furigana) over the selected text's bytes in `start..end` (without them: all its text): the reading over the base characters, above them in horizontal type and right of them in vertical type; `remove` takes the ruby off the range instead; with `optionsOnly`, every reading the range touches keeps its reading and its range and takes the options given, so two that overlap stay apart (it takes no `text` and no `remove`); no undo step when the ruby does not change (the same reading and options again, `remove` where there is none, or no reading under the range) → {ids, ruby: [{start, end, text, position, align, sizePercent, overhang}…] (the first object's ruby)}",
            has_selected_text,
            ruby
        ),
    ]
}

/// Type › Type Orientation: set vertical or horizontal writing on every selected text object and
/// every frame of their threads, in one undo step (none when nothing changes).
fn orientation(s: &mut Session, p: &Value, vertical: bool) -> Result<Value> {
    let ids = super::threads::with_threads(&s.doc()?.doc, &text_targets(s, p, "Text Orientation")?);
    // When every object already has the orientation, the document and its undo history stay as they are.
    super::colorcmds::edit_if_changed(s, "Text Orientation", |_, d| {
        let mut changed = false;
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else {
                return Err(EngineError::NoNode(*id));
            };
            if t.vertical != vertical {
                t.vertical = vertical;
                refresh_bounds(t);
                changed = true;
            }
        }
        Ok(((), changed))
    })?;
    Ok(json!({"vertical": vertical, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
}

/// Type › Optical Margin Alignment: set `on` (without it, the opposite of the first object's
/// setting) on every selected text object and every frame of their threads, in one undo step
/// (none when nothing changes).
fn optical_margin_alignment(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = super::threads::with_threads(&s.doc()?.doc, &text_targets(s, p, "Optical Margin Alignment")?);
    let first = ids.first().and_then(|id| match s.doc().ok()?.doc.node(*id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t.optical_margin),
        _ => None,
    });
    let on = switch_or(p, "on", !first.unwrap_or(false), "type.opticalMarginAlignment")?;
    // When every object already has the setting, the document and its undo history stay as they are.
    super::colorcmds::edit_if_changed(s, "Optical Margin Alignment", |_, d| {
        let mut changed = false;
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else {
                return Err(EngineError::NoNode(*id));
            };
            if t.optical_margin != on {
                t.optical_margin = on;
                refresh_bounds(t);
                changed = true;
            }
        }
        Ok(((), changed))
    })?;
    Ok(json!({"on": on, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
}

/// Character panel menu › System Layout: set `on` (without it, the opposite of the document's
/// setting) on the document and every text object, in one undo step (none when nothing changes).
/// Off is the default.
fn system_layout(s: &mut Session, p: &Value) -> Result<Value> {
    let current = s.doc()?.doc.setup.system_layout;
    let on = switch_or(p, "on", !current, "type.systemLayout")?;
    // When the document and every text object already have the setting, the document and its undo
    // history stay as they are.
    super::colorcmds::edit_if_changed(s, "System Layout", |_, d| {
        let mut changed = d.setup.system_layout != on;
        d.setup.system_layout = on;
        let mut ids = vec![];
        d.walk(|n| {
            if matches!(&n.kind, NodeKind::Text(t) if t.system_layout != on) {
                ids.push(n.id);
            }
        });
        for id in ids {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else {
                continue;
            };
            t.set_whole_widths(on, t.fractional_widths);
            refresh_bounds(t);
            changed = true;
        }
        Ok(((), changed))
    })?;
    Ok(json!({ "on": on }))
}

/// Character panel menu › Fractional Widths: set `on` (without it, the opposite of the first
/// object's setting) on every selected text object and every frame of their threads, in one undo
/// step (none when nothing changes). On is the default.
fn fractional_widths(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = super::threads::with_threads(&s.doc()?.doc, &text_targets(s, p, "Fractional Widths")?);
    let first = ids.first().and_then(|id| match s.doc().ok()?.doc.node(*id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t.fractional_widths),
        _ => None,
    });
    let on = switch_or(p, "on", !first.unwrap_or(true), "type.fractionalWidths")?;
    // When every object already has the setting, the document and its undo history stay as they are.
    super::colorcmds::edit_if_changed(s, "Fractional Widths", |_, d| {
        let mut changed = false;
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else {
                return Err(EngineError::NoNode(*id));
            };
            if t.fractional_widths != on {
                t.set_whole_widths(t.system_layout, on);
                refresh_bounds(t);
                changed = true;
            }
        }
        Ok(((), changed))
    })?;
    Ok(json!({"on": on, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
}

/// Type › Ruby: set, re-option or remove the ruby (furigana) over a byte range of the selected type
/// in one undo step (none when nothing changes). Without `start`/`end` the range is all the text; a
/// new reading replaces the ruby over the range; `optionsOnly` sets the options given on every
/// reading the range touches, each keeping its reading and its range, so readings that overlap
/// stay apart. The reply lists the first object's ruby (start/end in bytes of its plain text).
fn ruby(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.ruby";
    let ids = text_targets(s, p, C)?;
    let range = TextRange::parse(p, C)?;
    let remove = switch_or(p, "remove", false, C)?;
    let reading = text_param(p, "text", C)?.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    // The four options are read once, as what the command gives: a new reading takes all of them
    // (the defaults for those left out), `optionsOnly` only those it gives, and the others of each
    // reading stay as they are.
    let position = match text_param(p, "position", C)?.map(str::to_ascii_lowercase).as_deref() {
        None => None,
        Some("above") | Some("right") => Some(RubyPosition::Above),
        Some("below") | Some("left") => Some(RubyPosition::Below),
        Some(_) => return Err(bad(C, "`position` is above or below")),
    };
    let align = match text_param(p, "align", C)?.map(str::to_ascii_lowercase).as_deref() {
        None => None,
        Some("center") | Some("centre") => Some(RubyAlign::Center),
        Some("start") | Some("left") | Some("top") => Some(RubyAlign::Start),
        Some("end") | Some("right") | Some("bottom") => Some(RubyAlign::End),
        Some(_) => return Err(bad(C, "`align` is start, center or end")),
    };
    let size = number_or(p, "size", 50.0, C)?;
    if !size.is_finite() || !(1.0..=100.0).contains(&size) {
        return Err(bad(C, "`size` is a percentage of the base text's size, 1 to 100"));
    }
    let overhang = switch_or(p, "overhang", true, C)?;
    // As the param helpers read them: a key that is left out or null is not given.
    let given = |key: &str| p.get(key).is_some_and(|v| !v.is_null());
    let options_only = switch_or(p, "optionsOnly", false, C)?;
    if options_only {
        if remove || reading.is_some() {
            return Err(bad(C, "`optionsOnly` takes no `text` or `remove`"));
        }
        if !["position", "align", "size", "overhang"].iter().any(|key| given(key)) {
            return Err(bad(C, "`optionsOnly` sets `position`, `align`, `size` or `overhang`"));
        }
    } else if !remove && reading.is_none() {
        return Err(bad(C, "give `text` (the reading) or `remove`"));
    }
    let mut first: Option<Value> = None;
    // The same reading again, or a removal where there is no ruby, is no undo step.
    edit_if_nodes_changed(s, "Ruby", &ids, |d| {
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else {
                return Err(EngineError::NoNode(*id));
            };
            let (a, b) = match range {
                Some(r) => r.bytes(t),
                None => (0, vectorcraft_text::edit::runs_len(&t.runs)),
            };
            // The options given, on every reading the range touches; else the ruby over the range
            // goes and a new reading takes its place.
            if options_only {
                // The options given, on every reading the range touches: each keeps its reading
                // and its range, so no reading goes and two that overlap stay apart.
                for r in t.ruby.iter_mut().filter(|r| r.start < b && a < r.end) {
                    if let Some(position) = position {
                        r.position = position;
                    }
                    if let Some(align) = align {
                        r.align = align;
                    }
                    if given("size") {
                        r.size_percent = size;
                    }
                    if given("overhang") {
                        r.overhang = overhang;
                    }
                }
            } else {
                t.ruby.retain(|r| r.end <= a || r.start >= b);
                if let Some(text) = &reading
                    && a < b
                {
                    let mut span = RubySpan::new(a, b, text.clone());
                    span.position = position.unwrap_or_default();
                    span.align = align.unwrap_or_default();
                    span.size_percent = if given("size") { size } else { 50.0 };
                    span.overhang = if given("overhang") { overhang } else { true };
                    t.ruby.push(span);
                }
            }
            t.normalize_ruby();
            refresh_bounds(t);
            if first.is_none() {
                first = Some(serde_json::to_value(&t.ruby).unwrap_or(Value::Null));
            }
        }
        Ok(((), false))
    })?;
    Ok(json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "ruby": first.unwrap_or(Value::Null)}))
}

/// The first character a style change over `a..b` of `t` reaches, with both ends on character
/// boundaries as [`vectorcraft_text::edit::style_range`] sets them; None when the range styles no
/// character (empty, or inside one character, in text that is not empty).
pub(crate) fn styled_start(t: &TextObject, a: usize, b: usize) -> Option<usize> {
    let plain = t.plain_text();
    let (a, b) = (vectorcraft_text::edit::floor_char(&plain, a), vectorcraft_text::edit::floor_char(&plain, b));
    (a != b || plain.is_empty()).then_some(a.min(b))
}

/// Recompute the layout bounds cache for the text among `ids` (and their descendants) that lacks
/// it. Pasted or imported type arrives without the cache (not serialized), so selection boxes, the
/// Transform panel and hit testing would fall back to [`TextObject::estimate_bounds`] (a rough
/// 0.55 em per character) until the text is edited — the box comes up short and alignment looks off.
/// Type in opacity-mask art is laid out too.
pub(crate) fn refresh_bounds_of(d: &mut Document, ids: &[NodeId]) {
    let paths = d.index_paths(ids.iter().copied());
    let holds = |id: &&NodeId| paths.get(*id).and_then(|p| d.node_at(p)).is_some_and(|n| has_text_where(n, &mut unmeasured));
    let holders: Vec<NodeId> = ids.iter().filter(holds).copied().collect();
    let mut masks = ChangedMasks::default();
    for id in holders {
        if let Some(n) = d.node_mut(id) {
            each_text_in(n, &mut masks, &mut unmeasured, &mut refresh_bounds);
        }
    }
}

/// Whether `t` lacks the layout caches, as type read from a file does.
fn unmeasured(t: &TextObject) -> bool {
    t.cached_bounds.is_none()
}

/// [`refresh_bounds_of`] for art that is in no layer: the type in `art` (a symbol's, a graph
/// design's, or an object of a pattern tile, opacity-mask art included) that lacks the layout
/// caches is laid out, its inline graphics at the sizes the symbols of `d` give them.
pub(crate) fn refresh_bounds_in(d: &Document, art: &mut Arc<Node>) {
    each_text_where(art, &mut unmeasured, &mut lay_out_in(d));
}

/// [`refresh_bounds_in`] for one tree of a pass over several, with `masks` for all of them.
pub(crate) fn refresh_bounds_in_with(d: &Document, art: &mut Arc<Node>, masks: &mut ChangedMasks) {
    each_text_with(art, masks, &mut unmeasured, &mut lay_out_in(d));
}

/// Lays out type with its inline graphics at the sizes the symbols of `d` give them.
fn lay_out_in(d: &Document) -> impl FnMut(&mut TextObject) {
    move |t: &mut TextObject| {
        d.resolve_text_inline(t);
        refresh_bounds(t);
    }
}

/// Lay out the type in the trees that `trees` runs its closure on, of `d` or drawn with its
/// symbols, that lacks the layout caches, for a caller in a [`Session::edit`]. Type is left out
/// when one of its inline graphics has yet to take its symbol's size: the end of the edit gives it
/// that size and lays the type out ([`super::inline::refresh`]).
pub(crate) fn refresh_bounds_but_inline(d: &mut Document, mut trees: impl FnMut(&mut Document, &mut dyn FnMut(&mut Arc<Node>))) {
    let mut names = std::collections::BTreeSet::new();
    let mut masks = ChangedMasks::default();
    trees(d, &mut |art| {
        each_text_with(art, &mut masks, &mut |t| unmeasured(t) && t.runs.iter().all(|r| r.inline.is_none()), &mut refresh_bounds);
        let mut note = |t: &TextObject| {
            if unmeasured(t) {
                names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.clone()));
            }
            false
        };
        has_text_where(art, &mut note);
    });
    if names.is_empty() {
        return;
    }
    let sizes = d.inline_art_bounds_for(names.iter().map(String::as_str));
    let sizes: std::collections::HashMap<String, _> = names.into_iter().zip(sizes).collect();
    let sized = |t: &TextObject| t.runs.iter().filter_map(|r| r.inline.as_ref()).all(|i| sizes.get(&i.symbol) == Some(&i.bounds));
    let mut masks = ChangedMasks::default();
    trees(d, &mut |art| each_text_with(art, &mut masks, &mut |t| unmeasured(t) && sized(t), &mut refresh_bounds));
}

/// Whether Block sizes the lines of `t`.
fn is_block(t: &TextObject) -> bool {
    t.dynamic_text && matches!(t.kind, vectorcraft_doc::TextKind::Area { .. })
}

/// Whether laying out `t` changes more than its caches: Auto Size fits its frame, Block its sizes.
fn fits_itself(t: &TextObject) -> bool {
    is_block(t) || auto_height_frame(t).is_some()
}

/// Whether `a` and `b` are the same art by `same` once the type in them that lacks the layout
/// caches is laid out, which can change more than the caches: Auto Size fits a frame, Block sizes
/// the lines, and the paragraph styles are matched to the paragraphs. Type is laid out only when
/// the art is the same but for what [`without_fit`] takes out. An inline graphic without a size
/// has the size that one of the same symbol in the other art has.
pub(crate) fn same_once_fitted<F>(a: &[Arc<Node>], b: &[Arc<Node>], same: F) -> bool
where
    F: Fn(&[Arc<Node>], &[Arc<Node>]) -> bool,
{
    let changed = |art: &[Arc<Node>], pick: &mut dyn FnMut(&TextObject) -> bool, act: &mut dyn FnMut(&mut TextObject)| {
        let mut art = art.to_vec();
        each_text_in_trees(&mut art, pick, act);
        art
    };
    let mut waits = |t: &TextObject| unmeasured(t) && (fits_itself(t) || !t.paras.is_empty());
    if !a.iter().chain(b).any(|n| has_text_where(n, &mut waits)) {
        return false;
    }
    let unfitted = |art: &[Arc<Node>]| changed(art, &mut |t| fits_itself(t) || !t.paras.is_empty(), &mut without_fit);
    if !same(&unfitted(a), &unfitted(b)) {
        return false;
    }
    let sizes = inline_sizes(a, b);
    let mut fit = |t: &mut TextObject| {
        if !fits_itself(t) {
            return t.normalize_paras();
        }
        for i in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
            i.bounds = i.bounds.or_else(|| sizes.get(&i.symbol).copied());
        }
        refresh_bounds(t);
    };
    let (a, b) = (changed(a, &mut waits, &mut fit), changed(b, &mut waits, &mut fit));
    same(&a, &b)
}

/// The sizes that the inline graphics in `a` and `b` have, by the symbol they show.
pub(crate) fn inline_sizes(a: &[Arc<Node>], b: &[Arc<Node>]) -> std::collections::HashMap<String, craft_geom::Rect> {
    let mut sizes = std::collections::HashMap::new();
    for n in a.iter().chain(b) {
        let mut note = |t: &TextObject| {
            sizes.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).filter_map(|i| Some((i.symbol.clone(), i.bounds?))));
            false
        };
        has_text_where(n, &mut note);
    }
    sizes
}

/// Take out of `t` what laying it out sets, to compare it without a layout: the top and height of
/// an Auto Size frame (scaling a frame about its top edge can round that edge), and with Block on
/// what `block_fit` writes into the characters (the sizes, the leading and the shifts and
/// gaps that follow the size) and the runs it splits at the lines. A glyph choice keeps a run
/// apart from the one before it, so it is taken out as well.
pub(crate) fn without_fit(t: &mut TextObject) {
    t.normalize_paras();
    if let Some(b) = auto_height_frame(t) {
        let frame = craft_geom::shapes::rectangle(craft_geom::Rect::new(b.x0, 0.0, b.x1, 1.0));
        t.kind = vectorcraft_doc::TextKind::Area { frame };
    }
    if is_block(t) {
        for r in &mut t.runs {
            let st = &mut r.style;
            (st.size, st.leading, st.glyph_alternate) = (0.0, None, None);
            (st.baseline_shift, st.tcy_up_down, st.tcy_left_right, st.warichu_gap) = (0.0, 0.0, 0.0, 0.0);
            if let Some(i) = &mut r.inline {
                i.baseline_shift = 0.0;
            }
        }
        vectorcraft_text::edit::normalize(&mut t.runs);
    }
}

/// `result` with `overflow: [id…]`: the area type and type on a path among `ids` whose text
/// doesn't fit (the red overflow "+"; its lines past the frame aren't drawn). Left out when all of
/// it fits. The commands that make type or change what it holds answer with it, so the call that
/// pushed text out of its frame says so itself.
pub(crate) fn with_overflow(s: &Session, ids: &[NodeId], mut result: Value) -> Value {
    let Ok(st) = s.doc() else { return result };
    let db = vectorcraft_text::FontDb::global();
    let fits = |t: &TextObject| matches!(t.kind, vectorcraft_doc::TextKind::Point) || !vectorcraft_text::layout(db, t).overflow;
    let over = |id: &&NodeId| matches!(st.doc.node(**id).map(|n| &n.kind), Some(NodeKind::Text(t)) if !fits(t));
    let over: Vec<u64> = ids.iter().filter(over).map(|i| i.0).collect();
    if !over.is_empty() {
        result["overflow"] = json!(over);
    }
    result
}

/// Adds `bounds` to the result of a command that made the type object `id`: the same
/// `{x, y, width, height}` box `document.inspect` reports for it (after `justify`, so a script can
/// place the new type without a helper object); `null` when it has none.
pub(crate) fn with_bounds(s: &Session, id: Option<NodeId>, mut result: Value) -> Value {
    let Ok(st) = s.doc() else { return result };
    let symbols = st.doc.symbol_boxes();
    let b = id.and_then(|i| st.doc.node(i)).and_then(|n| n.geometric_bounds_with(&symbols));
    result["bounds"] = crate::inspect::rect_json(b);
    result
}

/// The warning that Print gives for `ids`, area type and type on a path whose text doesn't fit
/// (as [`with_overflow`] finds it): the text past the end of their frames doesn't print. It names
/// the first 20 ids and counts the rest; `None` when `ids` is empty.
pub(crate) fn overflow_warning(ids: &[NodeId]) -> Option<String> {
    let (n, (list, more)) = (ids.len(), id_list(ids));
    Some(match (n, more) {
        (0, _) => return None,
        (1, _) => format!("{n} text object doesn't fit its frame: the text past the end of the frame doesn't print (id {list})"),
        (_, 0) => format!("{n} text objects don't fit their frames: the text past the end of each frame doesn't print (ids {list})"),
        _ => format!("{n} text objects don't fit their frames: the text past the end of each frame doesn't print (ids {list} and {more} more)"),
    })
}

/// [`overflow_warning`] as an export that draws type gives it: the text past the end of the frames
/// isn't drawn in the export.
pub(crate) fn export_overflow_warning(ids: &[NodeId]) -> Option<String> {
    let (n, (list, more)) = (ids.len(), id_list(ids));
    Some(match (n, more) {
        (0, _) => return None,
        (1, _) => format!("{n} text object doesn't fit its frame: the text past the end of the frame isn't drawn in the export (id {list})"),
        (_, 0) => format!("{n} text objects don't fit their frames: the text past the end of each frame isn't drawn in the export (ids {list})"),
        _ => format!(
            "{n} text objects don't fit their frames: the text past the end of each frame isn't drawn in the export (ids {list} and {more} more)"
        ),
    })
}

/// The warning of an export that crops to artboards about `ids`, type whose glyphs run over the
/// edge of an artboard it is drawn on (#3784): the part past the edge isn't drawn. It names the
/// first 20 ids and counts the rest; `None` when `ids` is empty.
pub(crate) fn export_edge_warning(ids: &[NodeId]) -> Option<String> {
    let (n, (list, more)) = (ids.len(), id_list(ids));
    Some(match (n, more) {
        (0, _) => return None,
        (1, _) => format!("{n} text object runs over the edge of its artboard: the part past the edge isn't drawn in the export (id {list})"),
        (_, 0) => {
            format!("{n} text objects run over the edges of their artboards: the parts past the edges aren't drawn in the export (ids {list})")
        }
        _ => format!(
            "{n} text objects run over the edges of their artboards: the parts past the edges aren't drawn in the export (ids {list} and {more} more)"
        ),
    })
}

/// The warning that type in `nodes`, art of `d` as it was read from a file, hides text that the file
/// shows ([`vectorcraft_text::thread::hiding_shown_text`]), measured in the fonts available now and
/// `d`'s own composite fonts; `None` when none does. `with_ids`: it names the text objects, for art
/// that keeps the ids it has in `d`. Art that is placed or pasted gets others.
pub(crate) fn hidden_text_warning<'a>(d: &Document, nodes: impl IntoIterator<Item = &'a Node>, with_ids: bool) -> Option<String> {
    let db = vectorcraft_text::FontDb::global();
    let _composites = db.lend_document_composite_fonts(&d.composite_fonts);
    let ids = vectorcraft_text::thread::hiding_shown_text(db, d, nodes);
    let note = vectorcraft_text::thread::hidden_text_note(ids.len())?;
    Some(match (with_ids, ids.len(), id_list(&ids)) {
        (false, ..) => note,
        (true, 1, (list, _)) => format!("{note} (id {list})"),
        (true, _, (list, 0)) => format!("{note} (ids {list})"),
        (true, _, (list, more)) => format!("{note} (ids {list} and {more} more)"),
    })
}

/// The first 20 of `ids`, and how many more there are.
fn id_list(ids: &[NodeId]) -> (String, usize) {
    const NAMED: usize = 20;
    let (named, rest) = ids.split_at(ids.len().min(NAMED));
    (named.iter().map(|i| i.0.to_string()).collect::<Vec<_>>().join(", "), rest.len())
}

/// Whether Create Outlines can convert the text in the selected roots.
pub fn can_create_outlines(s: &Session) -> bool {
    create_outlines_enabled(s).is_ok()
}

fn create_outlines_enabled(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let roots = selected_roots(s).map_err(|err| err.to_string())?;
    let st = s.doc().map_err(|err| err.to_string())?;
    let mut faces = KeptFaces::default();
    match outline_texts(&st.doc, &roots, &mut |d, n| faces.keeps_type(d, n, n.id)) {
        // The command tells why all the type stays.
        Err(EngineError::Other(message)) if message == NO_TEXT_TO_OUTLINE && !faces.is_empty() => Ok(()),
        texts => texts.map(drop).map_err(|err| err.to_string()),
    }
}

const NO_TEXT_TO_OUTLINE: &str = "Create Outlines: select text objects";

/// The text Create Outlines can convert, without the type that `stays` picks. One incompatible frame blocks
/// the whole selection.
fn outline_texts(d: &Document, roots: &[NodeId], stays: StaysType) -> Result<Vec<NodeId>> {
    let mut texts = text_ids(d, roots);
    texts.retain(|id| d.node(*id).is_none_or(|n| !stays(d, n)));
    if texts.is_empty() {
        return Err(EngineError::Other(NO_TEXT_TO_OUTLINE.into()));
    }
    if texts.iter().any(|id| {
        d.node(*id).is_some_and(|n| n.extras().perspective.is_some() && matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.is_some()))
    }) {
        return Err(bad("type.createOutlines", "detach text with stored frame paint from perspective before creating outlines"));
    }
    Ok(texts)
}

const RUBY_LAYOUT_OMITTED: &str = "Create Outlines: Ruby readings were omitted by bounded layout; text was left editable";

fn require_complete_ruby_layout(layout: &vectorcraft_text::TextLayout) -> Result<()> {
    if layout.ruby_omitted { Err(EngineError::Other(RUBY_LAYOUT_OMITTED.into())) } else { Ok(()) }
}

const INCOMPLETE_PLANE_OUTLINES: &str = "Create Outlines: Perspective geometry effects could not be applied in full; text was left editable";
const INCOMPLETE_CLIPPING_OUTLINES: &str = "Create Outlines could not apply all clipping text effects. The text remains editable.";
const SELECT_LINKED_CLIPPING_TYPE: &str = "Select all the linked type in the clipping path to create outlines.";
const TOO_MANY_CLIPPING_OBJECTS: &str = "Create Outlines: the clipping path makes too many objects; text was left editable";
const INCOMPLETE_COMBINED_OUTLINES: &str =
    "Create Outlines: the letters are too many or too complex for the Pathfinder effect; text was left editable. Hide or remove the effect first.";

/// Expand propagates refusals when bounded layout or geometry would leave incomplete outlines.
pub(super) fn is_incomplete_outline_refusal(error: &EngineError) -> bool {
    const REFUSALS: [&str; 6] = [
        RUBY_LAYOUT_OMITTED,
        INCOMPLETE_PLANE_OUTLINES,
        INCOMPLETE_CLIPPING_OUTLINES,
        SELECT_LINKED_CLIPPING_TYPE,
        TOO_MANY_CLIPPING_OBJECTS,
        INCOMPLETE_COMBINED_OUTLINES,
    ];
    matches!(error, EngineError::Other(message) if REFUSALS.contains(&message.as_str()))
}

/// Text objects among `ids` and their descendants.
fn text_ids(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    text_ids_where(d, ids, |_| true)
}

/// The text objects among `ids` and their descendants that `keep` accepts, each once, in the order
/// they are found. All of `ids` are looked up in one walk of the tree.
fn text_ids_where(d: &Document, ids: &[NodeId], keep: impl Fn(&TextObject) -> bool) -> Vec<NodeId> {
    let paths = d.index_paths(ids.iter().copied());
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for id in ids {
        if let Some(n) = paths.get(id).and_then(|p| d.node_at(p)) {
            n.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind
                    && keep(t)
                    && seen.insert(c.id)
                {
                    out.push(c.id);
                }
            });
        }
    }
    out
}

fn scale_text_attributes_enabled(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let ids = text_ids(&st.doc, &st.selection.objects);
    if ids.iter().any(|id| {
        st.doc.node(*id).is_some_and(|n| {
            let NodeKind::Text(t) = &n.kind else { return false };
            t.style_scale().is_some_and(|sc| (sc.points - 1.0).abs() > 1e-12 || (sc.horizontal - 1.0).abs() > 1e-12)
        })
    }) {
        Ok(())
    } else {
        Err("Scale Text Attributes: selected type has no scale to bake".into())
    }
}

fn scale_text_attributes(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.scaleTextAttributes";
    let ids = text_targets(s, p, C)?;
    let (changed, skipped) = s.edit("Scale Text Attributes", |d, _| {
        let mut n = 0usize;
        let mut skipped = Vec::new();
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|node| &mut node.kind) else { continue };
            // The box that fitted character gradients are measured on, and whether anything draws in it.
            if t.ink().is_none() {
                let (lay, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
                t.cached_bounds = Some(lay.bounds);
                t.cached_ink = Some((lay.bounds, ink));
                t.cache_fit(lay.fit_scale);
            }
            match t.try_scale_text_attributes() {
                Ok(true) => {
                    refresh_bounds(t);
                    n += 1;
                }
                Ok(false) => {}
                Err(reason) => skipped.push((id.0, reason)),
            }
        }
        if n == 0 {
            let reason =
                skipped.first().map_or("Scale Text Attributes: selected type has no scale that its attributes can take", |(_, reason)| *reason);
            return Err(EngineError::Other(reason.into()));
        }
        Ok((n, skipped))
    })?;
    Ok(with_contour_scale_warning(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "changed": changed }), &skipped))
}

/// Report the text whose character contour prevented a scale bake during a partial edit.
pub(crate) fn with_contour_scale_warning(mut result: Value, skipped: &[(u64, &'static str)]) -> Value {
    if !skipped.is_empty() {
        result["warning"] = json!("Some text was skipped because scaling could not preserve its character contour.");
        result["skipped"] = json!(skipped.iter().map(|(id, reason)| json!({ "id": id, "reason": reason })).collect::<Vec<_>>());
    }
    result
}

/// A path (or compound path) of `outline`, a piece of the outline of type `n` (`t`) in text space,
/// painted as run `run` and placed in the document as the canvas paints it ([`paint_run_piece`]:
/// unplaced gradients fitted to `bounds`, the layout's bounds, stroke weights scaled by the type's
/// transform), followed by a path (or compound path) filled with the run's stroke when the type's
/// transform is not a similarity; empty when the piece has no path. The path of a run with a stroke, its
/// own or that of a group around the type, is the outline that the stroke follows
/// ([`type_outline`](vectorcraft_render::effects::type_outline)).
fn type_piece(d: &mut Document, n: &Node, t: &TextObject, bounds: kurbo::Rect, run: usize, outline: &kurbo::BezPath) -> Vec<Node> {
    let st = t.runs.get(run).map(|r| r.style.clone()).unwrap_or_else(|| t.first_style());
    let around = vectorcraft_render::effects::TypeOnOnePath::is_stroked();
    let stroked = around || st.has_stroke() || (n.extras().hidden_text_strokes && st.stroke_width > 0.0);
    let path = PathData::from_bezpath(&vectorcraft_render::effects::type_outline(outline, stroked));
    if path.is_empty() {
        return vec![];
    }
    let mut node = shape_node(d, path, None);
    let stroke = vectorcraft_render::effects::paint_run_piece(n, &mut node, (run, &st), bounds, t.xf);
    let mut out = vec![node];
    if let Some(s) = stroke
        && let Some(path) = s.path_data()
    {
        let mut filled = shape_node(d, path.clone(), None);
        filled.appearance = s.appearance.clone();
        out.push(filled);
    }
    out
}

/// Is this type drawn through its perspective projection when it is outlined?
fn outline_on_plane(n: &mut Node) -> bool {
    // Edit Text shows type in perspective flat; its outlines go on the plane.
    if let Some(a) = n.extras_if_any().and_then(|e| e.perspective.as_deref_mut()) {
        a.editing = false;
    }
    n.projection().is_some() && !vectorcraft_render::effects::has_solid(n) && !vectorcraft_render::effects::has_revolve(n)
}

/// Reject projected outline preparation that leaves a character stroke incomplete.
fn complete_plane_strokes<T>(prepare: impl FnOnce() -> T) -> Result<T> {
    vectorcraft_render::effects::try_live_outlines(prepare).map_err(|_| EngineError::Other(INCOMPLETE_PLANE_OUTLINES.into()))
}

/// `outlines`, the flat outlines of type `n`, reshaped on its perspective plane
/// ([`vectorcraft_render::effects::reshape_type_checked`]). Its inline graphics stay symbol
/// instances while the type's geometry effects are all Transform effects, which place an instance
/// as they move its letters; any other geometry effect bends them, so they become their art
/// reshaped with the letters, as the canvas draws them. Type in a clipping path (`clipping`) has no
/// graphics in `outlines` ([`outline_children`]), and its color glyphs give their outlines in place
/// of their art, so only its glyphs give the clipping region. `holder` holds the type.
/// The group keeps the type's name, transparency, opacity mask, raster effects and plane
/// attachment. Returns an error when reshaping fails, its geometry effects cannot be applied in
/// full, or a limit leaves the art of an inline graphic out. A member with a 3D effect in Rendered
/// mode in a reshaped graphic gives its image, or its shaded faces with `faces`
/// ([`super::flatten::with_three_d_art`]).
fn outlines_on_plane(d: &mut Document, holder: Option<NodeId>, n: &Node, outlines: &Node, clipping: bool, faces: bool) -> Result<Node> {
    use vectorcraft_render::effects;

    let incomplete = || EngineError::Other(INCOMPLETE_PLANE_OUTLINES.into());
    let has_instances = outlines.children().into_iter().flatten().any(|c| matches!(c.kind, NodeKind::SymbolInstance { .. }));
    let reshape_inline_art = has_instances && bends_inline_graphics(n);
    let runs = if !reshape_inline_art && effects::has_geometry(&n.appearance.effects) {
        let clip = || effects::outlining_clip_in(d, holder, || effects::clipping_text_runs(n));
        complete_plane_strokes(|| if clipping { clip() } else { effects::outline_text_to_paint(n) })?
    } else {
        None
    };
    let mut g = if reshape_inline_art {
        super::flatten::with_three_d_art(faces, || effects::reshape_type_with_inline_art_checked(d, n)).ok_or_else(incomplete)?
    } else if let Some(mut runs) = runs {
        let mut letters = effects::reshape_type_checked(Some(d), n, &runs).ok_or_else(incomplete)?;
        let instances: Vec<_> =
            outlines.children().into_iter().flatten().filter(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })).cloned().collect();
        if !instances.is_empty() {
            let children = runs.children_mut().ok_or_else(incomplete)?;
            // The upper appearance rows paint over the inline graphics.
            let at = children.len() - effects::pieces_of_rows(children, n.appearance.split_contents().1);
            children.splice(at..at, instances);
            let placed = effects::reshape_type_checked(Some(d), n, &runs).ok_or_else(incomplete)?;
            if letters.geometric_bounds().is_none() && effects::outer_effects(n).len() != n.appearance.effects.len() {
                // Without letters, only the graphics have copies, which carry raster effects of
                // their own.
                letters = placed;
            } else {
                take_instances(&mut letters, &placed);
            }
        }
        letters
    } else {
        effects::reshape_type_checked(Some(d), n, outlines).ok_or_else(incomplete)?
    };
    g.extras_mut().type_outlines = true;
    g.set_clipping_path(n.is_clipping_path());
    // Bake random Transform effects on fills and strokes with the original ids of the type and
    // the symbols' art as seeds.
    bake_random_transforms(d, &mut g)?;
    if reshape_inline_art {
        reid_inline_art(d, &mut g)?;
        // The art becomes objects of the document, which does not save the mark.
        effects::unmark_inlines(&mut g);
    }
    // The copies of raised members in inline graphics keep their marks only inside an operation.
    effects::settle_raised_copies(&mut g);
    effects::fresh_ids(d, &mut g, &mut std::collections::HashSet::from([n.id]));
    g.extras_mut().perspective = plane_attachment(n);
    d.adopt_pixels(&mut g);
    Ok(g)
}

/// Check that the visible geometry effects of every shown type on a perspective plane in the
/// clipping path of live object `live` apply in full, before the region of that live object
/// replaces it and its type.
fn validate_live_clip_plane_outlines(d: &Document, live: NodeId) -> Result<()> {
    use vectorcraft_render::effects;

    let mut texts = vec![];
    if let Some(n) = d.node(live) {
        region_texts(n, &mut texts);
    }
    for id in texts {
        let Some(n) = d.node(id).filter(|n| effects::has_geometry(&n.appearance.effects)) else { continue };
        let mut n = n.clone();
        if outline_on_plane(&mut n) {
            complete_plane_strokes(|| effects::outline_text(&n))?
                .and_then(|outlines| effects::reshape_type_checked(Some(d), &n, &outlines))
                .ok_or_else(|| EngineError::Other(INCOMPLETE_PLANE_OUTLINES.into()))?;
        }
    }
    Ok(())
}

/// The type in `n` that gives shapes to the region `n` clips to, as [`Node::clip_outline`] walks
/// it: shown members only, and of a clip group its clipping path alone.
fn region_texts(n: &Node, out: &mut Vec<NodeId>) {
    match &n.kind {
        NodeKind::Text(_) => out.push(n.id),
        NodeKind::Group { clip: true, .. } => {
            if let Some(c) = n.clipping_path() {
                region_texts(c, out);
            }
        }
        _ => {
            for c in n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible) {
                region_texts(c, out);
            }
        }
    }
}

/// The attachment to the perspective plane of type `n` for art already drawn on that plane.
fn plane_attachment(n: &Node) -> Option<Box<PerspectiveAttachment>> {
    let plane = n.extras().perspective.as_deref().filter(|a| !a.plane.is_empty());
    plane.map(|a| Box::new(PerspectiveAttachment::new(&a.plane, a.depth)))
}

/// The region that type `n` in a clipping path clips to, as a path with `id` (an empty one when it
/// clips everything away), attached to the perspective plane of the type.
fn region_path(n: &Node, id: NodeId) -> Node {
    let mut path = vectorcraft_render::effects::clip_region_path(n).unwrap_or_else(|| {
        let empty = Node::path(id, PathData::default(), Appearance::default());
        Node { name: n.name.clone(), ..empty }
    });
    path.id = id;
    path.set_clipping_path(n.is_clipping_path());
    path.extras_mut().perspective = plane_attachment(n);
    path
}

/// Clear the fills, strokes, frame paint, transparency and effects of clipping type `n`,
/// including its characters' fills and strokes.
fn without_paint(n: &Node) -> Node {
    let mut m = Node { opacity: 1.0, blend: Default::default(), isolate: false, knockout_shape: false, appearance: Default::default(), ..n.clone() };
    m.extras_mut().mask = None;
    if let NodeKind::Text(t) = &mut m.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke) = (Paint::None, Paint::None);
        }
    }
    m
}

/// Glyph path `n` without fills, strokes, transparency or effects, as a piece of the region that
/// type clips to.
fn unpainted(n: Node) -> Arc<Node> {
    Arc::new(without_paint(&n))
}

/// Insert the reshaped instances among matching siblings. When copies join into one path,
/// append the instances in walk order.
fn take_instances(letters: &mut Node, placed: &Node) {
    let (Some(children), Some(placed_children)) = (letters.children_mut(), placed.children()) else { return };
    if placed_children.iter().filter(|c| !matches!(c.kind, NodeKind::SymbolInstance { .. })).count() == children.len() {
        for (i, c) in placed_children.iter().enumerate() {
            if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                children.insert(i, c.clone());
            } else if matches!(children[i].kind, NodeKind::Group { .. }) && matches!(c.kind, NodeKind::Group { .. }) {
                take_instances(Arc::make_mut(&mut children[i]), c);
            }
        }
    } else {
        placed.walk(&mut |c| {
            if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                children.push(Arc::new(c.clone()));
            }
        });
    }
}

/// Does type `n` have a visible geometry effect other than Transform? Such an effect reshapes the
/// art of its inline graphics, which a symbol instance cannot show.
fn bends_inline_graphics(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && vectorcraft_render::effects::is_geometry(&e.id) && e.id != "distort.transform")
}

/// Give each inline graphic in `n` and all its art new ids after baking any remaining random
/// Transform effects, including those in opacity masks. [`INCOMPLETE_PLANE_OUTLINES`] when one of
/// them cannot be applied in full.
fn reid_inline_art(d: &mut Document, n: &mut Node) -> Result<()> {
    if n.extras().inline_art {
        let baked = vectorcraft_render::effects::try_whole_effects(|| super::expand::bake_seeded(d, n));
        let art = baked.ok().flatten().ok_or_else(|| EngineError::Other(INCOMPLETE_PLANE_OUTLINES.into()))?;
        *n = d.reid_drawn(art);
        return Ok(());
    }
    for c in n.children_mut().into_iter().flatten() {
        if c.extras().inline_art || c.children().is_some() || c.extras().mask.is_some() {
            reid_inline_art(d, Arc::make_mut(c))?;
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        reid_inline_art(d, Arc::make_mut(&mut mask.art))?;
    }
    Ok(())
}

/// Apply the geometry effects of each path in `n` whose fills or strokes have a visible random
/// Transform effect, which draws the path by its id. [`INCOMPLETE_PLANE_OUTLINES`] when one of them
/// cannot be applied in full.
fn bake_random_transforms(d: &mut Document, n: &mut Node) -> Result<()> {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        if n.appearance.items.iter().any(|i| i.effects().iter().any(super::expand::seeded)) {
            let baked = vectorcraft_render::effects::try_whole_effects(|| vectorcraft_render::effects::bake_art(d, n));
            *n = baked.ok().flatten().ok_or_else(|| EngineError::Other(INCOMPLETE_PLANE_OUTLINES.into()))?;
        }
        return Ok(());
    }
    for c in n.children_mut().into_iter().flatten() {
        bake_random_transforms(d, Arc::make_mut(c))?;
    }
    Ok(())
}

fn create_outlines(s: &mut Session, p: &Value) -> Result<Value> {
    let mut faces = KeptFaces::default();
    let result = outline_type_except(s, p, &mut |d, n| faces.keeps_type(d, n, n.id), &mut vec![]);
    faces.report(result, NO_TEXT_TO_OUTLINE)
}

/// Whether a type object of the document stays type while others become outlines.
type StaysType<'a> = &'a mut dyn FnMut(&Document, &Node) -> bool;

/// `type.createOutlines` for the selected type that `stays` does not pick, with any glyph strokes that
/// require filled paths. `left` gets the type that stays because the own paint of a group around it does,
/// also with an error.
pub(super) fn outline_type_except(s: &mut Session, p: &Value, stays: StaysType, left: &mut Vec<NodeId>) -> Result<Value> {
    with_trim_param(s, p, "type.createOutlines", |s| {
        let roots = selected_roots(s)?;
        let texts = outline_texts(&s.doc()?.doc, &roots, stays)?;
        outline_selected_texts(s, roots, texts, left)
    })
}

/// Checks whether outlining type adds shapes to what a group paints.
pub(super) fn outlines_change_group_paint(d: &Document, n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    if d.stored_in_clipping_path(n.id) {
        return false;
    }
    outlines_add_shapes(n) || (t.runs.iter().any(|r| r.inline.is_some()) && bent_graphics_add_shapes(d, n))
}

/// Does the art that the inline graphics of type `n` become on its perspective plane ([`outlines_on_plane`])
/// have shapes? A graphic that becomes an image has none.
fn bent_graphics_add_shapes(d: &Document, n: &Node) -> bool {
    use vectorcraft_render::effects;

    let mut n = n.clone();
    if !bends_inline_graphics(&n) || !outline_on_plane(&mut n) {
        return false;
    }
    let faces = super::flatten::shows_faces(d, &n);
    let art = super::flatten::with_three_d_art(faces, || effects::reshape_type_with_inline_art_checked(d, &n));
    let mut shapes = false;
    if let Some(art) = art {
        art.walk(&mut |g| shapes |= g.extras().inline_art && effects::holds_shapes(g));
    }
    shapes
}

/// The type of `texts` to outline: all but the type whose outlines the own fills and strokes of a group around
/// it would paint in other shapes than the type ([`outlines_change_group_paint`]) and which can't become paths
/// first ([`before_changing`]). `left` gets that type: all of `texts` when it fails with
/// [`LEFT_AS_THEY_ARE`].
fn keep_painted_look(d: &mut Document, texts: Vec<NodeId>, left: &mut Vec<NodeId>) -> Result<Vec<NodeId>> {
    let changes = |id: &NodeId| PaintScope::of(d, *id).is_painted() && d.node(*id).is_some_and(|n| outlines_change_group_paint(d, n));
    let changed: Vec<NodeId> = texts.iter().copied().filter(changes).collect();
    if changed.is_empty() {
        return Ok(texts);
    }
    let split = before_changing(d, &texts, &changed);
    *left = texts;
    let (texts, stay) = split?;
    *left = stay;
    Ok(texts)
}

/// Outline projected type with visible object geometry effects before Expand Appearance can bake it.
/// Expand Appearance bakes the region of type in a clipping path itself, and the type that Create Outlines
/// leaves for the paint of a group around it. It leaves type that gives a 3D effect around it other faces
/// once outlined.
pub(super) fn outline_plane_effects(s: &mut Session) -> Result<()> {
    let roots = selected_roots(s)?;
    let d = &s.doc()?.doc;
    let mut texts: Vec<_> = text_ids(d, &roots).into_iter().filter(|id| d.node(*id).is_some_and(|n| outlined_on_plane_first(d, n))).collect();
    if !texts.is_empty() {
        let held = super::effectcmd::held_by_faces(d, &roots);
        texts.retain(|id| d.ancestry(*id).is_none_or(|around| !around.iter().any(|id| held.contains(id))));
    }
    if texts.is_empty() {
        return Ok(());
    }
    match outline_selected_texts(s, roots, texts, &mut vec![]) {
        Err(EngineError::Other(message)) if message == LEFT_AS_THEY_ARE => Ok(()),
        outlined => outlined.map(drop),
    }
}

/// Whether [`outline_plane_effects`] outlines `n`, also in an envelope.
pub(super) fn outlined_on_plane_first(d: &Document, n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.is_none())
        && vectorcraft_render::effects::has_geometry(&n.appearance.effects)
        && !super::flatten::in_clipping_path(d, n.id)
        && outline_on_plane(&mut n.clone())
}

/// Whether the first ancestor with visible geometry effects reshapes the run paths of clipping type.
/// The overlap of a plain group in the clipping path is measured before its own effects. The group or
/// layer that uses the clipping path, also one that is in another clipping path, and those around it
/// evaluate their members, including the clipping path.
fn clipping_ancestor_reshapes_runs(d: &Document, id: NodeId) -> bool {
    let mut child = id;
    while let Some(parent) = d.parent_of(child) {
        let Some(n) = d.node(parent) else { break };
        let clipping = super::flatten::in_clipping_path(d, parent);
        if !clipping && !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            break;
        }
        if vectorcraft_render::effects::has_geometry(&n.appearance.effects) {
            return !(clipping && !n.clips() && n.clips_by_overlap());
        }
        child = parent;
    }
    false
}

/// Replace live object `live`, in a clipping path that holds type `tid`, by the region it clips to,
/// since outlines would lay out its copies anew. An error when the geometry effects of type on a
/// perspective plane that shapes that region cannot be applied in full, and `None` when the live
/// object gives no region. An omitted ruby layout, or more objects than live evaluation makes, also
/// prevents replacing the live object; `work` is what the edit may still evaluate. Otherwise this
/// returns the id of the region.
fn outline_live_clip(d: &mut Document, tid: NodeId, live: NodeId, work: &mut super::flatten::LiveClipWork) -> Result<Option<NodeId>> {
    for id in text_ids_where(d, &[live], |t| !t.ruby.is_empty()) {
        let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { continue };
        require_complete_ruby_layout(&vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t))?;
    }
    validate_live_clip_plane_outlines(d, live)?;
    let region =
        super::flatten::outline_text_in_place(d, tid, work, &|_| false, &|_| {}).map_err(|_| EngineError::Other(TOO_MANY_CLIPPING_OBJECTS.into()))?;
    Ok(region.map(|region| {
        note_dropped(region.wrap_dropped);
        region.id
    }))
}

/// Replace clipping type `n`, which its own geometry effects do not reshape, by its run paths,
/// letters and separate stroke contours together, when geometry effects of a group around it or of
/// the clipping group or layer reshape them. `preserved` holds those paths when they were taken
/// before the type's paint was separated. Visible type whose paint became art (in `pieces`) clips
/// by its letters alone. The group keeps the type's name, transparency, opacity mask and
/// effects. The id of the group, or `None` when the type stays for the caller to outline.
fn outline_runs_in_place(d: &mut Document, n: &Node, pieces: &HashSet<NodeId>, preserved: Option<Node>) -> Result<Option<NodeId>> {
    let runs = preserved.or_else(|| {
        let reshapes = (!n.visible || !pieces.contains(&n.id)) && clipping_ancestor_reshapes_runs(d, n.id);
        let outline = || vectorcraft_render::effects::clipping_text_outline(n);
        reshapes.then(|| vectorcraft_render::effects::outlining_clip_in(d, d.parent_of(n.id), outline)).flatten()
    });
    let Some(runs) = runs.filter(|runs| runs.children().is_some_and(|children| !children.is_empty())) else { return Ok(None) };
    let runs = d.reid(&runs);
    let (mut g, wrap_dropped) = super::flatten::carry_with_wrap(d, n, runs, true);
    note_dropped(take_joinable_wrap(&mut g, n) || wrap_dropped);
    (g.visible, g.locked) = (n.visible, n.locked);
    g.extras_mut().perspective = plane_attachment(n);
    let gid = g.id;
    let (par, idx, _) = d.position(n.id).ok_or(EngineError::NoNode(n.id))?;
    d.remove(n.id)?;
    d.insert(par, idx, g)?;
    Ok(Some(gid))
}

/// Replace clipping type `n`, which its own geometry effects reshape, by the paths of its runs'
/// letters, without its bars and painting nothing, the shapes those effects reshape on the canvas.
/// The group takes `seed`, the id of the type its paint was separated from, which seeds random
/// effects, when no other object has it, and otherwise `n`'s id. It keeps the type's name,
/// visibility, lock, transparency, opacity mask and effects, live. Type without letters becomes an
/// empty path with them. `preserved` holds the run paths from before paint separation, including any
/// hidden strokes that an effect reads. Returns the replacement id.
fn outline_reshaped_clip_in_place(d: &mut Document, n: &Node, seed: NodeId, preserved: Option<Node>) -> Result<NodeId> {
    let runs = preserved.or_else(|| {
        let outline = || vectorcraft_render::effects::unpainted_clipping_text_runs(n, true);
        vectorcraft_render::effects::outlining_clip_in(d, d.parent_of(n.id), outline)
    });
    let runs = runs.filter(|runs| runs.children().is_some_and(|c| !c.is_empty()));
    let mut g = runs.map_or_else(|| Node::path(n.id, PathData::default(), Appearance::default()), |runs| d.reid(&runs));
    let (par, idx, _) = d.position(n.id).ok_or(EngineError::NoNode(n.id))?;
    d.remove(n.id)?;
    g.id = if d.node(seed).is_none() { seed } else { n.id };
    let (mut g, wrap_dropped) = super::flatten::carry_with_wrap(d, n, g, true);
    note_dropped(take_joinable_wrap(&mut g, n) || wrap_dropped);
    (g.visible, g.locked) = (n.visible, n.locked);
    let gid = g.id;
    d.insert(par, idx, g)?;
    Ok(gid)
}

/// [`outline_children`], or for type whose letters a Pathfinder effect combines
/// ([`Node::combines_letters`]) the shapes that effect leaves, as the canvas draws them. Type that draws
/// one solid in its own fills and strokes gives one path for it ([`one_solid`]). Returns an
/// error when the effect is past its limits.
fn outline_shapes(
    d: &mut Document,
    n: &Node,
    t: &TextObject,
    lay: &vectorcraft_text::TextLayout,
    letters: bool,
    clipping: bool,
) -> Result<Vec<Arc<Node>>> {
    use vectorcraft_render::effects;

    let combined = if !clipping && n.combines_letters() {
        let whole = effects::try_whole_effects(|| effects::outline_text_with_instances(d, n));
        whole.map_err(|_| EngineError::Other(INCOMPLETE_COMBINED_OUTLINES.into()))?
    } else {
        None
    };
    let Some(mut g) = combined else {
        let outlines = outline_children(d, n, t, lay, letters, clipping);
        return Ok(if clipping { outlines.children } else { one_solid(d, n, t, lay, outlines) });
    };
    // The frame of type on a perspective plane is not among its outlines.
    if n.extras().perspective.is_some()
        && let Some(frame) = n.type_path_shape()
        && let Some(children) = g.children_mut()
    {
        children.insert(0, Arc::new(frame));
    }
    effects::fresh_ids(d, &mut g, &mut HashSet::from([n.id]));
    d.adopt_pixels(&mut g);
    Ok(g.children_mut().map(std::mem::take).unwrap_or_default())
}

/// `outlines`, those of type `n` (`t`, laid out as `lay`), as the canvas builds a solid from them
/// for a 3D effect on the type itself: where the type has fills or strokes of its own, they paint one
/// solid of its painted frame and all of its characters, and the paints of the characters and the frame
/// don't show. The paths become that one path then, which has the type's own fills and strokes. It covers
/// the character strokes that became filled paths too. Inline graphics and color glyphs stay. The outlines
/// stay as they are where the 3D effect draws nothing, where all the characters are color glyphs, with
/// underline and strikethrough bars too, and beside an image, also one in the symbol of an inline graphic,
/// which leaves the effect on the group without solids.
fn one_solid(d: &mut Document, n: &Node, t: &TextObject, lay: &vectorcraft_text::TextLayout, outlines: TypeOutlines) -> Vec<Arc<Node>> {
    use vectorcraft_render::effects;

    let TypeOutlines { children, graphics, strokes } = outlines;
    let items = &n.appearance.items;
    let turns = n.appearance.effects.iter().any(|e| e.visible && (effects::is_three_d(&e.id) || effects::is_revolve(&e.id)));
    if !turns || !items.iter().any(effects::paints) || !super::effectcmd::draws_solids(d, n) {
        return children;
    }
    // Spaces and inline graphics have no outline either.
    let mut glyphs = lay.glyphs.iter().chain(&lay.ruby);
    let colored = glyphs.clone().any(|g| g.colour.is_some() || g.image.is_some());
    if colored && glyphs.all(|g| g.outline.elements().is_empty()) {
        return children;
    }
    let bars = vectorcraft_text::decorations(lay, vectorcraft_text::FontDb::global(), t);
    let all = effects::whole_type_outline_of(lay, &bars, items, &n.appearance);
    if all.is_empty() {
        return children;
    }
    let rows = all.rows(items);
    // Fills and strokes that need a path each share the one that the strokes follow.
    let outline = if let [(path, _)] = rows.as_slice() { *path } else { all.stroke() };
    let mut path = effects::painted_type_path(n).unwrap_or_default();
    path.subpaths.extend(PathData::from_bezpath(outline).transformed(t.xf).subpaths);
    for stroke in children.iter().filter(|c| strokes.contains(&c.id)) {
        // These paths are placed in the document already.
        stroke.walk(&mut |c| path.subpaths.extend(c.path_data().into_iter().flat_map(|area| area.subpaths.iter().cloned())));
    }
    let mut look = Appearance { items: items.clone(), ..Default::default() };
    look.pin_gradients(t.xf.transform_rect_bbox(lay.bounds));
    let mut joined: Vec<Arc<Node>> = children.iter().filter(|c| graphics.contains(&c.id)).cloned().collect();
    // Own fills and strokes that paint above the characters are above the inline graphics too.
    let above = n.appearance.split_contents().1.iter().any(effects::paints);
    let at = if above { joined.len() } else { 0 };
    joined.insert(at, Arc::new(Node::path(d.alloc_id(), path, look)));
    let mut group = Node::group(n.id, joined.clone());
    group.appearance.effects = n.appearance.effects.clone();
    if effects::takes_three_d_art(Some(d), &group) { joined } else { children }
}

/// The letters and ruby glyphs of `t`, laid out as `lay`, on one path that paints nothing, as clipping
/// type clips by them. `None` when a path for each letter covers the same area, which it doesn't where
/// letters whose contours run against each other overlap.
fn letters_on_one_path(d: &mut Document, t: &TextObject, lay: &vectorcraft_text::TextLayout) -> Option<Arc<Node>> {
    let mut paths = vectorcraft_render::effects::TypePaths::default();
    lay.glyphs.iter().chain(&lay.ruby).for_each(|g| paths.push(&g.outline, false));
    if paths.is_empty() || paths.letters_fill_alone() {
        return None;
    }
    let whole = PathData::from_bezpath(paths.fill()).transformed(t.xf);
    Some(unpainted(shape_node(d, whole, None)))
}

/// What [`outline_children`] makes of type.
#[derive(Default)]
struct TypeOutlines {
    /// The outlines from the bottom up.
    children: Vec<Arc<Node>>,
    /// The inline graphics and the art of the color glyphs among `children`.
    graphics: HashSet<NodeId>,
    /// The character strokes among `children` that became filled paths ([`type_piece`]).
    strokes: HashSet<NodeId>,
}

/// The outlines of type `n` (`t`, laid out as `lay`) in the order the canvas paints them: its
/// glyphs, inline graphics, colour glyphs, ruby, bars, the object's own fills and strokes and its
/// frame. With `letters`, a path per letter and ruby glyph, without paint, and nothing else, as a
/// region to clip by ([`letters_on_one_path`] where those paths cover more). Type in a clipping path
/// (`clipping`) gives no inline graphics and no frame.
fn outline_children(d: &mut Document, n: &Node, t: &TextObject, lay: &vectorcraft_text::TextLayout, letters: bool, clipping: bool) -> TypeOutlines {
    if letters && let Some(whole) = letters_on_one_path(d, t, lay) {
        return TypeOutlines { children: vec![whole], ..Default::default() };
    }
    let mut children = vec![];
    let (mut graphics, mut strokes) = (HashSet::new(), HashSet::new());
    // Where each run's glyphs end among `children`: the canvas paints a run's ruby with the
    // run, before the runs after it, so its outlines go there too.
    let mut run_end: std::collections::BTreeMap<usize, usize> = Default::default();
    for (gi, g) in lay.glyphs.iter().enumerate() {
        'glyph: {
            if letters {
                children.extend(type_piece(d, n, t, lay.bounds, g.run, &g.outline).into_iter().take(1).map(unpainted));
                break 'glyph;
            }
            // Inline graphics become instances of their symbols, in place.
            if let Some(ig) = lay.inlines.iter().find(|i| i.glyph == gi)
                && let Some(art) = t.runs.get(ig.run).and_then(|r| r.inline.as_ref())
            {
                // No part of a region: they would only widen the box its effects fit.
                if clipping {
                    break 'glyph;
                }
                let id = d.alloc_id();
                let placement = d.inline_placement(&art.symbol, t.xf * ig.xf);
                let instance = d.inline_instance(id, &art.symbol, placement);
                graphics.insert(instance.id);
                children.push(Arc::new(instance));
                break 'glyph;
            }
            // Colour bitmap glyphs (emoji) become embedded images, in place, their pixels
            // taken into the document: glyphs that show the same image share them.
            // COLR and SVG glyphs become their art, in place, with ids of the document's.
            if let Some(glyph) = g.placed_image_node(t.xf).or_else(|| g.placed_colour(t.xf)) {
                let glyph = d.reid(&glyph);
                graphics.insert(glyph.id);
                children.push(Arc::new(glyph));
                break 'glyph;
            }
            let piece = type_piece(d, n, t, lay.bounds, g.run, &g.outline);
            strokes.extend(piece.iter().skip(1).map(|stroke| stroke.id));
            children.extend(piece.into_iter().map(Arc::new));
        }
        run_end.insert(g.run, children.len());
    }
    // Ruby (furigana) glyphs, where the layout put them, in their base text's run's paint,
    // right after that run's glyphs, as the canvas draws them (colour glyphs in ruby draw
    // nothing there either).
    let mut ruby: Vec<(usize, Arc<Node>)> = vec![];
    for g in &lay.ruby {
        // After the glyphs of its run and of the runs before it.
        let at = run_end.range(..=g.run).map(|(_, end)| *end).max().unwrap_or(0);
        let piece = type_piece(d, n, t, lay.bounds, g.run, &g.outline);
        if letters {
            ruby.extend(piece.into_iter().take(1).map(|node| (at, unpainted(node))));
        } else {
            strokes.extend(piece.iter().skip(1).map(|stroke| stroke.id));
            ruby.extend(piece.into_iter().map(|node| (at, Arc::new(node))));
        }
    }
    ruby.sort_by_key(|(at, _)| *at);
    let mut ruby = ruby.into_iter().peekable();
    let mut placed = Vec::with_capacity(children.len() + ruby.len());
    for (i, c) in children.into_iter().enumerate() {
        while let Some((_, r)) = ruby.next_if(|(at, _)| *at == i) {
            placed.push(r);
        }
        placed.push(c);
    }
    placed.extend(ruby.map(|(_, r)| r));
    let mut children = placed;
    if letters {
        return TypeOutlines { children, ..Default::default() };
    }
    // Underline and strikethrough bars become paths of their run's paint too (#847).
    let bars = vectorcraft_text::decorations(lay, vectorcraft_text::FontDb::global(), t);
    for (run, bar) in &bars {
        let piece = type_piece(d, n, t, lay.bounds, *run, bar);
        strokes.extend(piece.iter().skip(1).map(|stroke| stroke.id));
        children.extend(piece.into_iter().map(Arc::new));
    }
    // The object's own fills and strokes (not its characters') paint the whole outline:
    // those below the Characters row under the characters, the others over them, with
    // their unplaced gradients fixed to the layout's bounds in the document.
    if !n.appearance.items.is_empty() {
        let (below, above) = n.appearance.split_contents();
        let tb = t.xf.transform_rect_bbox(lay.bounds);
        let one_path = clipping || vectorcraft_render::effects::outlines_as_one_path(n);
        let holder = d.parent_of(n.id);
        let mut whole = |items: &[AppearanceItem]| -> Vec<Arc<Node>> {
            // An Outline Stroke effect around the type takes strokes that show nothing too.
            let outline = || vectorcraft_render::effects::whole_type_outline_of(lay, &bars, items, &n.appearance);
            let all = vectorcraft_render::effects::outlining_clip_in(d, holder, outline);
            if all.is_empty() {
                return vec![];
            }
            let mut ap = Appearance { items: items.to_vec(), ..Default::default() };
            ap.pin_gradients(tb);
            // Past the limit on copies, the fills and strokes share the path that strokes follow.
            let one_path = one_path || !vectorcraft_render::effects::take_row_copies(&all, &[&ap.items]);
            let rows = if one_path { vec![(all.stroke(), ap.items.as_slice())] } else { all.rows(&ap.items) };
            let piece = |(path, items): (&kurbo::BezPath, &[AppearanceItem])| {
                let ap = Appearance { items: items.to_vec(), ..Default::default() };
                Arc::new(Node::path(d.alloc_id(), PathData::from_bezpath(path).transformed(t.xf), ap))
            };
            rows.into_iter().map(piece).collect()
        };
        if !below.is_empty() {
            children.splice(0..0, whole(below));
        }
        if !above.is_empty() {
            children.extend(whole(above));
        }
    }
    if !clipping && let Some(mut path) = n.type_path_shape() {
        path.id = d.alloc_id();
        children.insert(0, Arc::new(path));
    }
    TypeOutlines { children, graphics, strokes }
}

/// Give `piece`, a part of `text` as it is separated, the attributes of `text` when it is `owner`, and
/// take them off it when it is not.
fn give_attributes_to_owner(piece: &mut Node, text: &Node, owner: NodeId) {
    if piece.id == owner {
        stand_in_once(piece, text);
    } else {
        drop_copied_attributes(piece, text);
    }
}

fn clipping_piece_error(error: super::flatten::SeparateClippingPiecesError, on_plane: bool) -> EngineError {
    use super::flatten::SeparateClippingPiecesError::{IncompleteEffect, KeepLinkedPaint};
    let message = match error {
        KeepLinkedPaint => SELECT_LINKED_CLIPPING_TYPE,
        IncompleteEffect if on_plane => INCOMPLETE_PLANE_OUTLINES,
        IncompleteEffect => INCOMPLETE_CLIPPING_OUTLINES,
    };
    EngineError::Other(message.into())
}

/// The objects among `art` that hold no type.
fn art_without_type(d: &Document, mut art: Vec<NodeId>) -> Vec<NodeId> {
    art.retain(|id| {
        let mut outlines = true;
        if let Some(n) = d.node(*id) {
            n.walk(&mut |c| outlines &= !matches!(c.kind, NodeKind::Text(_)));
        }
        outlines
    });
    art
}

/// Type `n`, whose paint is now art of its own, goes on clipping unpainted as object `clip`. With
/// geometry effects of its own (`reshaped`), off a plane, it keeps them for its run paths to carry live.
/// Its visible Crop Marks are part of that paint ([`Node::clip_paint`]), so it does not keep those.
fn clip_unpainted(d: &mut Document, n: &Node, clip: NodeId, reshaped: bool, on_plane: bool) -> Result<()> {
    let unpainted = if !reshaped {
        without_paint(n)
    } else if !on_plane && n.projection().is_none() {
        // An Outline Stroke effect goes on taking the settings of the type's strokes, and a live-effect
        // plug-in is still given the type's own fills and strokes.
        let mut hidden = n.only_fills().only_strokes();
        let items = std::mem::take(&mut hidden.appearance.items);
        let mut unpainted = without_paint(&hidden);
        (unpainted.appearance.items, unpainted.appearance.effects) = (items, n.appearance.effects.clone());
        unpainted.appearance.effects.retain(|e| !e.visible || e.id != vectorcraft_render::effects::CROP_MARKS);
        // A saved document does not have the paints of the characters, so they do not shape the type here.
        unpainted.extras_mut().hidden_text_paints.clear();
        unpainted
    } else {
        return Ok(());
    };
    *d.node_mut(clip).ok_or(EngineError::NoNode(n.id))? = Node { id: clip, ..unpainted };
    Ok(())
}

/// The run paths that take the place of object `clip`, which type `n` clips by once its paint is art of
/// its own, for the effects that reshape them: those of a group around the type (`preserve`), or its own
/// off a plane (`reshaped`). `None` when the type goes on clipping by its letters.
fn separated_clip_runs(d: &Document, n: &Node, clip: NodeId, preserve: bool, reshaped: bool) -> Option<Node> {
    use vectorcraft_render::effects;

    let holder = d.parent_of(clip);
    if preserve {
        return effects::outlining_clip_in(d, holder, || effects::clipping_text_outline(n));
    }
    if !reshaped || n.projection().is_some() {
        return None;
    }
    // Visible type gives an Outline Stroke effect around it the outside of its letters, at the default stroke width.
    effects::outlining_clip_in(d, holder, || effects::unpainted_clipping_text_runs(n, !n.visible))
}

/// Outline the text in the selected roots and report any omitted parts, paint, or wrap options.
/// `left` as for [`outline_type_except`].
fn outline_selected_texts(s: &mut Session, roots: Vec<NodeId>, texts: Vec<NodeId>, left: &mut Vec<NodeId>) -> Result<Value> {
    let ((ids, boundary_parts_dropped), wrap_dropped) = with_dropped(|| outline_in_one_step(s, roots, texts, left))?;
    let mut reply = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
    if boundary_parts_dropped {
        append_warning(&mut reply, REPEATER_OUTLINE_OMISSIONS);
    }
    report_left_because(&mut reply, left, LEFT_AS_THEY_ARE);
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

const REPEATER_OUTLINE_OMISSIONS: &str =
    "The text that a Repeater fills became one path with the paint of its first character that has an outline. Other paint and parts were left out.";
const REPEATER_OUTLINE_EFFECTS: &str = "Expand the effects of the text that a Repeater fills before creating outlines.";

/// Outline Repeater boundary text as one path with the paint of its first character that has an outline.
/// Return whether any paint or parts were omitted, or `None` for other text and in a live object of a clipping path,
/// which becomes the region it clips to ([`outline_live_clip`]).
fn outline_filled_type(d: &mut Document, id: NodeId) -> Result<Option<bool>> {
    let Some(mut letters) = super::repeater::boundary_letters(d, id) else { return Ok(None) };
    if matches!(super::flatten::clips_by(d, id), Clips::Part { live: Some(_), .. }) {
        return Ok(None);
    }
    let Some(n) = d.node(id).cloned() else { return Ok(None) };
    let NodeKind::Text(t) = &n.kind else { return Ok(None) };
    let reshaped = vectorcraft_render::effects::has_geometry(&n.appearance.effects);
    if reshaped && n.projection().is_some() {
        return Err(EngineError::Other(REPEATER_OUTLINE_EFFECTS.into()));
    }
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    require_complete_ruby_layout(&lay)?;
    let mut glyphs = lay.glyphs.iter().chain(&lay.ruby).filter_map(|g| type_piece(d, &n, t, lay.bounds, g.run, &g.outline).into_iter().next());
    let kept = glyphs.next().map_or(0, |first| {
        letters.appearance.items = first.appearance.items.clone();
        1 + glyphs.filter(|piece| piece.appearance.items == letters.appearance.items).count()
    });
    let dropped = outline_children(d, &n, t, &lay, false, false).children.len() != kept;
    if reshaped && dropped {
        return Err(EngineError::Other(REPEATER_OUTLINE_EFFECTS.into()));
    }
    if let Some(plane) = plane_attachment(&n) {
        letters.extras_mut().perspective = Some(plane);
    }
    note_dropped(letters.take_text_wrap(&n));
    letters.stand_in_for(&n);
    if let Some(boundary) = d.node_mut(id) {
        *boundary = letters;
    }
    Ok(Some(dropped))
}

/// Mark object `id` and each object around it that is the clipping path of its clip by its place alone
/// ([`Node::set_clipping_path`]). The outlines that take the place of a clipping path take its mark, and
/// an edit releases a clip whose clipping path is replaced by an object without one.
fn mark_clipping_paths_around(d: &mut Document, id: NodeId) {
    let around = d.ancestry(id).unwrap_or_default();
    let unmarked = |holder: NodeId, path: NodeId| d.node(holder).zip(d.node(path)).is_some_and(|(h, p)| !p.is_clipping_path() && h.clips_by(p));
    let paths: Vec<NodeId> = around.iter().zip(around.iter().skip(1)).filter(|(h, p)| unmarked(**h, **p)).map(|(_, p)| *p).collect();
    for path in paths {
        if let Some(n) = d.node_mut(path) {
            n.set_clipping_path(true);
        }
    }
}

/// Outline text in one undo step and keep other roots selected.
/// Return the outline IDs and whether any Repeater boundary paint or parts were omitted. `left` as for
/// [`outline_type_except`].
fn outline_in_one_step(s: &mut Session, roots: Vec<NodeId>, texts: Vec<NodeId>, left: &mut Vec<NodeId>) -> Result<(Vec<NodeId>, bool)> {
    let around = texts.clone();
    let outline = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<(Vec<NodeId>, bool)> {
        // Outlining a graph's labels does not move or scale its plot at the next redraw.
        let graphs = super::graph::graphs_holding(d, &texts);
        let before = d.clone();
        let measured = !super::dimension::reached(d, &roots).is_empty();
        let ended = super::dimension::end_links(d, &roots);
        let texts = keep_painted_look(d, texts, left)?;
        let threaded = super::threads::frames(d);
        // The type that a Repeater fills becomes its outlines in place, and stays selected.
        let (mut out, mut boundary_parts_dropped, mut others) = (vec![], false, vec![]);
        for id in texts {
            if let Some(dropped) = outline_filled_type(d, id)? {
                out.push(id);
                boundary_parts_dropped |= dropped;
            } else {
                others.push(id);
            }
        }
        let texts = others;
        let mut new_sel: Vec<NodeId> = roots.iter().copied().filter(|r| !texts.contains(r)).collect();
        let mut selected: HashSet<NodeId> = roots.iter().copied().collect();
        let mut pieces: HashSet<NodeId> = HashSet::new();
        let mut queued: HashSet<NodeId> = texts.iter().copied().collect();
        let mut queue: VecDeque<_> = texts.into_iter().map(|id| (id, id, None)).collect();
        let mut live_clips = super::flatten::LiveClipWork::default();
        while let Some((tid, seed, mut preserved_runs)) = queue.pop_front() {
            queued.remove(&tid);
            mark_clipping_paths_around(d, tid);
            let Some(n) = d.node_mut(tid) else { continue };
            let on_plane = outline_on_plane(n);
            let mut n = n.clone();
            let NodeKind::Text(t) = &n.kind else { continue };
            let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            require_complete_ruby_layout(&lay)?;
            let clips = super::flatten::clips_by(d, tid);
            // Outlines would lay out the copies of a live object in a clipping path anew: the
            // region it clips to takes its place.
            if let Clips::Part { live: Some(live), .. } = clips
                && let Some(region) = outline_live_clip(d, tid, live, &mut live_clips)?
            {
                let kept = new_sel.len();
                new_sel.retain(|id| d.node(*id).is_some());
                if selected.contains(&tid) || new_sel.len() < kept {
                    new_sel.push(region);
                }
                out.push(region);
                continue;
            }
            // What the type to outline in a group of clipping type paints becomes art of its own. The
            // copies of the type there are outlined too.
            let outlined = |id: NodeId| id == tid || queued.contains(&id);
            if let Some(parts) = super::flatten::separate_clipping_pieces(d, tid, &outlined).map_err(|error| clipping_piece_error(error, on_plane))? {
                let art = art_without_type(d, parts.art);
                if selected.contains(&tid) {
                    new_sel.extend(&art);
                }
                out.extend(art);
                queued.insert(tid);
                queue.push_front((tid, seed, preserved_runs));
                for (source, copy) in parts.copies {
                    if selected.contains(&source) {
                        selected.insert(copy);
                    }
                    queued.insert(copy);
                    queue.push_front((copy, source, None));
                }
                continue;
            }
            let clipping = !matches!(clips, Clips::Nothing);
            let reshaped = vectorcraft_render::effects::has_geometry(&n.appearance.effects);
            // Hidden clipping type can contribute separate stroke contours to a container effect.
            // Check the original ancestors before separating paint can insert a new clip group.
            let preserve_runs = !reshaped && !n.visible && matches!(clips, Clips::Holder(_)) && clipping_ancestor_reshapes_runs(d, tid);
            // Separate the frame and character paint from the clipping region.
            let mut separate = || super::flatten::separate_clipping_type(d, tid, on_plane);
            let parts = if on_plane { complete_plane_strokes(separate)? } else { separate() }
                .map_err(|_| EngineError::Other(if on_plane { INCOMPLETE_PLANE_OUTLINES } else { INCOMPLETE_CLIPPING_OUTLINES }.into()))?;
            if let Some(parts) = parts {
                let mut runs = separated_clip_runs(d, &n, parts.id, preserve_runs, reshaped && !on_plane);
                clip_unpainted(d, &n, parts.id, reshaped, on_plane)?;
                // The region is the clipping path in place of the type.
                d.node_mut(parts.id).ok_or(EngineError::NoNode(tid))?.set_clipping_path(true);
                // Type goes on clipping with its wrap options, which its outlines take below.
                let clips_as_type = d.node(parts.id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)));
                note_dropped(parts.wrap_dropped && !clips_as_type);
                // One piece has the type's attributes: its characters' fills, before their strokes, or
                // the clipping region when nothing paints.
                let characters = parts.painted.iter().find(|p| matches!(p.kind, NodeKind::Text(_)));
                let owner = characters.or(parts.painted.last()).map_or(parts.id, |p| p.id);
                for id in parts.painted.iter().map(|p| p.id).chain([parts.id]).rev() {
                    if selected.contains(&tid) {
                        selected.insert(id);
                    }
                    pieces.insert(id);
                    let piece = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
                    give_attributes_to_owner(piece, &n, owner);
                    if matches!(piece.kind, NodeKind::Text(_)) {
                        queued.insert(id);
                        queue.push_front((id, seed, if id == parts.id { runs.take() } else { None }));
                    } else {
                        // Already outlined, where the plane shows it.
                        piece.extras_mut().perspective = plane_attachment(&n);
                        out.push(id);
                        if selected.contains(&id) {
                            new_sel.push(id);
                        }
                    }
                }
                continue;
            }
            if clipping
                && !reshaped
                && let Some(gid) = outline_runs_in_place(d, &n, &pieces, preserved_runs.take())?
            {
                out.push(gid);
                new_sel.extend(selected.contains(&tid).then_some(gid));
                continue;
            }
            if clipping && reshaped && !on_plane && n.projection().is_none() {
                let gid = outline_reshaped_clip_in_place(d, &n, seed, preserved_runs)?;
                out.push(gid);
                new_sel.extend(selected.contains(&tid).then_some(gid));
                continue;
            }
            // Read while the type is still in the document.
            let _marks = super::intertwine::marks_around(d, tid);
            let _shapes = vectorcraft_render::effects::TypeOnOnePath::under_ancestors_of(d, tid);
            let mut children = || outline_shapes(d, &n, t, &lay, clipping && !reshaped, clipping);
            let children = if on_plane { complete_plane_strokes(children)?? } else { children()? };
            let (par, idx, _) = d.position(tid).ok_or(EngineError::NoNode(tid))?;
            let faces = on_plane && super::flatten::shows_faces(d, &n);
            d.remove(tid)?;
            // Preserve the clipping region when glyph paths would change its geometry.
            let region = clipping && (children.is_empty() || (!on_plane && (reshaped || n.projection().is_some())));
            if children.is_empty() && (!region || (!reshaped && n.projection().is_none())) {
                if clipping {
                    let mut empty = Node::path(tid, PathData::default(), Appearance::default());
                    empty.set_clipping_path(true);
                    (empty.name, empty.visible, empty.locked) = (n.name.clone(), n.visible, n.locked);
                    empty.appearance.effects = n.appearance.effects.clone();
                    note_dropped(empty.take_text_wrap(&n));
                    empty.stand_in_for(&n);
                    d.insert(par, idx, empty)?;
                    out.push(tid);
                    new_sel.extend(selected.contains(&tid).then_some(tid));
                }
                continue;
            }
            // The group takes the object's name, transparency, opacity mask, text wrap and effects,
            // which apply to the type as a whole: once, not to each glyph. It is marked as type's
            // outlines, so geometry effects move its placed gradients with the whole outline, as
            // they do on the type.
            let mut g = Node::group(d.alloc_id(), children);
            g.extras_mut().type_outlines = true;
            let mut g = if region {
                region_path(&n, g.id)
            } else if on_plane {
                // The separated paint still uses the original type's id for random effects.
                n.id = seed;
                outlines_on_plane(d, par, &n, &g, clipping, faces)?
            } else {
                super::flatten::carry(d, &n, g, clipping)
            };
            (g.visible, g.locked) = (n.visible, n.locked);
            note_dropped(take_joinable_wrap(&mut g, &n));
            g.stand_in_for(&n);
            if !clipping && pieces.contains(&tid) {
                g.id = tid;
            }
            let gid = g.id;
            d.insert(par, idx, g)?;
            out.push(gid);
            new_sel.extend(selected.contains(&tid).then_some(gid));
        }
        if measured {
            super::dimension::restore_unchanged(&before, d, ended);
        }
        // Outlined frames of threaded text leave their threads with the text they show.
        super::threads::leave_threads(d, &threaded);
        super::graph::keep_placed(d, &graphs);
        fit_made_wraps(&before, d, out.iter().copied())?;
        sel.set(new_sel);
        Ok((out, boundary_parts_dropped))
    };
    // The outlines hold the frame of the type and its character strokes too, which its box leaves out.
    s.edit("Create Outlines", |d, sel| d.keep_envelope_sources(&around, |d| outline(d, sel)))
}

/// [`Session::edit`] for a type command that may set what the type already has: `f` runs on a
/// copy of the document, and it becomes an undo step only when one of the objects `ids` differs
/// afterwards or `f` returns true for a change of its own elsewhere (a graph's kept label styles).
/// When nothing changed, the document, its undo and redo steps and its saved state stay as they
/// were. Only the objects are compared, not the whole document, whose embedded images can be large.
pub(crate) fn edit_if_nodes_changed<T>(
    s: &mut Session,
    label: &str,
    ids: &[NodeId],
    f: impl FnOnce(&mut Document) -> Result<(T, bool)>,
) -> Result<T> {
    super::colorcmds::edit_if_changed(s, label, |before, d| {
        let (v, other) = f(d)?;
        let changed = other || ids.iter().any(|id| before.node(*id) != d.node(*id));
        Ok((v, changed))
    })
}

pub(crate) fn text_targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = targets(s, p)?;
    let t = text_ids(&s.doc()?.doc, &ids);
    if t.is_empty() {
        return Err(bad(cmd, "no text objects selected"));
    }
    Ok(t)
}

/// The type sizes a command takes, in points.
pub(crate) const TYPE_SIZES: (f64, f64) = (0.1, 1296.0);

/// A type size `size` that a command was given: an error naming the range when it is outside
/// [`TYPE_SIZES`].
pub(crate) fn given_type_size(size: f64, cmd: &str) -> Result<f64> {
    let (lo, hi) = TYPE_SIZES;
    if !(lo..=hi).contains(&size) {
        let key = "size";
        return Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}")));
    }
    Ok(size)
}

/// The leadings a command takes besides Auto, in points.
pub(crate) const LEADINGS: (f64, f64) = (0.1, 5000.0);

/// The tracking and kerning a command takes, in 1/1000 em.
pub(crate) const CHAR_SPACINGS: (f64, f64) = (*vectorcraft_doc::text::CHAR_SPACING.start(), *vectorcraft_doc::text::CHAR_SPACING.end());

/// The `kerning` in a command's result: the one `p` gives, or the nearest limit for a number past it, which is
/// what a saved step sets.
pub(super) fn kerning_result(p: &Value) -> Option<Value> {
    let given = p.get("kerning")?;
    let (lo, hi) = CHAR_SPACINGS;
    Some(match given.as_f64() {
        // The limits are whole numbers, and the result has them as such.
        Some(v) if !(lo..=hi).contains(&v) => json!(v.clamp(lo, hi) as i64),
        _ => given.clone(),
    })
}

/// The horizontal and vertical scales a command takes, in percent.
pub(crate) const CHAR_SCALES: (f64, f64) = (*vectorcraft_doc::text::CHAR_SCALE.start(), *vectorcraft_doc::text::CHAR_SCALE.end());

/// The baseline shifts a command takes, in points.
pub(crate) const BASELINE_SHIFTS: (f64, f64) = (-vectorcraft_doc::text::MAX_BASELINE_SHIFT, vectorcraft_doc::text::MAX_BASELINE_SHIFT);

/// The weight of the character stroke that `p` gives for `strokeWidth`, or `None` when `p` leaves it out:
/// a range error in a live call outside [`STROKE_WEIGHTS`](super::stroke::STROKE_WEIGHTS).
/// A saved step uses the nearest limit.
pub(crate) fn given_stroke_width(p: &Value, cmd: &str) -> Result<Option<f64>> {
    param_in(p, "strokeWidth", super::stroke::STROKE_WEIGHTS, cmd)
}

/// Clamp in the units shown to the user, then compensate the text's affine. Clamping
/// the local result would make small sizes impossible after enlarging an object.
pub(crate) fn local_type_value(t: &TextObject, value: f64, limits: (f64, f64), horizontal: bool, cmd: &str) -> Result<f64> {
    if !value.is_finite() {
        return Err(bad(cmd, "type dimension must be finite"));
    }
    let scale = t.style_scale().ok_or_else(|| bad(cmd, "text transform is collapsed or unrepresentable"))?;
    let local = value.clamp(limits.0, limits.1) / if horizontal { scale.horizontal } else { scale.points };
    // Bound local dimensions too: an extreme inverse scale can produce a finite size
    // whose leading, glyph advances or layout bounds overflow before the edit's geometry check.
    if !local.is_finite() || local.abs() > crate::MAX_COORD || (value != 0.0 && local == 0.0) {
        return Err(bad(cmd, "type dimension cannot be represented with this text transform"));
    }
    Ok(local)
}

/// Optional `start`/`end` byte offsets of a text command: the character range it styles and the
/// paragraphs it touches. Without either, the command applies to all the text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextRange {
    start: Option<usize>,
    end: Option<usize>,
}

impl TextRange {
    /// `start`/`end` of `p`, if either is given (non-negative integers).
    pub(crate) fn parse(p: &Value, cmd: &str) -> Result<Option<Self>> {
        let get = |k: &str| -> Result<Option<usize>> {
            match p.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v.as_u64().map(|n| Some(index(n))).ok_or_else(|| bad(cmd, format!("`{k}` must be a byte offset"))),
            }
        };
        let (start, end) = (get("start")?, get("end")?);
        Ok((start.is_some() || end.is_some()).then_some(Self { start, end }))
    }
    /// The byte range in `t`, clamped and ordered.
    pub(crate) fn bytes(&self, t: &TextObject) -> (usize, usize) {
        let len = vectorcraft_text::edit::runs_len(&t.runs);
        let a = self.start.unwrap_or(0).min(len);
        let b = self.end.unwrap_or(len).min(len);
        (a.min(b), a.max(b))
    }
    /// The paragraphs of `t` the range touches.
    pub(crate) fn paras(&self, t: &TextObject) -> std::ops::Range<usize> {
        let (a, b) = self.bytes(t);
        t.paragraphs_in(a, b)
    }
}

/// The type objects among `ids` whose whole text `range` takes (None: each of them). A graph keeps a
/// change of a label's characters for its kind of label only when the change takes all of them.
pub(super) fn taken_whole(range: Option<TextRange>, d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let whole = |id: &NodeId| {
        let (Some(r), Some(NodeKind::Text(t))) = (range, d.node(*id).map(|n| &n.kind)) else { return range.is_none() };
        let len = vectorcraft_text::edit::runs_len(&t.runs);
        len > 0 && r.bytes(t) == (0, len)
    };
    ids.iter().copied().filter(whole).collect()
}

/// The graph labels among `ids` by the stroke weight they show, 1 pt for those without one. A kind of
/// label that keeps no weight takes it with a new stroke: the graph draws its labels again without
/// their own scale.
fn by_stroke_weight(d: &Document, ids: &[NodeId]) -> Vec<(f64, Vec<NodeId>)> {
    let labels = super::graph::graph_labels_among(d, ids);
    let mut groups: std::collections::BTreeMap<u64, Vec<NodeId>> = Default::default();
    for id in ids.iter().copied().filter(|id| labels.contains(id)) {
        let weight = super::textedit::shown_stroke_weight(d, id).filter(|w| *w > 0.0).unwrap_or(1.0);
        groups.entry(weight.to_bits()).or_default().push(id);
    }
    groups.into_iter().map(|(weight, ids)| (f64::from_bits(weight), ids)).collect()
}

/// Paragraphs of `t` an optional range touches (None: every paragraph).
pub(crate) fn para_span(range: Option<TextRange>, t: &TextObject) -> Option<std::ops::Range<usize>> {
    range.map(|r| r.paras(t))
}

/// Apply `f` to the character styles of `range` of `t` (None: every run). When that changes one, runs
/// that are then equal are joined.
pub(crate) fn style_chars(t: &mut TextObject, range: Option<TextRange>, mut f: impl FnMut(&mut vectorcraft_doc::CharStyle)) {
    match range {
        None => {
            let mut changed = false;
            for r in &mut t.runs {
                let before = r.style.clone();
                f(&mut r.style);
                changed |= r.style != before;
            }
            if changed {
                vectorcraft_text::edit::normalize(&mut t.runs);
            }
        }
        Some(r) => {
            let (a, b) = r.bytes(t);
            if a < b {
                vectorcraft_text::edit::restyle_range(&mut t.runs, a, b, f);
            }
        }
    }
}

/// Set `st` in `font` and `style`, those given. With a family alone the style stays when the family
/// has it, else the closest one it has (#4128). A new font has none of the old one's versions or
/// Variable Font settings.
pub(super) fn change_font(st: &mut vectorcraft_doc::CharStyle, font: Option<&str>, style: Option<&str>) {
    if let Some(f) = font {
        st.font_family = f.to_string();
        if style.is_none() {
            super::textedit::fit_font_style(st);
        }
    }
    if let Some(f) = style {
        st.font_style = f.to_string();
    }
    if font.is_some() || style.is_some() {
        st.font_version = None;
        st.font_postscript = None;
        st.font_axes.clear();
    }
}

fn set_text(s: &mut Session, p: &Value) -> Result<Value> {
    let text = text_param(p, "text", "text.setText")?.ok_or_else(|| bad("text.setText", "missing `text`"))?.to_string();
    let ids = text_targets(s, p, "text.setText")?;
    // The text the type already has is no undo step.
    edit_if_nodes_changed(s, "Typing", &ids, |d| {
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let style = t.first_style();
            // Every paragraph of the new text takes the first paragraph's attributes.
            t.splice_paras(0, vectorcraft_text::edit::runs_len(&t.runs), &text);
            t.runs = vec![vectorcraft_doc::TextRun { text: text.clone(), style, inline: None }];
            // The text is new: the ruby of the old one is gone.
            t.ruby.clear();
            refresh_bounds(t);
        }
        Ok(((), false))
    })?;
    Ok(with_overflow(s, &ids, json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })))
}

pub(crate) fn justify_param(v: &str) -> Option<Justify> {
    Some(match v.to_ascii_lowercase().as_str() {
        "auto" => Justify::Auto,
        "left" => Justify::Left,
        "center" => Justify::Center,
        "right" => Justify::Right,
        "justifyleft" => Justify::JustifyLeft,
        "justifycenter" => Justify::JustifyCenter,
        "justifyright" => Justify::JustifyRight,
        "justifyall" | "justify" => Justify::JustifyAll,
        _ => return None,
    })
}

pub(super) fn set_style(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.setStyle";
    let font = text_param(p, "font", C)?.map(str::to_string);
    let style = text_param(p, "style", C)?.map(str::to_string);
    let size = length_given(p, "size", C)?.map(|v| given_type_size(v, C)).transpose()?;
    let leading = match super::given(p, "leading") {
        None => None,
        Some(Value::String(a)) if a.eq_ignore_ascii_case("auto") => Some(None),
        Some(_) => {
            let leading = length_given(p, "leading", C).ok().flatten().ok_or_else(|| bad(C, "leading must be a number or \"auto\""))?;
            Some(Some(in_range(leading, "leading", LEADINGS, C)?))
        }
    };
    let tracking = number_given(p, "tracking", C)?.map(|v| in_range(v, "tracking", CHAR_SPACINGS, C)).transpose()?;
    let justify = match text_param(p, "justify", C)? {
        Some(j) => Some(justify_param(j).ok_or_else(|| bad(C, "justify must be auto|left|center|right|justifyAll"))?),
        None => None,
    };
    super::paint::check_keep_model(p, C)?;
    let paint = |k: &str| -> Result<Option<vectorcraft_color::Paint>> {
        Ok(match p.get(k) {
            None | Some(Value::Null) => None,
            Some(Value::String(n)) if n.eq_ignore_ascii_case("none") => Some(vectorcraft_color::Paint::None),
            Some(v) => {
                Some(vectorcraft_color::Paint::solid(super::paint::new_color(s, p, color_value(v).ok_or_else(|| bad(C, format!("bad {k} colour")))?)))
            }
        })
    };
    let fill = paint("fill")?;
    let stroke = paint("stroke")?;
    // The weight of the character stroke.
    let mut stroke_weight = super::stroke::StrokeChange::default();
    stroke_weight.weight = given_stroke_width(p, C)?;
    let features = super::textedit::features_param(p, C)?;
    let feature_changes = super::textedit::feature_changes_param(p, C)?;
    if font.is_none()
        && style.is_none()
        && size.is_none()
        && leading.is_none()
        && tracking.is_none()
        && justify.is_none()
        && fill.is_none()
        && stroke.is_none()
        && stroke_weight.is_empty()
        && features.is_none()
        && feature_changes.is_none()
    {
        return Err(bad(C, "nothing to change"));
    }
    let keep_line_gap = switch_or(p, "keepLineGap", false, C)?;
    let keep_position = switch_or(p, "keepPosition", false, C)?;
    let range = TextRange::parse(p, C)?;
    let ids = text_targets(s, p, C)?;
    let protect = s.prefs.missing_glyph_protection && (font.is_some() || style.is_some());
    // The fonts the styled characters are set in, for the warning.
    let mut set = std::collections::BTreeSet::new();
    let mut taken = super::textedit::FamilyTaken::default();
    // Attributes the characters already have are no undo step.
    edit_if_nodes_changed(s, "Character", &ids, |d| {
        let mut protected = HashSet::new();
        for id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let size = size.map(|v| local_type_value(t, v, (0.1, 1296.0), false, C)).transpose()?;
            let leading = leading.map(|v| v.map(|v| local_type_value(t, v, (0.1, 5000.0), false, C)).transpose()).transpose()?;
            // The stroke weight is in document points, as stroke.set gives it; the character stroke is drawn in text space.
            let k = stroke_weight.char_scale(t, C)?;
            let before = (font.is_some() || style.is_some()).then(|| t.as_ref().clone());
            style_chars(t, range, |st| {
                change_font(st, font.as_deref(), style.as_deref());
                if let Some(v) = size {
                    st.size = v;
                }
                if let Some(l) = leading {
                    st.leading = l;
                }
                if let Some(v) = tracking {
                    st.tracking = v;
                }
                if let Some(f) = &fill {
                    st.fill = f.clone();
                }
                if let Some(f) = &stroke {
                    // A painted stroke on a run without a weight gets 1 pt, as with paint.setStroke.
                    if !f.is_none() {
                        super::gradient::run_stroke_weight(st);
                    }
                    st.stroke = f.clone();
                }
                if !stroke_weight.is_empty() {
                    stroke_weight.apply_char_scaled(st, k);
                }
                if let Some(f) = &features {
                    st.features = f.clone();
                }
                if let Some(c) = &feature_changes {
                    st.features = super::textedit::change_features(&st.features, c);
                }
            });
            if let Some(before) = before {
                let kept = if protect { super::textedit::protect_missing_glyphs(&before, t) } else { Vec::new() };
                taken.add(&before.runs, t, &kept);
                if !kept.is_empty() {
                    protected.insert(*id);
                }
                // All the text: every run, the one run of empty text included. Characters that kept their font aren't the
                // command's.
                let styled = match range {
                    None if kept.is_empty() => t.runs.clone(),
                    None => super::textedit::unprotected_runs(&t.runs, 0, vectorcraft_text::edit::runs_len(&t.runs), &kept),
                    Some(r) => {
                        let (a, b) = r.bytes(t);
                        super::textedit::unprotected_runs(&t.runs, a, b, &kept)
                    }
                };
                set.extend(styled.iter().flat_map(super::fonts::run_fonts));
                set.extend(super::fonts::changed_ruby_fonts(t, &before.runs));
            }
            if let Some(j) = justify {
                let span = para_span(range, t);
                if keep_position {
                    realign_in_place(t, span, j);
                } else {
                    t.edit_paras(span, |pa| pa.justify = j);
                }
            }
            // With Block on, the leading goes to the frame's line gap; an empty range styles nothing.
            let changed = leading.filter(|_| !keep_line_gap).and_then(|l| {
                range.map_or(Some(0), |r| Some(r.bytes(t)).filter(|(a, b)| a < b).and_then(|(a, b)| styled_start(t, a, b))).map(|at| (at, l))
            });
            match changed {
                Some((at, l)) => refresh_with_leading(t, at, l),
                None => refresh_bounds(t),
            }
        }
        // Graph labels keep a change made to all of their text through the graph being drawn again (sizes as given,
        // not in a scaled label's own units).
        let mut labels_changed = false;
        let whole = taken_whole(range, d, &ids);
        // Where a label has characters that kept their font, the font of its kind stays: every label of that kind is drawn
        // again in it.
        let keep_font = super::graph::labels_of_the_kinds_of(d, &whole, &protected);
        let (own_font, whole): (Vec<NodeId>, Vec<NodeId>) = whole.into_iter().partition(|id| keep_font.contains(id));
        let new_stroke = stroke.as_ref().is_some_and(|f| !f.is_none());
        for (labels, takes_font) in [(own_font, false), (whole, true)] {
            let groups = if new_stroke { by_stroke_weight(d, &labels) } else { vec![(1.0, labels)] };
            let gives_character = (takes_font && (font.is_some() || style.is_some()))
                || size.is_some()
                || leading.is_some()
                || tracking.is_some()
                || fill.is_some()
                || stroke.is_some()
                || !stroke_weight.is_empty()
                || features.is_some()
                || feature_changes.as_ref().is_some_and(|c| !c.is_empty());
            let change = |weight: &f64, st: &mut vectorcraft_doc::CharStyle| {
                if takes_font {
                    change_font(st, font.as_deref(), style.as_deref());
                }
                if let Some(v) = size {
                    st.size = v.clamp(0.1, 1296.0);
                }
                if let Some(l) = leading {
                    st.leading = l.map(|l| l.clamp(0.1, 5000.0));
                }
                if let Some(v) = tracking {
                    st.tracking = v;
                }
                if let Some(f) = &fill {
                    st.fill = f.clone();
                }
                if let Some(f) = &stroke {
                    if !f.is_none() && st.stroke_width == 0.0 {
                        st.stroke_width = *weight;
                    }
                    st.stroke = f.clone();
                }
                if !stroke_weight.is_empty() {
                    stroke_weight.apply_char(st);
                }
                if let Some(f) = &features {
                    st.features = f.clone();
                }
                if let Some(c) = &feature_changes {
                    st.features = super::textedit::change_features(&st.features, c);
                }
            };
            // A command that gives character attributes keeps the style even when they equal the labels' own.
            labels_changed |= super::graph::capture_label_styles_by(d, &groups, !gives_character, &change);
        }
        Ok(((), labels_changed))
    })?;
    let mut out = with_overflow(s, &ids, json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }));
    if font.is_some() {
        out["fontChanged"] = json!(taken.any());
    }
    super::fonts::warn_set_fonts(&mut out, set);
    Ok(out)
}

/// Reshape area type's frame with `f` ([`TextObject::transform_area`],
/// [`TextObject::move_area_anchors`]) and lay its text out again. False, changing nothing, when
/// `f` fails or the frame would be out of reach ([`type_path_in_reach`]). In the latter case, the
/// text flows over its height.
pub(crate) fn reshape_area_with(t: &mut TextObject, f: impl FnOnce(&mut TextObject) -> bool) -> bool {
    let before = t.kind.clone();
    let height = |t: &TextObject| auto_height_frame(t).map(|b| b.height());
    let was = height(t);
    if !(f(t) && type_path_in_reach(t)) {
        t.kind = before;
        return false;
    }
    if let (vectorcraft_doc::TextKind::Area { frame: old }, vectorcraft_doc::TextKind::Area { frame: new }) = (&before, &t.kind)
        // A map along the type's own axes, or else, for turned type, one along the page's.
        && let Some(a) = area_frame_affine(old, new)
            .map(|a| t.xf * a * t.xf.inverse())
            .or_else(|| area_frame_affine(&old.transformed(t.xf), &new.transformed(t.xf)))
    {
        let changed = std::mem::replace(&mut t.kind, before.clone());
        t.transform_type_path_paint(a, &vectorcraft_doc::Scaling::default());
        t.kind = changed;
    }
    // Setting the height by hand turns Auto Size off (as in Illustrator); a new width keeps it.
    if let (Some(a), Some(b)) = (was, height(t))
        && (a - b).abs() > 1e-6
    {
        t.area.fit = vectorcraft_doc::AreaFit::None;
    }
    refresh_bounds(t);
    true
}

/// Replace type on a path's path with `path`, given in document space. A path that is the old one
/// moved or scaled along the page's axes takes the gradients of the type path's paint with it. A
/// path that opens loses an end bracket at or before its start, where only a closed path has room
/// for text, and text that starts at the closed path's end starts at its start. False, changing
/// nothing, when the path cannot be replaced or would be out of reach ([`type_path_in_reach`]).
pub(crate) fn replace_on_path(t: &mut TextObject, path: &craft_geom::PathData) -> bool {
    let Some(old) = t.type_path_outline() else { return false };
    let mut changed = t.clone();
    if let Some(a) = area_frame_affine(&old, path) {
        changed.transform_type_path_paint(a, &vectorcraft_doc::Scaling::default());
    }
    if !changed.set_type_path(path) || !type_path_in_reach(&changed) {
        return false;
    }
    if let vectorcraft_doc::TextKind::OnPath { path, start, end } = &mut changed.kind
        && old.is_closed()
        && !path.is_closed()
    {
        // The end of a closed path is its start.
        if !start.is_finite() || *start <= 0.0 || *start >= 1.0 - 1e-9 {
            *start = 0.0;
        }
        // The two are in one place within this ([`vectorcraft_doc::TextKind::path_span`]), so the text
        // had the whole closed path.
        if end.is_some_and(|e| e - *start < 1e-9) {
            *end = None;
        }
    }
    refresh_bounds(&mut changed);
    *t = changed;
    true
}

/// Recover an axis-aligned affine only when it maps every anchor and handle of a type path. A side
/// with no length takes the other side's scale, so a gradient fitted to a line stays fitted. None
/// when a side loses its length: at most 1e-9 of the old one, or 1e-9 pt, is left of it, as rounding
/// leaves of a frame flattened far from the origin. None as well when a side gets it back, so the
/// gradient that stayed as it was fits again.
fn area_frame_affine(old: &craft_geom::PathData, new: &craft_geom::PathData) -> Option<Affine> {
    let (a, b) = (old.bounds()?, new.bounds()?);
    let sides = [(a.width(), b.width()), (a.height(), b.height())];
    if sides.iter().any(|&(old, new)| old > 1e-9 && (new <= 1e-9 * old.max(1.0) || old <= 1e-9 * new)) {
        return None;
    }
    let [sx, sy] = sides.map(|(old, new)| (old > 1e-9).then_some(new / old));
    let xf = Affine::translate(b.origin().to_vec2())
        * Affine::scale_non_uniform(sx.or(sy).unwrap_or(1.0), sy.or(sx).unwrap_or(1.0))
        * Affine::translate(-a.origin().to_vec2());
    let mapped = old.transformed(xf);
    let left: Vec<_> = mapped.anchors().collect();
    let right: Vec<_> = new.anchors().collect();
    let same = left.len() == right.len()
        && left.iter().zip(right).all(|((si, ai, a), (sj, aj, b))| {
            *si == sj && *ai == aj && a.p.distance(b.p) < 1e-6 && a.h_in.distance(b.h_in) < 1e-6 && a.h_out.distance(b.h_out) < 1e-6
        });
    same.then_some(xf)
}

/// Area type's text, if `n` is area type.
pub(crate) fn area_text(n: Option<&Node>) -> Option<&TextObject> {
    match n.map(|n| &n.kind) {
        Some(NodeKind::Text(t)) if matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }) => Some(t),
        _ => None,
    }
}

/// The width and height of area type's frame in points, along the type's own axes, and the frame's
/// bounds in text space.
fn area_size(t: &TextObject) -> Option<(f64, f64, craft_geom::Rect)> {
    let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { return None };
    let b = frame.bounds()?;
    let [a, bb, c, d, _, _] = t.xf.as_coeffs();
    Some((b.width() * a.hypot(bb), b.height() * c.hypot(d), b))
}

/// Size area type's frame to `w` × `h` points (None: keep that side) from its top-left corner,
/// and lay its text out again. False when the frame doesn't change. A frame that would be out of
/// reach ([`type_path_in_reach`]) is an error of command `cmd`.
fn size_area(t: &mut TextObject, w: Option<f64>, h: Option<f64>, cmd: &str) -> Result<bool> {
    let Some((cw, ch, b)) = area_size(t).filter(|_| t.can_reshape_path()) else { return Ok(false) };
    let factor = |to: Option<f64>, cur: f64| match to {
        Some(to) if cur > 1e-9 && (to - cur).abs() > 1e-9 => to / cur,
        _ => 1.0,
    };
    let (sx, sy) = (factor(w, cw), factor(h, ch));
    if sx == 1.0 && sy == 1.0 {
        return Ok(false);
    }
    let o = Affine::translate(b.origin().to_vec2());
    let a = t.xf * o * Affine::scale_non_uniform(sx, sy) * o.inverse() * t.xf.inverse();
    if reshape_area_with(t, |t| t.transform_area(a)) { Ok(true) } else { Err(bad(cmd, "the frame would reach past the canvas")) }
}

/// A fit `p` asks for: the Area Type Options fit, and whether Dynamic Text's Block
/// ([`TextObject::dynamic_text`]) is on. Block's fit is [`AreaFit::None`]: it replaces Auto Size
/// and Shrink Text to Fit.
pub(crate) type FitChoice = (AreaFit, bool);

/// The smallest scales Shrink Text to Fit takes, in percent.
const FIT_PERCENTS: (f64, f64) = (AreaFit::MIN_PERCENT, 100.0);

/// Reads `fit` and `fitMinPercent` using the current fit and Block state.
/// A live call rejects percentages outside [`FIT_PERCENTS`]. A saved step uses the nearest limit.
pub(crate) fn fit_param(p: &Value, cur: AreaFit, block: bool, c: &str) -> Result<Option<FitChoice>> {
    let min = param_in(p, "fitMinPercent", FIT_PERCENTS, c)?;
    let cur_min = match cur {
        AreaFit::ShrinkText { min_percent } => Some(min_percent),
        _ => None,
    };
    let fit = match p.get("fit") {
        None | Some(Value::Null) => match (cur, min) {
            (AreaFit::ShrinkText { .. }, Some(m)) if !block => AreaFit::ShrinkText { min_percent: m },
            _ => return Ok(None),
        },
        Some(Value::String(id)) if is_block_id(id) => return Ok(Some((AreaFit::None, true))),
        Some(Value::String(id)) => {
            AreaFit::parse(id, min.or(cur_min)).ok_or_else(|| bad(c, format!("fit must be none|autoHeight|shrinkText|block, got {id}")))?
        }
        Some(v) => match serde_json::from_value::<AreaFit>(v.clone()).map_err(|e| bad(c, format!("bad fit: {e}")))? {
            AreaFit::ShrinkText { min_percent } => {
                let given = in_range(min_percent, "minPercent", FIT_PERCENTS, c)?;
                AreaFit::ShrinkText { min_percent: min.unwrap_or(given) }
            }
            f => f,
        },
    };
    Ok(Some((
        match fit {
            AreaFit::ShrinkText { min_percent } => AreaFit::ShrinkText { min_percent: AreaFit::clamp_percent(min_percent) },
            f => f,
        },
        false,
    )))
}

/// Whether a `fit` id names Dynamic Text's Block (case, spaces, dashes and underscores ignored).
fn is_block_id(id: &str) -> bool {
    matches!(id.to_ascii_lowercase().replace([' ', '-', '_'], "").as_str(), "block" | "dynamictext")
}

/// The `fit` id area type reports: `block` while Dynamic Text's Block is on, else its fit's.
pub(crate) fn fit_id(t: &TextObject) -> &'static str {
    if t.dynamic_text { "block" } else { t.area.fit.id() }
}

/// Dynamic Text's Block gaps `p` gives: `wordGap` (% of a word space, 0..1000) and `lineGap` (pt,
/// -1296..1296). A value that is not a number, or is outside its range, is an error.
pub(crate) fn block_gaps(p: &Value, c: &str) -> Result<(Option<f64>, Option<f64>)> {
    let gap = |key: &str, (lo, hi): (f64, f64)| -> Result<Option<f64>> {
        match number_given(p, key, c)? {
            Some(v) if !(v.is_finite() && (lo..=hi).contains(&v)) => Err(bad(c, format!("`{key}` must be from {lo} to {hi}, not {v}"))),
            v => Ok(v),
        }
    };
    use vectorcraft_doc::AreaOptions as O;
    Ok((gap("wordGap", O::WORD_GAP)?, gap("lineGap", O::LINE_GAP)?))
}

/// The param of a journal's step that gives the measure of the first baseline of the area type the
/// step makes, and of the `ascent` or `emBoxHeight` it sets ([`first_baseline_measure`]).
const FIRST_BASELINE_MEASURE: &str = "firstBaselineMeasure";

/// The measure that the command `cmd` with the params `p` gives the first baseline of area type it
/// makes, and an `ascent` or `emBoxHeight` it sets: by the font's letters. A saved step that names
/// none has the font's.
pub(crate) fn first_baseline_measure(s: &Session, p: &Value, cmd: &str) -> Result<FirstBaselineMeasure> {
    match super::given(p, FIRST_BASELINE_MEASURE) {
        Some(v) if v.as_str() == Some("letters") => Ok(FirstBaselineMeasure::Letters),
        Some(v) => Err(bad(cmd, format!("`{FIRST_BASELINE_MEASURE}` must be letters, not {v}"))),
        None if s.replaying() && s.keeps_notes() => Ok(FirstBaselineMeasure::Font),
        None => Ok(FirstBaselineMeasure::Letters),
    }
}

/// Notes `measure`, which the running command gave a first baseline, for a replay of its step.
pub(crate) fn note_first_baseline(s: &mut Session, measure: FirstBaselineMeasure) {
    if measure == FirstBaselineMeasure::Letters {
        s.note_journal(FIRST_BASELINE_MEASURE, json!(measure));
    }
}

/// The values of `firstBaseline` in `text.areaOptions`: the First Baseline each one sets, and its
/// measure where that makes a difference ([`FirstBaselineMeasure`]).
const FIRST_BASELINES: [(&str, FirstBaseline, Option<FirstBaselineMeasure>); 8] = [
    ("ascent", FirstBaseline::Ascent, Some(FirstBaselineMeasure::Letters)),
    ("capHeight", FirstBaseline::CapHeight, None),
    ("xHeight", FirstBaseline::XHeight, None),
    ("leading", FirstBaseline::Leading, None),
    ("emBoxHeight", FirstBaseline::EmBoxHeight, Some(FirstBaselineMeasure::Letters)),
    ("fixed", FirstBaseline::Fixed, None),
    ("fontAscent", FirstBaseline::Ascent, Some(FirstBaselineMeasure::Font)),
    ("fontEmBoxHeight", FirstBaseline::EmBoxHeight, Some(FirstBaselineMeasure::Font)),
];

/// The value of `firstBaseline` that area type with the options `a` reports.
fn first_baseline_id(a: &AreaOptions) -> &'static str {
    let has = |(_, baseline, measure): &&(&str, FirstBaseline, Option<FirstBaselineMeasure>)| {
        *baseline == a.first_baseline && measure.is_none_or(|measure| measure == a.first_baseline_measure)
    };
    FIRST_BASELINES.iter().find(has).map_or("ascent", |(id, ..)| *id)
}

/// The First Baseline that `p` gives `text.areaOptions`, with the measure it sets; `None` without one.
/// An `ascent` and an `emBoxHeight` have the measure of [`first_baseline_measure`], noted for a replay.
fn first_baseline_param(s: &mut Session, p: &Value, cmd: &str) -> Result<Option<(FirstBaseline, Option<FirstBaselineMeasure>)>> {
    let current = first_baseline_measure(s, p, cmd)?;
    let Some(given) = p.get("firstBaseline") else { return Ok(None) };
    let Some((_, baseline, measure)) = FIRST_BASELINES.iter().find(|(id, ..)| given.as_str() == Some(*id)) else {
        let ids = FIRST_BASELINES.map(|(id, ..)| id).join("|");
        return Err(bad(cmd, format!("`firstBaseline` must be {ids}, not {given}")));
    };
    let by_letters = *measure == Some(FirstBaselineMeasure::Letters);
    if by_letters {
        note_first_baseline(s, current);
    }
    Ok(Some((*baseline, if by_letters { Some(current) } else { *measure })))
}

/// Area type's options as `text.areaOptions` reports them: the Area Type Options with `fit` as
/// its id and `fitMinPercent` beside it, `firstBaseline` as its value in [`FIRST_BASELINES`], the
/// frame's `width` and `height`, and whether the text `overflow`s its frame at `fitScale` (Shrink
/// Text to Fit's factor; 1 unshrunk).
pub(crate) fn area_options_json(t: &TextObject) -> Result<Value> {
    let mut v = serde_json::to_value(&t.area).map_err(|e| EngineError::Other(e.to_string()))?;
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    if let Some(o) = v.as_object_mut() {
        o.insert("firstBaseline".into(), json!(first_baseline_id(&t.area)));
        o.remove(FIRST_BASELINE_MEASURE);
        o.insert("fit".into(), json!(fit_id(t)));
        o.insert("flow".into(), json!(t.area.flow));
        // The gutter between rows, the gutter's when the rows have none of their own.
        o.insert("rowGutter".into(), json!(t.area.row_gutter.unwrap_or(t.area.gutter)));
        let min = match t.area.fit {
            AreaFit::ShrinkText { min_percent } => AreaFit::clamp_percent(min_percent),
            _ => AreaFit::DEFAULT_MIN_PERCENT,
        };
        o.insert("fitMinPercent".into(), json!(min));
        let (word_gap, line_gap) = t.area.block_gaps();
        o.insert("wordGap".into(), json!(word_gap));
        o.insert("lineGap".into(), json!(line_gap));
        if let Some((w, h, _)) = area_size(t) {
            o.insert("width".into(), json!(w));
            o.insert("height".into(), json!(h));
        }
        o.insert("overflow".into(), json!(lay.overflow));
        o.insert("fitScale".into(), json!(lay.fit_scale));
    }
    Ok(v)
}

/// The [`vectorcraft_doc::AreaOptions`] keys `text.areaOptions` merges as they are.
const AREA_KEYS: [&str; 8] = ["rows", "columns", "gutter", "rowGutter", "inset", "firstBaselineMin", "verticalAlign", "flow"];

/// Checks `rows` and `columns` against 1 through [`MAX_ROWS_COLUMNS`](vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS).
/// A saved step uses the nearest limit. The area options reader rejects non-integer counts.
fn check_area_counts(p: &Value, cmd: &str) -> Result<()> {
    for key in ["rows", "columns"] {
        if let Some(n) = p.get(key).and_then(Value::as_u64) {
            in_range(n as f64, key, (1.0, vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS as f64), cmd)?;
        }
    }
    Ok(())
}

/// The length that `text.areaOptions` sets on a frame that has `own`: an error outside 0 to 10,000 pt, unless the
/// frame, or another frame of the call (`held`), has it already. A saved step uses the nearest limit for other values.
fn area_length(x: f64, own: f64, held: Option<f64>, key: &str, cmd: &str) -> Result<f64> {
    if x == own || held == Some(x) { Ok(x.max(0.0)) } else { in_range(x, key, (0.0, 10_000.0), cmd) }
}

/// The `width` or `height` (`key`) that `p` gives `text.areaOptions` for the frames `ids`: an error outside 1 to
/// 100,000 pt. With `keeps_own`, a side can match an existing frame. A saved step uses the nearest limit for other values.
fn area_side(d: &vectorcraft_doc::Document, ids: &[NodeId], p: &Value, key: &str, keeps_own: bool, cmd: &str) -> Result<Option<f64>> {
    let Some(x) = super::given(p, key).map(|_| number_or(p, key, 0.0, cmd)).transpose()? else { return Ok(None) };
    let side = |id: &NodeId| area_text(d.node(*id)).and_then(area_size).map(|(w, h, _)| if key == "width" { w } else { h });
    let held = keeps_own && ids.iter().any(|id| side(id) == Some(x));
    if held { Ok(Some(x)) } else { in_range(x, key, (1.0, 100_000.0), cmd).map(Some) }
}

fn area_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.areaOptions";
    let keeps_own = super::keeps_own_size(p, C)?;
    let ids: Vec<NodeId> = {
        let d = &s.doc()?.doc;
        text_targets(s, p, C)?.into_iter().filter(|i| area_text(d.node(*i)).is_some()).collect()
    };
    let first = *ids.first().ok_or_else(|| bad(C, "select area type (text in a frame)"))?;
    let options = |s: &Session| -> Result<Value> {
        let t = area_text(s.doc()?.doc.node(first)).ok_or_else(|| bad(C, "select area type (text in a frame)"))?;
        area_options_json(t)
    };
    // Checked once up front (its errors don't depend on the frame); each frame resolves `fit`
    // against its own setting below.
    let cur = area_text(s.doc()?.doc.node(first)).map(|t| t.area.clone()).unwrap_or_default();
    fit_param(p, cur.fit, false, C)?;
    let (word_gap, line_gap) = block_gaps(p, C)?;
    check_area_counts(p, C)?;
    let fit_given = ["fit", "fitMinPercent", "wordGap", "lineGap"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()));
    let (w, h) = {
        let d = &s.doc()?.doc;
        (area_side(d, &ids, p, "width", keeps_own, C)?, area_side(d, &ids, p, "height", keeps_own, C)?)
    };
    if [w, h].into_iter().flatten().any(|side| !(1.0..=100_000.0).contains(&side)) {
        s.note_journal(super::KEEP_OWN_SIZE, json!(true));
    }
    let given: Vec<(&String, &Value)> = p.as_object().into_iter().flatten().filter(|(k, _)| AREA_KEYS.contains(&k.as_str())).collect();
    let first_baseline = first_baseline_param(s, p, C)?;
    if w.is_none() && h.is_none() && !fit_given && given.is_empty() && first_baseline.is_none() {
        return options(s);
    }
    // A length given that one of the frames already has goes to every frame as it is, past the limit
    // too, so one call gives them all the same.
    let rows_gutter = |o: &vectorcraft_doc::AreaOptions| o.row_gutter.unwrap_or(o.gutter);
    let doc = &s.doc()?.doc;
    let held = |key: &str, of: &dyn Fn(&vectorcraft_doc::AreaOptions) -> f64| {
        let has = |v: &f64| ids.iter().any(|id| area_text(doc.node(*id)).is_some_and(|t| of(&t.area) == *v));
        p.get(key).and_then(Value::as_f64).filter(has)
    };
    let (held_gutter, held_rows) = (held("gutter", &|o| o.gutter), held("rowGutter", &rows_gutter));
    let (held_inset, held_min) = (held("inset", &|o| o.inset), held("firstBaselineMin", &|o| o.first_baseline_min));
    // Each area type takes the options given over its own (#3759): setting one option on several
    // frames leaves their other options as they were.
    let merged = |own: &vectorcraft_doc::AreaOptions, block: bool| -> Result<(vectorcraft_doc::AreaOptions, bool)> {
        let mut v = serde_json::to_value(own).map_err(|e| EngineError::Other(e.to_string()))?;
        if let Some(o) = v.as_object_mut() {
            for (k, val) in &given {
                o.insert((*k).clone(), (*val).clone());
            }
        }
        let mut opts: vectorcraft_doc::AreaOptions = serde_json::from_value(v).map_err(|e| bad(C, e.to_string()))?;
        if let Some((baseline, measure)) = first_baseline {
            opts.first_baseline = baseline;
            opts.first_baseline_measure = measure.unwrap_or(own.first_baseline_measure);
        }
        // Scaled type can have a length past the limit, and keeps it until it is given another.
        opts.gutter = area_length(opts.gutter, own.gutter, held_gutter, "gutter", C)?;
        // A gutter given alone is the rows' and the columns'.
        if p.get("gutter").is_some() && p.get("rowGutter").is_none() {
            opts.row_gutter = None;
        }
        let row_gutter = opts.row_gutter.map(|g| area_length(g, rows_gutter(own), held_rows, "rowGutter", C)).transpose()?;
        opts.row_gutter = row_gutter.filter(|g| *g != opts.gutter);
        opts.inset = area_length(opts.inset, own.inset, held_inset, "inset", C)?;
        opts.first_baseline_min = area_length(opts.first_baseline_min, own.first_baseline_min, held_min, "firstBaselineMin", C)?;
        // Each frame's fit from its own (`fitMinPercent` alone changes only Shrink Text frames).
        let (fit, block) = fit_param(p, own.fit, block, C)?.unwrap_or((own.fit, block));
        opts.fit = fit;
        opts.word_gap = word_gap.unwrap_or(own.word_gap);
        opts.line_gap = line_gap.unwrap_or(own.line_gap);
        Ok((opts, block))
    };
    let d = &s.doc()?.doc;
    let planned: Vec<(NodeId, (vectorcraft_doc::AreaOptions, bool))> = ids
        .iter()
        .filter_map(|id| area_text(d.node(*id)).map(|t| (*id, t)))
        .map(|(id, t)| merged(&t.area, t.dynamic_text).map(|o| (id, o)))
        .collect::<Result<_>>()?;
    // Dynamic Text's Block is refused for threaded frames, as `type.dynamicText` refuses it.
    let threads = super::threads::ThreadIndex::of(d);
    let frames: Vec<String> = planned.iter().filter(|(id, (_, block))| *block && threads.threaded(*id)).map(|(id, _)| id.0.to_string()).collect();
    if !frames.is_empty() {
        let frames = frames.join(", ");
        return Err(bad(C, format!("area type in a thread cannot use Dynamic Text: {frames}")));
    }
    let apply = |t: &mut TextObject, (opts, block): &(vectorcraft_doc::AreaOptions, bool)| -> Result<()> {
        t.area = opts.clone();
        // Block off keeps the sizes it wrote into the characters.
        t.dynamic_text = *block;
        // Auto Size sets the height (Illustrator's dialog turns the Height field off).
        let h = if opts.fit == AreaFit::AutoHeight { None } else { h };
        // A resized frame has laid its text out again; otherwise the new options do here.
        if !size_area(t, w, h, C)? {
            refresh_bounds(t);
        }
        Ok(())
    };
    // Options that change nothing (the vertical alignment already set, `fitMinPercent` on frames
    // without Shrink Text) add no undo step and keep redo, frame sizes and Auto Size included.
    let mut unchanged = true;
    for (id, opts) in &planned {
        if let Some(NodeKind::Text(t)) = d.node(*id).map(|n| &n.kind) {
            let mut after = t.clone();
            apply(&mut after, opts)?;
            if after != *t {
                unchanged = false;
                break;
            }
        }
    }
    if unchanged {
        return options(s);
    }
    s.edit("Area Type Options", |d, _| {
        for (id, opts) in &planned {
            if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                apply(t, opts)?;
            }
        }
        Ok(())
    })?;
    options(s)
}

fn reshape_area(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.reshapeArea";
    // One area type (`id`, `anchors`), or several (`items`: [{id, anchors}…]).
    let raw: Vec<&Value> = match p.get("items") {
        Some(items) => {
            if p.get("id").is_some() || p.get("anchors").is_some() {
                return Err(bad(C, "give `id` and `anchors`, or `items`, not both"));
            }
            let items = items.as_array().ok_or_else(|| bad(C, "`items` must be an array of {id, anchors}"))?;
            if items.is_empty() {
                return Err(bad(C, "`items` is empty"));
            }
            items.iter().collect()
        }
        None => vec![p],
    };
    let mut items = Vec::with_capacity(raw.len());
    for it in raw {
        let id = object_param(it, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
        let mut refs = super::select::checked_refs(it.get("anchors"), C)?;
        refs.sort_unstable();
        refs.dedup();
        if refs.is_empty() {
            return Err(bad(C, "missing anchors [[subpath, anchor]…]"));
        }
        if items.iter().any(|(other, _)| *other == id) {
            return Err(bad(C, format!("area type {} is named twice", id.0)));
        }
        let node = s.doc()?.doc.node(id);
        if area_text(node).is_none() || node.is_some_and(|n| n.extras().perspective.is_some()) {
            return Err(bad(C, "not area type (text in a frame) outside perspective"));
        }
        items.push((id, refs));
    }
    let d = Vec2::new(f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    let drawn = switch_or(p, "drawn", false, C)?;
    let (guides, by_guides) = match p.get("guides") {
        Some(v) => {
            let [dx, dy] = <[f64; 2]>::deserialize(v).map_err(|_| bad(C, "`guides` must be an offset [dx, dy]"))?;
            (s.doc()?.selection.guides.clone(), Vec2::new(dx, dy))
        }
        None => (vec![], Vec2::ZERO),
    };
    // Anchors and guides moved by no distance are no undo step.
    let ids: Vec<NodeId> = items.iter().map(|(id, _)| *id).collect();
    let moved: Vec<NodeId> = ids.iter().chain(&guides).copied().collect();
    let doc = &s.doc()?.doc;
    // The move as each frame is stored.
    let offsets: Vec<Vec2> = ids.iter().map(|id| if drawn { stored_offset(doc, *id, d) } else { d }).collect();
    let edit = |s: &mut Session| {
        edit_if_nodes_changed(s, "Reshape Type Area", &moved, |doc| {
            for ((id, refs), by) in items.iter().zip(&offsets) {
                let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(*id)) };
                if !reshape_area_with(t, |t| t.move_area_anchors(refs, *by)) {
                    return Err(bad(C, "no such frame anchor, or the frame would reach past the canvas"));
                }
            }
            for &guide in &guides {
                doc.edit_ruler_guide(guide, |g| *g = g.moved(by_guides));
            }
            Ok(((), false))
        })
    };
    if drawn {
        holding(s, ids.iter().copied(), edit)?
    } else {
        edit(s)?
    }
    ok()
}

fn reshape_path(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.reshapePath";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let mut refs = super::select::checked_refs(p.get("anchors"), C)?;
    refs.sort_unstable();
    refs.dedup();
    if refs.is_empty() {
        return Err(bad(C, "missing anchors [[subpath, anchor]…]"));
    }
    let d = Vec2::new(f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    let node = s.doc()?.doc.node(id);
    let on_path = matches!(node.map(|n| &n.kind), Some(NodeKind::Text(t)) if matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. }));
    if !on_path || node.is_some_and(|n| n.extras().perspective.is_some()) {
        return Err(bad(C, "not type on a path outside perspective"));
    }
    if node.is_some_and(super::fitted_text::follows) {
        return Err(bad(C, super::fitted_text::EDIT_ITS_PATH));
    }
    // Anchors moved by no distance are no undo step.
    edit_if_nodes_changed(s, "Reshape Type Path", &[id], |doc| {
        let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
        let before = t.kind.clone();
        if !(t.move_path_anchors(&refs, d) && type_path_in_reach(t)) {
            t.kind = before;
            return Err(bad(C, "no such path anchor, or the path would reach past the canvas"));
        }
        refresh_bounds(t);
        Ok(((), false))
    })?;
    ok()
}

fn set_path_handle(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.setPathHandle";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = super::draw2::usize_opt(p, "subpath", C)?.unwrap_or(0);
    let ai = index_opt(p, "anchor", C)?.ok_or_else(|| bad(C, "missing anchor"))?;
    let out = super::object::choice(p, C, "which", &["in", "out"])? != Some("in");
    let pos = craft_geom::Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let independent = switch_or(p, "independent", false, C)?;
    let symmetric = switch_or(p, "symmetric", false, C)?;
    if symmetric && independent {
        return Err(bad(C, "`independent` and `symmetric` cannot both be true"));
    }
    let proportional = super::path::is_proportional(p, pos, C)?;
    let node = s.doc()?.doc.node(id);
    let on_path = matches!(node.map(|n| &n.kind), Some(NodeKind::Text(t)) if matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. }));
    if !on_path || node.is_some_and(|n| n.extras().perspective.is_some()) {
        return Err(bad(C, "not type on a path outside perspective"));
    }
    if node.is_some_and(super::fitted_text::follows) {
        return Err(bad(C, super::fitted_text::EDIT_ITS_PATH));
    }
    if proportional
        && let Some(path) = node.and_then(|n| n.anchor_path())
        && let Some(a) = path.subpaths.get(si).and_then(|sp| sp.anchors.get(ai))
        && !(if out { a.has_out() } else { a.has_in() })
    {
        return Err(super::path::no_handle_to_scale(C));
    }
    // A handle moved to where it is is no undo step.
    edit_if_nodes_changed(s, "Reshape Type Path", &[id], |doc| {
        let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
        let placed = if proportional {
            t.scale_path_handles((si, ai), out, pos)
        } else {
            t.set_path_handle_with_symmetry((si, ai), out, pos, independent, symmetric)
        };
        if placed && type_path_in_reach(t) {
            refresh_bounds(t);
            if crate::sanity::objects_in_range(doc, &[id]) {
                return Ok(((), false));
            }
        }
        Err(bad(C, "no such path anchor, or the path would reach past the canvas"))
    })?;
    ok()
}

#[cfg(test)]
use vectorcraft_engine_art::type_layout::testing as block;
pub(super) use vectorcraft_engine_art::type_layout::{BLOCK_SIZES, auto_height_frame, block_fit_metrics, refresh_bounds_with_layout};
#[cfg(test)]
pub(crate) use vectorcraft_engine_art::type_layout::{COLUMN_LAYOUTS, FULL_SEARCH, MEASURED};
pub(crate) use vectorcraft_engine_art::type_layout::{
    given_leading_to_line_gap, needed_room, refresh_bounds, refresh_bounds_for_first_frame, refresh_with_given_leading, refresh_with_leading,
    type_path_in_reach,
};
#[cfg(test)]
mod block_tests;
mod realign;
pub(crate) use realign::realign_in_place;

/// Width of the first line and of the space it can fill, with `tracking` on the first paragraph.
/// The third value is where the first line ends in the plain text.
fn headline_fit(t: &TextObject, tracking: f64) -> Option<(f64, f64, usize)> {
    let mut probe = t.clone();
    let para_end = probe.plain_text().find('\n').unwrap_or(usize::MAX);
    vectorcraft_text::edit::style_range(&mut probe.runs, 0, para_end.min(vectorcraft_text::edit::runs_len(&t.runs)), |st| st.tracking = tracking);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe);
    let cell = lay.frames.first()?;
    let line = lay.lines.first()?;
    let para = t.para_at(0);
    let avail = cell.width() - 2.0 * t.area.inset - para.laid_out_left_indent() - para.right_indent;
    Some((line.x1 - line.x0, avail, line.end))
}

fn fit_headline(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.fitHeadline";
    let ids = text_targets(s, p, C)?;
    let d = &s.doc()?.doc;
    let mut plans = vec![];
    for id in &ids {
        let Some(NodeKind::Text(t)) = d.node(*id).map(|n| &n.kind) else { continue };
        if !matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }) {
            continue;
        }
        // Largest tracking that keeps the first paragraph on one line (bisection). The layout
        // drops lines that overflow the frame, so a frame one line tall hides the wrapped rest:
        // "one line" means the first line reaches the end of the first paragraph.
        let para_end = t.plain_text().find('\n').unwrap_or(t.plain_text().len());
        let one_line = |tr: f64| headline_fit(t, tr).is_some_and(|(_, _, end)| end >= para_end);
        let (mut lo, mut hi) = (-200.0, 2000.0);
        if !one_line(lo) {
            continue;
        }
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if one_line(mid) { lo = mid } else { hi = mid }
        }
        plans.push((*id, (lo * 10.0).floor() / 10.0));
    }
    let first = plans.first().map(|p| p.1).ok_or_else(|| bad(C, "select area type whose first line can fit its frame"))?;
    // A headline that already has its fitted tracking is no undo step.
    let fitted: Vec<NodeId> = plans.iter().map(|(id, _)| *id).collect();
    edit_if_nodes_changed(s, "Fit Headline", &fitted, |d| {
        for (id, tr) in &plans {
            if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                let end = t.plain_text().find('\n').unwrap_or(usize::MAX).min(vectorcraft_text::edit::runs_len(&t.runs));
                vectorcraft_text::edit::style_range(&mut t.runs, 0, end, |st| st.tracking = *tr);
                refresh_bounds(t);
            }
        }
        Ok(((), false))
    })?;
    Ok(json!({ "tracking": first }))
}

#[cfg(test)]
mod headline_tests {
    use super::*;

    #[test]
    fn fit_headline_fills_the_first_line() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let id = s
            .execute("text.create", &json!({"x": 10, "y": 10, "text": "HEADLINE\nbody text", "size": 24, "area": {"width": 300, "height": 120}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let tr = s.execute("text.fitHeadline", &json!({})).unwrap()["tracking"].as_f64().unwrap();
        assert!(tr > 100.0, "a short word spreads out: {tr}");
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!() };
        let (w, avail, end) = headline_fit(t, tr).unwrap();
        assert_eq!(end, 8);
        assert!(avail - w < 30.0, "{w} of {avail}");
        assert_eq!(t.runs.last().unwrap().style.tracking, 0.0, "the body keeps its tracking");
    }

    #[test]
    fn fit_headline_fills_even_when_the_frame_holds_one_line() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let id = s
            .execute("text.create", &json!({"x": 10, "y": 10, "text": "NEON DRIVE", "size": 36, "area": {"width": 240, "height": 50}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let tr = s.execute("text.fitHeadline", &json!({})).unwrap()["tracking"].as_f64().unwrap();
        assert!(tr < 1500.0, "a frame one line tall must not push the tracking to the ceiling: {tr}");
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!() };
        let (w, avail, end) = headline_fit(t, tr).unwrap();
        assert_eq!(end, 10);
        assert!(avail - w < 5.0, "{w} of {avail}");
    }
}

#[cfg(test)]
mod ruby_tests {
    use super::*;

    #[test]
    fn omitted_ruby_layout_refuses_outline_conversion_with_a_specific_signal() {
        let mut layout = vectorcraft_text::TextLayout::default();
        assert!(require_complete_ruby_layout(&layout).is_ok(), "complete ordinary output remains convertible");
        layout.ruby_omitted = true;
        let error = require_complete_ruby_layout(&layout).unwrap_err();
        assert!(is_incomplete_outline_refusal(&error));
        assert!(!is_incomplete_outline_refusal(&EngineError::Other("another outline refusal".into())));
    }
}
