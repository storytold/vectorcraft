//! Type › Compare Fonts…: one text object set in two to six fonts, to look at side by side and
//! keep one. The comparison changes no document: [`text_in_font`] sets a scratch copy of the text
//! in a font, which the app draws over the canvas, so nothing of it reaches the saved file,
//! exports, the Layers panel or the undo history. `text.keepFont` then gives the text itself the
//! font chosen, in one undo step if it changes, and [`text_in_font`] shows what that command makes.
//! `text.compareFonts` answers how the text comes out in each font, for scripts.
//!
//! A font applies to every run. Without an explicit style, each run keeps its style or takes the
//! closest one available. A matching face can keep its stored name and settings, including aliases.
//! An unavailable family is replaced even when the substitute face matches. Missing glyph
//! protection can retain the old font.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, union_opt};
use serde_json::{Value, json};
use vectorcraft_color::{GradientKind, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeId, NodeKind, TextKind, TextObject};
use vectorcraft_text::{FontDb, FontFace, FontMatch, is_format_control};

use super::fonts::{changed_ruby_fonts, family_to_set, font_unavailable, run_fonts, warn_set_fonts};
use super::typecmd::{change_font, edit_if_nodes_changed, refresh_bounds, with_overflow};
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_doc, named_id, text_param};

/// The fewest and the most fonts one comparison takes.
pub const FONTS: std::ops::RangeInclusive<usize> = 2..=6;

const COMPARE: &str = "text.compareFonts";
const KEEP: &str = "text.keepFont";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "text.compareFonts",
            "Compare Fonts",
            [],
            None,
            "{id?: a text object (default: the one object selected), fonts: [{font: family (any of its names), style?}] (2 to 6, each family and style pair once)} how the text comes out in each font, without changing the document (the Type menu's Compare Fonts… shows the same on the canvas): the chosen family applies to every run; with style every run takes that style, without it each keeps its own style or the closest one the family has. Matching faces keep their stored names, variation axes and font version unless the family is missing or an explicit style replaces a substituted style; other runs lose their axes and version. Missing lists characters the font has no glyph for, excluding whitespace and controls; with Enable Missing Glyph Protection on they stay in the font they had when that font has them. A letter and its marks in one run are left out when the font draws them with composed letters. So is a bracket set right to left when the font has the one that mirrors it. Ruby readings follow their base characters' font. Text threaded through several frames flows through all of them, and bounds is a box that holds all the frame named by id paints before its opacity mask, and can take in letters without paint (null only when nothing of it is drawn). An error when the object is not a text object, when neither it nor any frame of its thread holds text, or when it or another frame of its thread is locked or hidden, on a locked artboard (unless it is new art there that is still selected), or in a locked or hidden group or layer; when a family or style isn't available (including any font folder problems), when a composite font of the document has the family's own name, which hides that font, and when a composite font is given a style → {id, fonts: [{font, style?, bounds: {x, y, width, height} | null, missing: [character]}]}; text.keepFont keeps one of them",
            has_doc,
            compare
        ),
        cmd!(
            "text.keepFont",
            "Keep Font",
            [],
            None,
            "{id?: a text object (default: the one object selected), font: family (any of its names), style?} set all the text of the object, and of every frame of its thread, in one font as text.compareFonts shows it. Without style each character keeps its own style or the closest one the family has. Matching faces keep their stored names, variation axes and font version unless the family is missing or an explicit style replaces a substituted style; other runs lose their axes and version. One undo step, none when nothing changes. An error when neither the object nor any frame of its thread holds text. The other errors are the same as for text.compareFonts → {ids: [the object, or every frame of its thread], overflow?: [ids whose text no longer fits], fontChanged: bool (as text.setStyle), warning?, warningDetails?: [each warning by itself]}",
            has_doc,
            keep
        ),
    ]
}

/// A font of a comparison, its names spelled as the font database has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontChoice {
    pub font: String,
    /// The style every character takes; `None`: each keeps its own, or the closest one there is.
    pub style: Option<String>,
}

impl FontChoice {
    /// Resolves the requested family and optional style.
    pub fn parse(p: &Value, command: &str) -> Result<Self> {
        let font = text_param(p, "font", command)?.map(str::trim).filter(|f| !f.is_empty()).ok_or_else(|| bad(command, "`font` is required"))?;
        let style = text_param(p, "style", command)?;
        let db = FontDb::global();
        let known = db.has_family(font).then(|| family_to_set(db, font, style.unwrap_or("Regular"), command)).transpose()?.flatten();
        let (family, composite) = known.ok_or_else(|| font_unavailable(command, format!("font family `{font}` is not available")))?;
        if composite {
            if style.is_some() {
                return Err(bad(command, format!("`{family}` is a composite font, which has no styles: leave `style` out")));
            }
            return Ok(Self { font: family, style: None });
        }
        let style = match style {
            Some(style) => Some(
                db.styles(&family)
                    .into_iter()
                    .find(|s| s.eq_ignore_ascii_case(style))
                    .ok_or_else(|| font_unavailable(command, format!("style `{style}` of `{family}` is not available")))?,
            ),
            None => None,
        };
        Ok(Self { font: family, style })
    }

    /// The params `text.keepFont` takes to keep this font for `id`.
    pub fn keep_params(&self, id: NodeId) -> Value {
        let mut p = json!({ "id": id.0, "font": self.font });
        if let Some(style) = &self.style {
            p["style"] = json!(style);
        }
        p
    }

    /// The family, with the style after it when there is one.
    pub fn name(&self) -> String {
        match &self.style {
            Some(style) => format!("{} {style}", self.font),
            None => self.font.clone(),
        }
    }
}

/// What to compare: a text object and the fonts to set it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub id: NodeId,
    pub fonts: Vec<FontChoice>,
}

impl Comparison {
    /// The comparison `p` asks for as `text.compareFonts` takes it, checked against the active
    /// document. No text is set yet.
    pub fn parse(s: &Session, p: &Value) -> Result<Self> {
        let _lent = FontDb::global().lend_document_composite_fonts(&s.doc()?.doc.composite_fonts);
        let id = target(s, p, COMPARE)?;
        let (least, most) = (*FONTS.start(), *FONTS.end());
        let given = p.get("fonts").and_then(Value::as_array).ok_or_else(|| bad(COMPARE, "`fonts` must be a list of {font, style?}"))?;
        if !FONTS.contains(&given.len()) {
            return Err(bad(COMPARE, format!("`fonts` must name {least} to {most} fonts, not {}", given.len())));
        }
        let mut fonts: Vec<FontChoice> = Vec::with_capacity(given.len());
        for f in given {
            if !f.is_object() {
                return Err(bad(COMPARE, "`fonts` must be a list of {font, style?}"));
            }
            let choice = FontChoice::parse(f, COMPARE)?;
            if fonts.contains(&choice) {
                return Err(bad(COMPARE, format!("`fonts` names `{}` twice", choice.name())));
            }
            fonts.push(choice);
        }
        Ok(Self { id, fonts })
    }
}

fn text_of(d: &Document, id: NodeId) -> Option<&TextObject> {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t),
        _ => None,
    }
}

/// The one selected object of the active document when it is a text object: what Compare Fonts…
/// works on. An object of a symbol instance's art, which can't be edited, does not count.
pub fn selected_text(s: &Session) -> Option<NodeId> {
    let st = s.active()?;
    let mut selected = st.selection.objects.iter();
    let id = *selected.next()?;
    (selected.next().is_none() && st.selection.symbol_part.is_none() && text_of(&st.doc, id).is_some()).then_some(id)
}

/// The frames of the thread text object `id` is in, in order, else `id` alone.
pub fn frames(d: &Document, id: NodeId) -> Vec<NodeId> {
    let story = super::threads::story_of(d, id);
    if story.is_empty() { vec![id] } else { story }
}

/// Resolves the named or selected text object. At least one frame must hold text, and every frame
/// must be unlocked and visible.
fn target(s: &Session, p: &Value, command: &str) -> Result<NodeId> {
    let d = &s.doc()?.doc;
    let id = match named_id(p)? {
        Some(id) => id,
        None => selected_text(s).ok_or_else(|| bad(command, "select one text object, or give its `id`"))?,
    };
    if d.node(id).is_none() {
        return Err(EngineError::NoNode(id));
    }
    if text_of(d, id).is_none() {
        return Err(bad(command, "the object is not a text object"));
    }
    let frames = frames(d, id);
    if !frames.iter().any(|f| text_of(d, *f).is_some_and(|t| t.runs.iter().any(|r| !r.text.is_empty()))) {
        return Err(bad(command, "the text object is empty"));
    }
    check_frame_access(d, frames).map_err(|reason| bad(command, reason))?;
    Ok(id)
}

/// Whether `text.compareFonts` takes text object `id` of the active document, before any fonts are chosen.
pub fn check_text(s: &Session, id: NodeId) -> Result<()> {
    target(s, &json!({ "id": id.0 }), COMPARE).map(drop)
}

/// Checks that every frame and its ancestors are unlocked and visible, and that artboard locks permit editing.
pub fn check_frame_access(d: &Document, frames: impl IntoIterator<Item = NodeId>) -> std::result::Result<(), &'static str> {
    let locks = d.artboards.iter().any(|a| a.locked).then(|| d.locked_artboards());
    let mut hidden = false;
    for id in frames {
        let path = d.index_path(id).ok_or("the text frame is missing")?;
        let mut nodes = d.layers.as_slice();
        for &index in &path {
            let node = nodes.get(index).ok_or("the text frame is missing")?;
            if node.locked {
                return Err("the text is locked");
            }
            hidden |= !node.visible;
            nodes = node.children().map_or(&[], Vec::as_slice);
        }
        // Artboard locks apply to the layer object, with the usual exception for new art.
        if let Some(locks) = &locks
            && d.layer_object_at(&path).is_some_and(|node| locks.holds(node))
        {
            return Err("the text is on a locked artboard");
        }
    }
    if hidden { Err("the text is hidden") } else { Ok(()) }
}

/// A text object as it comes out in a font.
#[derive(Clone, Debug)]
pub struct ComparedText {
    pub node: Arc<Node>,
    /// A box in document points that holds all the frame paints before its opacity mask, and can
    /// take in letters without paint; `None` only when nothing of it is drawn.
    pub bounds: Option<Rect>,
    /// Characters the font lacks, listed once each.
    pub missing: Vec<char>,
}

/// Text object `id` of `d` set in `font`, as `text.keepFont` sets it: on a copy, so `d` stays as it
/// is. Text threaded through several frames flows through all of them, and `id` shows its part.
/// `protect`: Enable Missing Glyph Protection. `None` when `id` is no text object.
pub fn text_in_font(d: &Document, id: NodeId, font: &FontChoice, protect: bool) -> Option<ComparedText> {
    text_of(d, id)?;
    // The canvas calls this outside any command; Auto Size measures against the document's limit.
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(d.coord_limit());
    let _lent = FontDb::global().lend_document_composite_fonts(&d.composite_fonts);
    let mut copy = d.clone();
    let (mut missing, mut listed) = (Vec::new(), HashSet::new());
    let mut changes = FontChanges::new();
    let mut changed = false;
    for frame in frames(d, id) {
        let Some(NodeKind::Text(t)) = copy.node_mut(frame).map(|n| &mut n.kind) else { continue };
        let set = set_frame_font(t, font, protect, &mut changes, |text| add_missing(text, &mut missing, &mut listed)).0;
        if !set {
            // The stored bounds can be older than a change of the fonts or the hyphenation exceptions.
            refresh_bounds(t);
        }
        changed |= set;
    }
    if changed {
        super::fileio::reflow_edited_threads(d, &mut copy);
    }
    let node = copy.node_arc(id)?.clone();
    let bounds = comparison_bounds(&copy, &node, text_of(&copy, id)?);
    Some(ComparedText { node, bounds, missing })
}

/// [`ComparedText::bounds`] of `node`, whose text is `text`.
fn comparison_bounds(doc: &Document, node: &Node, text: &TextObject) -> Option<Rect> {
    if !node.visible || node.opacity <= 0.0 {
        return None;
    }
    let frame = node.type_path_shape();
    let has_effects = |n: &Node| {
        n.appearance.effects.iter().any(|e| e.visible)
            || n.appearance
                .items
                .iter()
                .any(|i| vectorcraft_render::effects::draws_effects(n, i) && i.opacity() > 0.0 && i.effects().iter().any(|e| e.visible))
    };
    if has_effects(node) || frame.as_ref().is_some_and(has_effects) {
        return vectorcraft_render::painted_extent(doc, node);
    }
    let frame_paints = frame.as_ref().is_some_and(|frame| appearance_paints(&frame.appearance));
    let text = doc.inline_resolved(text);
    let object_paints = appearance_paints(&node.appearance);
    let color = color_glyph_ink(&text);
    let ink = if object_paints || character_or_inline_paint(&text) {
        vectorcraft_render::effects::preview::text_ink_in(&text, Affine::IDENTITY)
    } else {
        None
    };
    if !frame_paints && ink.is_none() && color.is_none() {
        return None;
    }
    if object_paints || frame_paints || node.projection().is_some() || text.runs.iter().any(|r| r.inline.is_some()) {
        return vectorcraft_render::painted_extent(doc, node);
    }
    let reach = text.char_paint_reach();
    union_opt(ink.map(|ink| ink.inflate(reach, reach)), color)
}

fn paint_visible(paint: &Paint) -> bool {
    match paint {
        Paint::None => false,
        Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform => !g.has_only_transparent_stops(),
        _ => true,
    }
}

fn appearance_paints(appearance: &Appearance) -> bool {
    appearance.items.iter().any(|i| i.opacity() > 0.0 && vectorcraft_render::effects::paints(i) && paint_visible(i.paint()))
}

/// Character paint also draws underlines and strikethroughs.
fn character_or_inline_paint(text: &TextObject) -> bool {
    text.runs.iter().any(|r| {
        r.inline.is_some() || (!r.text.is_empty() && (paint_visible(&r.style.fill) || (r.style.has_stroke() && paint_visible(&r.style.stroke))))
    })
}

/// Color glyphs that paint even when the run has no paint.
fn color_glyph_ink(text: &TextObject) -> Option<Rect> {
    let layout = vectorcraft_text::layout(FontDb::global(), text);
    layout
        .glyphs
        .iter()
        .filter(|g| !g.off_path)
        .flat_map(|g| {
            let image = g.placed_image().map(|(image, xf)| (text.xf * xf).transform_rect_bbox(image.rect()));
            let color = g.placed_colour(text.xf).and_then(|art| art.visual_bounds());
            [image, color]
        })
        .flatten()
        .reduce(|a, b| a.union(b))
}

// For one choice, caches the new style by source family, style, and base face.
type FontChanges = HashMap<(String, String, Option<u32>), Option<String>>;

/// Keeps the run's font settings when its stored name still fits the choice.
fn apply_font(st: &mut CharStyle, file_face: Option<&Arc<FontFace>>, font: &FontChoice, changes: &mut FontChanges) -> bool {
    let db = FontDb::global();
    let embedded = file_face.cloned().or_else(|| st.file_font_id.filter(|&id| db.is_file_font(id)).and_then(|id| db.face_by_id(id)));
    // Compare the base face so keeping it also keeps its variation settings.
    let old = embedded.clone().or_else(|| db.face_version(&st.font_family, &st.font_style, st.font_version.as_deref()));
    let key = (st.font_family.clone(), st.font_style.clone(), old.as_ref().map(|face| face.id()));
    let changed_style = changes.entry(key).or_insert_with(|| {
        let mut next = st.clone();
        let old_composite = embedded.is_none().then(|| db.composite_font(&st.font_family)).flatten();
        if font.style.is_none() && embedded.is_none() && old_composite.is_none() {
            next.font_style = db.canonical(&st.font_family, &st.font_style).1;
        }
        change_font(&mut next, Some(&font.font), font.style.as_deref());
        let same_face = match (old_composite.as_ref(), db.composite_font(&next.font_family)) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, &new),
            (None, None) => old.as_ref().is_some_and(|old| db.face(&next.font_family, &next.font_style).is_some_and(|new| Arc::ptr_eq(old, &new))),
            _ => false,
        };
        let keep_name = embedded.is_some()
            || old_composite.is_some()
            || db.resolve(&st.font_family, &st.font_style).is_some_and(|(_, matched)| match matched {
                FontMatch::Exact => true,
                FontMatch::Style => font.style.is_none(),
                FontMatch::Missing => false,
            });
        (!(same_face && keep_name)).then_some(next.font_style)
    });
    let Some(style) = changed_style.as_deref() else { return false };
    change_font(st, Some(&font.font), Some(style));
    st.file_font_id = None;
    true
}

/// Sets the frame's font and reports the text before glyph protection.
fn set_frame_font(
    t: &mut TextObject,
    font: &FontChoice,
    protect: bool,
    changes: &mut FontChanges,
    requested: impl FnOnce(&TextObject),
) -> (bool, Vec<(usize, usize)>) {
    let before = t.clone();
    let db = FontDb::global();
    let file = db.file_faces(t);
    let changed_runs: Vec<_> = t
        .runs
        .iter_mut()
        .enumerate()
        .filter_map(|(i, r)| apply_font(&mut r.style, file.get(i).and_then(Option::as_ref), font, changes).then_some(i))
        .collect();
    // Check the requested font without carried faces that would take over its new name.
    let mut dropped = false;
    let rebound = if changed_runs.is_empty() { Vec::new() } else { db.file_faces(t) };
    if !rebound.is_empty()
        && let Some(fonts) = &mut t.file_fonts
    {
        fonts.fonts.retain(|f| {
            let remove = changed_runs.iter().any(|&i| {
                let st = &t.runs[i].style;
                f.family == st.font_family && f.style == st.font_style && rebound.get(i).is_some_and(Option::is_some)
            });
            dropped |= remove;
            !remove
        });
    }
    if !changed_runs.is_empty() {
        // Runs that now have one style are one run, so a letter and a mark from two fonts join.
        vectorcraft_text::edit::normalize(&mut t.runs);
    }
    requested(t);
    let kept = if protect && (dropped || before.runs != t.runs) { super::textedit::protect_missing_glyphs(&before, t) } else { Vec::new() };
    // Restore carried references needed by the protected runs in their original order.
    if dropped
        && !kept.is_empty()
        && let Some(fonts) = &mut t.file_fonts
        && let Some(original) = &before.file_fonts
    {
        let protected: Vec<_> = kept.iter().flat_map(|&(a, b)| vectorcraft_text::edit::slice_runs(&t.runs, a, b)).collect();
        fonts.fonts = original
            .fonts
            .iter()
            .filter(|f| fonts.fonts.contains(f) || protected.iter().any(|r| r.style.font_family == f.family && r.style.font_style == f.style))
            .cloned()
            .collect();
    }
    if !kept.is_empty() && before.runs != t.runs {
        // Protection merges runs even when it restores every changed character.
        let mut original = before.runs.clone();
        vectorcraft_text::edit::normalize(&mut original);
        if original == t.runs {
            t.runs.clone_from(&before.runs);
        }
    }
    let changed = before.file_fonts != t.file_fonts || before.runs != t.runs;
    if changed {
        refresh_bounds(t);
    }
    (changed, kept)
}

/// Adds missing visible characters once each.
fn add_missing(text: &TextObject, missing: &mut Vec<char>, listed: &mut HashSet<char>) {
    let db = FontDb::global();
    let file = vectorcraft_text::in_file_fonts(db, text);
    let text = file.as_ref().map_or(text, |(text, _)| text);
    add_missing_in_text(db, text, missing, listed);
    if !matches!(text.kind, TextKind::OnPath { .. }) {
        // Where each run ends, so that long text with many readings does not walk its runs for each one.
        let ends: Vec<usize> = text
            .runs
            .iter()
            .scan(0, |end, run| {
                *end += run.text.len();
                Some(*end)
            })
            .collect();
        for span in text.ruby.iter().filter(|span| span.start < span.end) {
            // A reading takes the style of the run that holds the start of its base.
            let Some(run) = text.runs.get(ends.partition_point(|end| *end <= span.start)) else { continue };
            add_missing_in_text(db, &TextObject::point(Point::ZERO, &span.text, run.style.clone()), missing, listed);
        }
    }
}

fn add_missing_in_text(db: &FontDb, text: &TextObject, missing: &mut Vec<char>, listed: &mut HashSet<char>) {
    let split = db.composite_split(text);
    let text = split.as_ref().map_or(text, |(split, _)| split);
    let undrawn = vectorcraft_text::undrawn_in_text(text, |style| db.style_face(style));
    missing.extend(undrawn.into_iter().filter(|&c| !c.is_whitespace() && !c.is_control() && !is_format_control(c) && listed.insert(c)));
}

fn compare(s: &mut Session, p: &Value) -> Result<Value> {
    let Comparison { id, fonts } = Comparison::parse(s, p)?;
    let protect = s.prefs.missing_glyph_protection;
    let d = &s.doc()?.doc;
    let fonts: Vec<Value> = fonts
        .iter()
        .filter_map(|f| {
            let text = text_in_font(d, id, f, protect)?;
            let mut v = json!({
                "font": f.font,
                "bounds": text.bounds.map(|b| json!({ "x": b.x0, "y": b.y0, "width": b.width(), "height": b.height() })),
                "missing": text.missing,
            });
            if let Some(style) = &f.style {
                v["style"] = json!(style);
            }
            Some(v)
        })
        .collect();
    Ok(json!({ "id": id.0, "fonts": fonts }))
}

fn keep(s: &mut Session, p: &Value) -> Result<Value> {
    let id = target(s, p, KEEP)?;
    let doc = s.doc()?.doc.clone();
    let _lent = FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
    let font = FontChoice::parse(p, KEEP)?;
    let ids = frames(&doc, id);
    let protect = s.prefs.missing_glyph_protection;
    let mut set = BTreeSet::new();
    let mut taken = super::textedit::FamilyTaken::default();
    edit_if_nodes_changed(s, "Character", &ids, |d| {
        let mut changed_ids = Vec::new();
        let mut changes = FontChanges::new();
        for &id in &ids {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { continue };
            let before = t.runs.clone();
            let (changed, kept) = set_frame_font(t, &font, protect, &mut changes, |_| {});
            // A graph label with characters that keep their font leaves the font of its kind alone.
            if changed && kept.is_empty() {
                changed_ids.push(id);
            }
            taken.add(&before, t, &kept);
            if kept.is_empty() {
                set.extend(t.runs.iter().flat_map(run_fonts));
            } else {
                let len = vectorcraft_text::edit::runs_len(&t.runs);
                let styled = super::textedit::unprotected_runs(&t.runs, 0, len, &kept);
                set.extend(styled.iter().flat_map(run_fonts));
            }
            set.extend(changed_ruby_fonts(t, &before));
        }
        let changes = RefCell::new(changes);
        let labels_changed = super::graph::capture_label_styles_given(d, &changed_ids, &|st| {
            apply_font(st, None, &font, &mut changes.borrow_mut());
        });
        Ok(((), labels_changed))
    })?;
    let mut out = with_overflow(s, &ids, json!({ "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() }));
    out["fontChanged"] = json!(taken.any());
    warn_set_fonts(&mut out, set);
    Ok(out)
}

#[cfg(test)]
mod tests;
