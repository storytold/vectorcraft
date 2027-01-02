//! Character panel: font family / style, size, leading, kerning, tracking, vertical and horizontal
//! scale, baseline shift, character rotation, the anti-aliasing method and the All Caps, Small Caps,
//! Superscript, Subscript, Underline and Strikethrough toggles and the Language menu. With no type
//! selected they set the type made next ([`sets_new_type`]).

use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Weak};

// PLAN: assumed the framework paths below (craft::text::ui re-exports, craft_ui widgets and runtime, craft::font_manager).
use craft::behavior::{CancelReason, EditEvent, GestureId, Mixed, Preview};
use craft::font_manager::axes::{FontAxis, NamedInstance, OpticalSize};
use craft::font_manager::picker::{FilterLayout, FontScript};
use craft::keymap::CommandRef;
use craft::text::ui::DocUnit;
use craft::text::ui::character::{
    AxesLayout, BaselinePosition, Caps, CharacterChange, CharacterControls, CharacterControlsOutput, CharacterRows, CharacterValues, FaceAxes,
    FontHeightReference as HeightReference, FontPickerSource, Kerning, Leading, SIZE_PRESETS, keys,
};
use craft::text::ui::type_options::TextAntiAlias;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Lazy, LeastWidth, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field as FormField;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{Env, LengthUnits, UnitKind};
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, NumberPick, TextField};
use craft_geom::Point;
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_doc::setup::{LANGUAGES, char_language_name};
use vectorcraft_doc::text::TypeAntiAlias;
use vectorcraft_doc::{CharStyle, Document, NodeId, NodeKind, RubyAlign, RubyPosition, RubySpan, Selection, SymbolPart, TextKind, TextObject};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::clipboard::Clipboard;
use vectorcraft_engine::cmd::type_selection::{CARET_KERNING, TYPE_SELECTION};
use vectorcraft_tools::{Mods, ToolKey};

// PLAN: assumed crate::edits::{apply_event, EditPath} (wg.A16, widgets-w13).
use super::Live;
use crate::VectorcraftApp;
use crate::edits::{
    EditPath, apply_event, blank_commit, commit_panel_preview, end_preview, removed_preview_may_commit, restart_scope, settle_open_preview,
    settle_other_preview,
};
use crate::font_menu;
use crate::panels::{option_rows, pstate, set_pstate};

/// The stored character style: the selected range's (or the caret's) while the Type
/// tool edits text, else the first selected text object's first run (including groups). With it, the paragraph
/// attributes of the paragraph the selection starts in (else of the first paragraph).
/// Font/paragraph controls and named-style capture use this; dimensional fields use `shared_effective`.
pub(crate) fn text_style(app: &VectorcraftApp) -> Option<(CharStyle, vectorcraft_doc::ParaStyle)> {
    let state = app.session.active()?;
    // Hover changes the canvas, but the picker compares its next row click against the committed font. The
    // range is clamped to that document's text too, which a preview's reflow of a threaded story shortens.
    text_style_in(app, state, field_range_doc(app, state))
}

/// [`text_style`] read from `doc`.
fn text_style_in(app: &VectorcraftApp, state: &DocState, doc: &vectorcraft_doc::Document) -> Option<(CharStyle, vectorcraft_doc::ParaStyle)> {
    if let Some((id, a, b)) = editing_in(app, doc)
        && let Some(NodeKind::Text(t)) = doc.node(id).map(|n| &n.kind)
    {
        return Some((vectorcraft_text::edit::insertion_style(&t.runs, a, b), t.para_at(t.paragraphs_in(a, a).start).clone()));
    }
    let NodeKind::Text(t) = &first_selected_text_node_in(doc, &state.selection)?.kind else { return None };
    Some((t.first_style(), t.para_at(0).clone()))
}

/// Whether the character settings chosen now are for the type the Type tools make next
/// (`text.newTypeStyle`): a document is open, the Type tool edits no text, and no type object is
/// selected, alone or in a group. Other selected objects do not matter, except an object of a
/// symbol instance's art.
pub(crate) fn sets_new_type(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.selection.symbol_part.is_none() && story_frames(st).is_empty())
        && text_editing(app).is_none()
        && text_editing_shown(app).is_none()
}

/// The character style the Character and OpenType panels show: [`text_style`]'s, else with no type
/// selected the one new type gets ([`sets_new_type`]), as it was before a font menu's hover preview.
pub(crate) fn char_style(app: &VectorcraftApp) -> Option<CharStyle> {
    text_style(app).map(|(style, _)| style).or_else(|| new_type_style(app))
}

/// The style new type gets, while [`sets_new_type`].
fn new_type_style(app: &VectorcraftApp) -> Option<CharStyle> {
    let st = app.session.active().filter(|_| sets_new_type(app))?;
    let hovered = st.interaction.as_ref().filter(|_| font_menu::owns_preview(app));
    app.session.new_type_char_style(hovered.map_or(&st.new_type_attrs, |it| &it.new_type_attrs))
}

/// Chooses the character settings `p` for new type.
fn set_new_type(app: &mut VectorcraftApp, mut p: Value) -> Result<Value, String> {
    if let Some(params) = p.as_object_mut() {
        // Dynamic Text's Line Gap belongs to a frame, which new type does not have yet.
        params.remove("keepLineGap");
    }
    app.run("text.newTypeStyle", p)
}

/// The command a font or size row of the Type menu runs: on the selected type, or for new type.
pub(crate) fn type_row_command(app: &VectorcraftApp) -> &'static str {
    if sets_new_type(app) { "text.newTypeStyle" } else { "text.setStyle" }
}

fn character_field_doc<'a>(app: &VectorcraftApp, state: &'a DocState) -> &'a vectorcraft_doc::Document {
    state.interaction.as_ref().filter(|_| font_menu::owns_preview(app)).map_or(&state.doc, |preview| &preview.doc)
}

/// The document whose text the Type tool's range names for the fields: the one a font preview began from, else
/// [`edited_doc`].
fn field_range_doc<'a>(app: &VectorcraftApp, state: &'a DocState) -> &'a vectorcraft_doc::Document {
    if font_menu::owns_preview(app) { character_field_doc(app, state) } else { edited_doc(state) }
}

/// The character style [`font_menu::font_fields`] shows: [`char_style`]'s, or, during a wheel run over them, the
/// style the selected characters have in the notch's preview, which can move them on to the next frame of their
/// story. The family picker cancels a wheel run whose field is given a family other than the run's first or latest.
/// The preview supplies the family and style readout throughout the wheel run.
pub(crate) fn font_field_style(app: &VectorcraftApp) -> Option<CharStyle> {
    let preview = || {
        let state = app.session.active()?;
        let run = state.interaction.as_ref().filter(|it| it.label == font_menu::PREVIEW_LABEL && !font_menu::owns_preview(app))?;
        // At a caret the run sets the whole frame, so the characters left there have its style.
        let range = editing_in(app, &run.doc).filter(|&(_, a, b)| b > a)?;
        let (frame, a, b) = reflowed(&run.doc, &state.doc, range).first().copied()?;
        let NodeKind::Text(text) = &state.doc.node(frame)?.kind else { return None };
        Some(vectorcraft_text::edit::insertion_style(&text.runs, a, b))
    };
    preview().or_else(|| char_style(app))
}

/// The family and the style the font fields show for `style`, the one typed text takes ([`char_style`],
/// [`font_field_style`]): its own, and after Select All in a threaded story with no text, `None` (a mixed value) for
/// each of the two that the frames differ in.
pub(crate) fn shown_font(app: &VectorcraftApp, style: &CharStyle) -> (Option<String>, Option<String>) {
    let frames = empty_story_frames(app);
    let shared = |name: fn(&CharStyle) -> &String| {
        let differs = frames.iter().flat_map(|t| &t.runs).any(|run| name(&run.style) != name(style));
        (!differs).then(|| name(style).clone())
    };
    (shared(|s| &s.font_family), shared(|s| &s.font_style))
}

/// The font styles offered for `style`, the one typed text takes: its family's, and while [`shown_font`] shows a mixed
/// family, those that every frame's family has, since a chosen style leaves each frame its family. A style that every
/// frame has stays listed, so that the select shows it.
pub(crate) fn style_choices(app: &VectorcraftApp, style: &CharStyle) -> Vec<String> {
    let db = vectorcraft_text::FontDb::global();
    let mut styles = db.styles(&style.font_family);
    let (family, shown) = shown_font(app, style);
    if family.is_none()
        && let Some(shared) = shown.as_ref().filter(|shared| !styles.contains(shared))
    {
        styles.push(shared.clone());
    }
    for family in empty_story_families(app).iter().filter(|family| **family != style.font_family) {
        let own = db.styles(family);
        styles.retain(|name| shown.as_ref() == Some(name) || own.iter().any(|s| s.eq_ignore_ascii_case(name)));
    }
    styles
}

/// The font families of the frames of the empty story Select All has selected, each once; empty for any other
/// selection. With the shown font they decide [`style_choices`].
pub(crate) fn empty_story_families(app: &VectorcraftApp) -> Vec<String> {
    let frames = empty_story_frames(app);
    let mut seen = HashSet::new();
    let families = frames.iter().flat_map(|t| &t.runs).map(|run| &run.style.font_family);
    families.filter(|family| seen.insert(*family)).cloned().collect()
}

/// The frames of the story Select All has selected ([`text_story`]) as the fields read them, while none holds text;
/// else empty.
fn empty_story_frames(app: &VectorcraftApp) -> Vec<&TextObject> {
    let (Some(state), Some(story)) = (app.session.active(), text_story(app)) else { return Vec::new() };
    let doc = field_range_doc(app, state);
    let text = |id: NodeId| match &doc.node(id)?.kind {
        NodeKind::Text(t) => Some(t.as_ref()),
        _ => None,
    };
    let frames: Vec<&TextObject> = story.into_iter().filter_map(text).collect();
    if frames.iter().any(|t| t.runs.iter().any(|run| !run.text.is_empty())) { Vec::new() } else { frames }
}

/// The first selected text descendant, shared by Character and Paragraph controls.
pub(crate) fn first_selected_text(app: &VectorcraftApp) -> Option<&vectorcraft_doc::TextObject> {
    match &first_selected_text_node(app)?.kind {
        NodeKind::Text(t) => Some(t.as_ref()),
        _ => None,
    }
}

/// The node of [`first_selected_text`]: the first text object among the selected objects and
/// their descendants, in selection order, then paint order within each selected object.
fn first_selected_text_node(app: &VectorcraftApp) -> Option<&vectorcraft_doc::Node> {
    let st = app.session.active()?;
    first_selected_text_node_in(&st.doc, &st.selection)
}

pub(crate) fn first_selected_text_node_in<'a>(doc: &'a Document, selection: &Selection) -> Option<&'a vectorcraft_doc::Node> {
    for node in selection.objects.iter().filter_map(|id| doc.node(*id)) {
        let mut text = None;
        node.walk(&mut |n| {
            if text.is_none() && matches!(n.kind, NodeKind::Text(_)) {
                text = Some(n);
            }
        });
        if text.is_some() {
            return text;
        }
    }
    None
}

/// A boolean on every selected text object (`Some(true)` / `Some(false)`), or `None` when they
/// differ. When the Type tool edits text, only that object counts.
pub(crate) fn shared_text_flag(app: &VectorcraftApp, f: impl Fn(&vectorcraft_doc::TextObject) -> bool) -> Option<bool> {
    if let Some((id, _, _)) = text_editing(app) {
        return app.session.active().and_then(|st| st.doc.node(id)).and_then(|n| match &n.kind {
            NodeKind::Text(t) => Some(f(t)),
            _ => None,
        });
    }
    let st = app.session.active()?;
    let mut value: Option<bool> = None;
    let mut mixed = false;
    let mut saw = false;
    for node in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        node.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                saw = true;
                if mixed {
                    return;
                }
                let v = f(t);
                match value {
                    None => value = Some(v),
                    Some(a) if a == v => {}
                    Some(_) => mixed = true,
                }
            }
        });
    }
    if !saw || mixed { None } else { value }
}

/// `f` of the character styles the panels act on: the runs the Type tool's selection covers (the
/// caret's style at a caret), else every run of every frame of the selected stories
/// ([`selected_stories`]), else the style new type gets ([`sets_new_type`]). `None` (a blank field)
/// where they differ, or without a document.
pub(crate) fn shared<T: PartialEq>(app: &VectorcraftApp, f: impl Fn(&CharStyle) -> T) -> Option<T> {
    shared_styles(app, |_, _, style, _| Some(f(style)))
}

/// [`shared`] of the selected or edited type only: `None` with no type.
pub(crate) fn shared_in_type<T: PartialEq>(app: &VectorcraftApp, f: impl Fn(&CharStyle) -> T) -> Option<T> {
    if sets_new_type(app) { None } else { shared(app, f) }
}

/// The fonts (family and style) of the character styles of the selected or edited type
/// ([`shared`]), each once, in the order the runs come. Empty with no type.
pub(crate) fn selected_fonts(app: &VectorcraftApp) -> Vec<(String, String)> {
    if sets_new_type(app) {
        return Vec::new();
    }
    let fonts = std::cell::RefCell::new(Vec::<(String, String)>::new());
    shared_styles(app, |_, _, style, _| {
        let mut fonts = fonts.borrow_mut();
        if !fonts.iter().any(|(family, face)| *family == style.font_family && *face == style.font_style) {
            fonts.push((style.font_family.clone(), style.font_style.clone()));
        }
        Some(())
    });
    fonts.into_inner()
}

/// Dimensional controls use document units and tolerate arithmetic roundoff when comparing
/// compensated runs. Keep raw styles available to font/paragraph controls and style definitions,
/// even if a collapsed affine prevents editing dimensions.
fn shared_effective(app: &VectorcraftApp, f: impl Fn(&CharStyle) -> f64) -> Option<f64> {
    shared_styles(app, |t, _, style, _| t.effective_char_style(style).map(|s| Metric(f(&s)))).map(|v| v.0)
}

/// The Leading shown: each character's own, or for Auto leading the share of the em size their
/// font height reference gives them ([`vectorcraft_text::FontDb::em_size`]) that their paragraph's
/// Justification › Auto Leading sets, as the layout uses. An inline graphic keeps its size.
pub(crate) fn shared_leading(app: &VectorcraftApp) -> Option<f64> {
    let db = vectorcraft_text::FontDb::global();
    shared_styles(app, |t, para, style, inline| {
        let s = t.effective_char_style(style)?;
        let em = if inline { s.size } else { db.em_size(&s, t.vertical) };
        Some(Metric(para.effective_leading(&CharStyle { size: em, ..s })))
    })
    .map(|v| v.0)
}

pub(crate) struct Metric(pub(crate) f64);

impl PartialEq for Metric {
    fn eq(&self, other: &Self) -> bool {
        (self.0 - other.0).abs() <= 1e-9 * self.0.abs().max(other.0.abs()).max(1.0)
    }
}

/// The value of `f` shared by the character styles in the selection, with each text object,
/// paragraph (a run that spans paragraphs counts once for each) and inline-graphic flag.
/// Once the values differ, evaluating further styles cannot change the shared result.
pub(super) fn shared_styles<T: PartialEq>(
    app: &VectorcraftApp,
    f: impl Fn(&vectorcraft_doc::TextObject, &vectorcraft_doc::ParaStyle, &CharStyle, bool) -> Option<T>,
) -> Option<T> {
    let mut acc = Shared::None;
    each_style(app, |t, para, style, inline| {
        if !matches!(acc, Shared::Differ) {
            acc.add(f(t, para, style, inline));
        }
    });
    acc.value().flatten()
}

/// Whether `f` holds for any of the character styles [`shared`] reads.
#[cfg(test)]
fn any_style(app: &VectorcraftApp, f: impl Fn(&CharStyle) -> bool) -> bool {
    let mut any = false;
    each_style(app, |_, _, style, _| any = any || f(style));
    any
}

/// Call `f` with each character style the panels act on, as [`shared_styles`] describes: the
/// caret's style with the caret's paragraph at a Type tool caret, else each piece of the runs the Type tool's selection
/// covers (every run of every frame, empty ones included, after Select All in threaded text: [`text_story`]), else of
/// every run of every frame of the selected stories, else once with the style new type gets ([`sets_new_type`]), on
/// empty point type.
pub(super) fn each_style(app: &VectorcraftApp, mut f: impl FnMut(&vectorcraft_doc::TextObject, &vectorcraft_doc::ParaStyle, &CharStyle, bool)) {
    let Some(st) = app.session.active() else {
        return;
    };
    let doc = character_field_doc(app, st);
    let text = |id: NodeId| match doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t),
        _ => None,
    };
    if let Some(range @ (id, start, end)) = editing_in(app, field_range_doc(app, st)) {
        // After Select All in threaded text: all the text of every frame of the story, whose edited frame can be empty.
        if let Some(story) = text_story(app) {
            for t in story.into_iter().filter_map(text) {
                each_paragraph_run(t, None, |para, style, inline| f(t, para, style, inline));
            }
            return;
        }
        let pieces = shown_characters(st, range);
        if end <= start && font_menu::owns_preview(app) {
            if let Some(t) = text(id) {
                let para = t.plain_text().get(..start).map_or(0, |s| s.bytes().filter(|&c| c == b'\n').count());
                f(t, t.para_at(para), &vectorcraft_text::edit::insertion_style(&t.runs, start, end), false);
            }
            return;
        }
        if end <= start {
            if let Some(&(id, a, b)) = pieces.first()
                && let Some(t) = text(id)
                && let Some((frame, caret, _)) = shown_paragraphs(app).and_then(|pieces| pieces.first().copied())
                && let Some(paragraph_text) = text(frame)
            {
                let para = paragraph_text.para_at(paragraph_text.paragraphs_in(caret, caret).start);
                f(t, para, &vectorcraft_text::edit::insertion_style(&t.runs, a, b), false);
            }
            return;
        }
        for (id, a, b) in pieces {
            if let Some(t) = text(id) {
                each_paragraph_run(t, Some((a, b)), |para, style, inline| f(t, para, style, inline));
            }
        }
    } else if let Some(style) = new_type_style(app) {
        let t = TextObject::point(Point::ZERO, "", style);
        f(&t, t.para_at(0), &t.first_style(), false);
    } else {
        for t in story_frames(st).iter().filter_map(|id| text(*id)) {
            each_paragraph_run(t, None, |para, style, inline| f(t, para, style, inline));
        }
    }
}

/// `f` of the paragraph and style of each piece of `t`'s runs that lies in one paragraph (a
/// paragraph's closing line break belongs to it), and whether the run is an inline graphic: the
/// pieces within bytes `a..b`, or with no range every run's, empty ones included. With no range, a
/// final empty paragraph (the text ends in a line break) counts too, with the style of the run
/// before it, as the caret there types.
pub(crate) fn each_paragraph_run<'a>(
    t: &'a vectorcraft_doc::TextObject,
    range: Option<(usize, usize)>,
    mut f: impl FnMut(&'a vectorcraft_doc::ParaStyle, &'a CharStyle, bool),
) {
    let (mut end, mut para) = (0, 0);
    // The style of the last character and whether it is a line break: the paragraph after it has
    // no characters of its own.
    let mut last: Option<(&'a CharStyle, bool)> = None;
    for r in &t.runs {
        if r.text.is_empty() {
            if range.is_none_or(|(a, b)| a < end && end < b) {
                f(t.para_at(para), &r.style, r.inline.is_some());
            }
            continue;
        }
        for piece in r.text.split_inclusive('\n') {
            let start = end;
            end += piece.len();
            if range.is_none_or(|(a, b)| start < b && end > a) {
                f(t.para_at(para), &r.style, r.inline.is_some());
            }
            para += usize::from(piece.ends_with('\n'));
            last = Some((&r.style, piece.ends_with('\n')));
        }
    }
    if range.is_none()
        && let Some((style, true)) = last
    {
        f(t.para_at(para), style, false);
    }
}

/// The value a run of styles share so far ([`shared`]).
pub(crate) enum Shared<T> {
    None,
    Same(T),
    Differ,
}

impl<T: PartialEq> Shared<T> {
    pub(crate) fn add(&mut self, v: T) {
        match self {
            Shared::None => *self = Shared::Same(v),
            Shared::Same(x) if *x != v => *self = Shared::Differ,
            _ => {}
        }
    }
    pub(crate) fn value(self) -> Option<T> {
        match self {
            Shared::Same(v) => Some(v),
            _ => None,
        }
    }
}

fn style(app: &mut VectorcraftApp, p: Value) {
    char_cmd(app, "text.setStyle", p);
}
pub(crate) fn format(app: &mut VectorcraftApp, p: Value) {
    char_cmd(app, "text.setFormat", p);
}

/// [`format`] that returns the command's result: `text.setRangeStyle` on the range the Type tool
/// has selected (the whole text when nothing is selected) while it edits text, else
/// `text.setFormat` on the selected stories ([`selected_stories`]), or `text.newTypeStyle` with no
/// type selected.
pub(crate) fn run_format(app: &mut VectorcraftApp, p: Value) -> Result<Value, String> {
    let editing = text_editing_kept(app)?;
    run_format_after_typing(app, p, editing)
}

fn run_format_after_typing(app: &mut VectorcraftApp, mut p: Value, editing: Option<(NodeId, usize, usize)>) -> Result<Value, String> {
    let Some((id, a, b)) = editing else {
        if sets_new_type(app) {
            return set_new_type(app, p);
        }
        target_selected_stories(app, &mut p);
        return app.run("text.setFormat", p);
    };
    if let Some(first) = text_story(app).and_then(|story| story.first().copied()) {
        return story_style(app, first, p);
    }
    p["id"] = json!(id.0);
    if b > a {
        p["start"] = json!(a);
        p["end"] = json!(b);
    }
    run_on_text(app, "text.setRangeStyle", p)
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) enum FormatTarget {
    Objects(Vec<NodeId>, Option<SymbolPart>),
    Story(Vec<NodeId>),
    Range(NodeId, usize, usize),
    /// The type made next, with no type selected ([`sets_new_type`]).
    NewType,
}

fn format_target(app: &VectorcraftApp, editing: Option<(NodeId, usize, usize)>) -> FormatTarget {
    if let Some((id, start, end)) = editing {
        return text_story(app).map_or(FormatTarget::Range(id, start, end), FormatTarget::Story);
    }
    if sets_new_type(app) {
        return FormatTarget::NewType;
    }
    let mut ids = selected_stories(app);
    ids.sort_unstable_by_key(|id| id.0);
    let part = app.session.active().and_then(|st| st.selection.symbol_part.clone());
    FormatTarget::Objects(ids, part)
}

pub(crate) fn format_target_kept(app: &mut VectorcraftApp) -> Result<FormatTarget, String> {
    let editing = text_editing_kept(app)?;
    Ok(format_target(app, editing))
}

/// What a character field edits, as its edit target: the document, how many times File › Revert,
/// Undo or Redo and other rollbacks (`DocState::rollbacks`) replaced its content (after which a node
/// id can name another object), as [`crate::panels::SelectionTarget`] counts them, and the
/// text the changes go to ([`format_target`]): the range or story the Type tool has selected, else
/// the selected stories, else new type. With `caret` set, a caret keeps its offset, since the Character panel's
/// Kerning field sets the pair at the caret ([`set_kerning`]). Without it, a caret and a range over
/// the whole text both key as all of the text, which is what `text.setStyle` changes at a caret
/// ([`range_style`]). A field drops a value typed and not yet committed when this changes, even
/// where the new text has the same value.
pub(crate) fn character_target(app: &VectorcraftApp, caret: bool) -> Option<(u64, u64, u64, u64, FormatTarget)> {
    let st = app.session.active()?;
    // The range [`text_editing`] clamps to the stored text, or, while typing isn't in the document
    // yet, the Type tool's own offsets, which can reach into that typing, clamped to
    // the length the text has with it ([`pending_text_len`]). The same characters key the same
    // whether a drag or Select All, whose end lies past the text, selected them.
    let o = app.session.tool_options();
    let offset = |k: &str| o.get(k).and_then(Value::as_u64).map_or(0, |v| v as usize);
    let doc = field_range_doc(app, st);
    let editing = editing_in(app, doc).map(|(id, a, b)| {
        let (a, b, len) = if unapplied_typing(app, st) {
            let (a, b) = (offset("start"), offset("end"));
            pending_text_len(st, id).map_or((a, b, None), |len| (a.min(len), b.min(len), Some(len)))
        } else {
            let len = doc.node(id).and_then(|node| match &node.kind {
                NodeKind::Text(t) => Some(vectorcraft_text::edit::runs_len(&t.runs)),
                _ => None,
            });
            (a, b, len)
        };
        if caret || (b > a && !(a == 0 && len.is_some_and(|len| b >= len))) { (id, a, b) } else { (id, 0, 0) }
    });
    Some((st.uid, st.reverts, st.history_restores, st.rollbacks, format_target(app, editing)))
}

/// Apply a settings dialog to its opening text only. Compare before keeping typing so a
/// refused confirmation on different text does not commit that text's in-progress edit.
pub(crate) fn run_format_at_target(app: &mut VectorcraftApp, p: Value, target: &FormatTarget) -> Result<Value, String> {
    check_format_target(app, target)?;
    let editing = text_editing_kept(app)?;
    same_format_target(format_target(app, editing), target)?;
    run_format_after_typing(app, p, editing)
}

/// Refuses when the text the panels act on now is not `target`, the text a settings dialog opened on.
pub(crate) fn check_format_target(app: &VectorcraftApp, target: &FormatTarget) -> Result<(), String> {
    same_format_target(format_target(app, command_text_editing(app)?), target)
}

fn same_format_target(current: FormatTarget, target: &FormatTarget) -> Result<(), String> {
    if &current != target { Err(tl!("The selected text changed. Restore the selection to continue.").to_owned()) } else { Ok(()) }
}

/// The command and parameters that set the character attributes `p` on `target`, as
/// [`run_format_after_typing`] sends them for the same text: `text.setFormat` on the selected
/// stories, else `text.setRangeStyle` on every frame of the story or on the range the Type tool
/// selects (all of the text at a caret), or `text.newTypeStyle` for new type. A settings dialog previews and keeps them with
/// [`crate::dialogs::preview::LivePreview`].
pub(crate) fn format_command(target: &FormatTarget, mut p: Value) -> (&'static str, Value) {
    match target {
        FormatTarget::NewType => ("text.newTypeStyle", p),
        FormatTarget::Objects(ids, part) => {
            if part.is_none() && !ids.is_empty() {
                p["ids"] = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
                p[TYPE_SELECTION] = json!(true);
            }
            ("text.setFormat", p)
        }
        FormatTarget::Story(frames) => {
            if let Some(first) = frames.first() {
                p["id"] = json!(first.0);
                p["story"] = json!(true);
                p[TYPE_SELECTION] = json!(true);
            }
            ("text.setRangeStyle", p)
        }
        FormatTarget::Range(id, a, b) => {
            p["id"] = json!(id.0);
            p[TYPE_SELECTION] = json!(true);
            if b > a {
                p["start"] = json!(a);
                p["end"] = json!(b);
            }
            ("text.setRangeStyle", p)
        }
    }
}

/// The Tate-chu-yoko Settings Up/Down and Left/Right the characters the panels act on share
/// ([`shared`]), in document points; `None` where they differ, or without a document.
pub(crate) fn shared_tcy_offsets(app: &VectorcraftApp) -> (Option<f64>, Option<f64>) {
    (shared_effective(app, |s| s.tcy_up_down), shared_effective(app, |s| s.tcy_left_right))
}

/// The Warichu Settings the characters the panels act on share ([`shared`]): Lines, Line Gap (document
/// points), Scale (percent), Alignment and the Line Breaking Options (characters before and after a
/// break); `None` for each that differs, or without a document.
pub(crate) struct SharedWarichu {
    pub lines: Option<u8>,
    pub gap: Option<f64>,
    pub scale: Option<f64>,
    pub align: Option<vectorcraft_doc::WarichuAlign>,
    pub chars_before: Option<u8>,
    pub chars_after: Option<u8>,
}

pub(crate) fn shared_warichu(app: &VectorcraftApp) -> SharedWarichu {
    SharedWarichu {
        lines: shared(app, |s| s.warichu_lines),
        gap: shared_effective(app, |s| s.warichu_gap),
        scale: shared(app, |s| s.warichu_scale),
        align: shared(app, |s| s.warichu_align),
        chars_before: shared(app, |s| s.warichu_chars_before),
        chars_after: shared(app, |s| s.warichu_chars_after),
    }
}

/// Apply character attributes: to the selected range while the Type tool edits text (the whole
/// object when nothing is selected), else to every frame of the selected stories
/// ([`selected_stories`]), or to new type with no type selected.
fn char_cmd(app: &mut VectorcraftApp, cmd: &str, mut p: Value) {
    if text_editing(app).is_none() && text_editing_shown(app).is_some() && !app.text_preview {
        // The Type tool's range is not in one frame of the text the preview runs on.
        app.status(vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
        return;
    }
    if sets_new_type(app) {
        set_new_type(app, p).ok();
        return;
    }
    if text_editing(app).is_none() && !(app.text_preview && text_editing_shown(app).is_some()) {
        target_selected_stories(app, &mut p);
        app.run(cmd, p).ok();
        return;
    }
    range_style(app, p);
}

/// Set the Kerning field's `value` (a number, "auto", or "optical"). At a caret in text the Type tool edits
/// it is the pair kerning after the character before the caret, as Alt+←/→ steps it
/// (`type.step`), or at the start of a line the space before the character after it, where Auto
/// and Optical set no space (#5111); nowhere to set at an empty line's start. Else it is a
/// character attribute like the others: the selected range, the whole threaded story after Select All,
/// or all the text.
fn set_kerning(app: &mut VectorcraftApp, value: Value) {
    let Ok(editing) = text_editing_kept(app) else { return };
    let Some(range @ (id, a, _)) = editing else {
        format(app, json!({"kerning": value}));
        return;
    };
    if !at_caret(app, range) {
        range_style(app, json!({"kerning": value}));
        return;
    }
    let Some(NodeKind::Text(t)) = app.session.active().and_then(|st| command_text_doc(st).node(id)).map(|n| &n.kind) else { return };
    let Some((target, before)) = vectorcraft_text::edit::caret_kerning_target(&t.plain_text(), a) else { return };
    let mut params = json!({"id": id.0, "start": target.start, "end": target.end});
    if before {
        params["kerningBefore"] = json!(value.as_f64().unwrap_or(0.0));
        if value.is_string() {
            params[CARET_KERNING] = value;
        }
    } else {
        params["kerning"] = value;
    }
    run_on_text(app, "text.setRangeStyle", params).ok();
}

/// [`caret_kerning_with`], with the kerning the layout gives a pair that Metrics or Optical kerns.
#[cfg(test)]
fn caret_kerning(app: &mut VectorcraftApp) -> Option<(f64, bool)> {
    caret_kerning_with(app, true)
}

/// The kerning at the caret, in 1/1000 em, using the layout the canvas draws: the pair before it,
/// or at the start of a line the space before the character after it. While a field's gesture previews, the pair is the
/// one [`set_kerning`] sets, in the frame the preview moved it to. Without `auto`, a pair that Metrics or Optical kerns
/// gives 0 in place of the kerning the layout gives it, and the text is not laid out.
fn caret_kerning_with(app: &mut VectorcraftApp, auto: bool) -> Option<(f64, bool)> {
    let state = app.session.active()?;
    let range_doc = field_range_doc(app, state);
    let range @ (id, a, _) = editing_in(app, range_doc)?;
    if !at_caret(app, range) {
        return None;
    }
    let NodeKind::Text(edited) = &range_doc.node(id)?.kind else { return None };
    let (target, before) = vectorcraft_text::edit::caret_kerning_target(&edited.plain_text(), a)?;
    let (id, start, a) = shown_pieces(state, (id, target.start, target.end)).first().copied()?;
    let NodeKind::Text(t) = &character_field_doc(app, state).node(id)?.kind else { return None };
    let style = vectorcraft_text::edit::style_at(&t.runs, start + 1);
    if before {
        return Some((style.kerning_before, false));
    }
    if let Some(v) = style.kerning {
        return Some((v, false));
    }
    if !auto {
        return Some((0.0, true));
    }
    let key = (state.uid, state.revision, id, a);
    // PLAN: assumed app.canvas.caret_kerning: Option<((u64, u64, NodeId, usize), f64)> (ty.S18).
    if let Some((cached_key, value)) = app.canvas.caret_kerning
        && cached_key == key
    {
        return Some((value, true));
    }
    let original = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let value = vectorcraft_engine::cmd::effective_kerning(vectorcraft_text::FontDb::global(), t, &original, start, a);
    let value = value.round();
    app.canvas.caret_kerning = Some((key, value));
    Some((value, true))
}

/// The faces Type › Bold and Type › Italic switch to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Bold,
    Italic,
}

/// Words of a style name that set its weight: a style without any is the family's regular weight.
const WEIGHTS: [&str; 16] = [
    "thin",
    "hairline",
    "extralight",
    "ultralight",
    "light",
    "book",
    "medium",
    "semibold",
    "demibold",
    "demi",
    "bold",
    "extrabold",
    "ultrabold",
    "heavy",
    "black",
    "ultra",
];

/// Words that name the regular weight, upright: not part of what Bold and Italic keep.
const PLAIN: [&str; 5] = ["regular", "normal", "roman", "plain", "upright"];

/// A style name's (bold, regular weight, italic, the other words): `Bold Italic` is (true, false,
/// true, []), `Narrow Italic` (false, true, true, ["narrow"]), `SemiBold` (false, false, false, []).
fn face_of(style: &str) -> (bool, bool, bool, Vec<String>) {
    let words: Vec<String> = style.split([' ', '-', '_']).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect();
    let italic = words.iter().any(|w| w == "italic" || w == "oblique");
    let bold = words.iter().any(|w| w == "bold");
    let regular = !words.iter().any(|w| WEIGHTS.contains(&w.as_str()));
    let mut rest: Vec<String> =
        words.into_iter().filter(|w| !WEIGHTS.contains(&w.as_str()) && !PLAIN.contains(&w.as_str()) && w != "italic" && w != "oblique").collect();
    rest.sort();
    (bold, regular, italic, rest)
}

/// The style of `styles` that is bold (else of regular weight) and italic (else upright), with the
/// same other words as style `like` (a Narrow face stays Narrow, a plain one plain).
fn pick_face<'a>(styles: &'a [String], bold: bool, italic: bool, like: &str) -> Option<&'a str> {
    let (.., keep) = face_of(like);
    styles
        .iter()
        .map(String::as_str)
        .filter(|s| {
            let (b, r, i, rest) = face_of(s);
            i == italic && (if bold { b } else { r }) && rest == keep
        })
        // `Regular` before `Regular Text`-like doubles: the plainest name is the family's own face.
        .min_by_key(|s| s.len())
}

/// Type › Bold and Type › Italic (Cmd+Shift+B / Cmd+Shift+I while the Type tool edits text, as in
/// page layout apps): the family's own Bold or Italic face for the text the panels act on (for new
/// type with no type selected), or back
/// to its regular weight (upright) when it already is bold (italic). No fake bold or slant: a family
/// without that face is left as it is, and the message says so (#724).
pub(crate) fn toggle_face(app: &mut VectorcraftApp, face: Face) -> Result<Value, String> {
    // A face missing from the text on show leaves the field's preview open for cancellation.
    if let Some(st) = app.session.active().filter(|st| gesture_base(st).is_some()) {
        toggled_face(text_style_in(app, st, &st.doc).map(|(style, _)| style).or_else(|| new_type_style(app)), face)?;
    }
    // Typing that isn't in the document yet is applied before the text is read.
    text_editing_kept(app)?;
    let name = toggled_face(char_style(app), face)?;
    style(app, json!({ "style": name }));
    Ok(json!({ "style": name }))
}

/// The face [`toggle_face`] sets on text of `style`, or the message when the family has none.
fn toggled_face(style: Option<CharStyle>, face: Face) -> Result<String, String> {
    let s = style.ok_or("select some type first")?;
    let styles = vectorcraft_text::FontDb::global().styles(&s.font_family);
    let (bold, _, italic, _) = face_of(&s.font_style);
    let (want_bold, want_italic) = match face {
        Face::Bold => (!bold, italic),
        Face::Italic => (bold, !italic),
    };
    let Some(name) = pick_face(&styles, want_bold, want_italic, &s.font_style) else {
        let wanted = match (want_bold, want_italic) {
            (true, true) => "Bold Italic",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (false, false) => "Regular",
        };
        return Err(format!("{} has no {} style", s.font_family, wanted));
    };
    Ok(name.to_string())
}

/// The Character panel fields that the Highlight Font Name, Highlight Font Size (Type › Size ›
/// Other…), Highlight Kerning and Highlight Tracking commands give the keyboard focus
/// ([`highlight`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    /// The font family menu: it opens, and its search field takes the focus.
    FontName,
    FontSize,
    Kerning,
    Tracking,
}

impl Field {
    /// The document key the panel's field carries, which [`show`] focuses.
    fn key(self) -> craft::behavior::DocKey {
        match self {
            Field::FontName => keys::FAMILY,
            Field::FontSize => keys::SIZE,
            Field::Kerning => keys::KERNING,
            Field::Tracking => keys::TRACKING,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Field::FontName => "fontName",
            Field::FontSize => "fontSize",
            Field::Kerning => "kerning",
            Field::Tracking => "tracking",
        }
    }
}

/// `type.highlightFontName`, `type.highlightFontSize`, `type.highlightKerning` and
/// `type.highlightTracking`: show the Character panel if it is hidden (a shown one is activated,
/// so its floating window comes forward), and give `field` the keyboard focus when the panel next
/// draws it, a number field with its value selected (typing replaces it, Enter applies it).
/// With no type selected the field sets new type. Without a document the panel shows, nothing takes
/// the focus and the command fails. → `{field}`.
pub(crate) fn highlight(app: &mut VectorcraftApp, field: Field) -> Result<Value, String> {
    // `window.panel` would hide a floating panel in front of its window, or an open flyout.
    if crate::panel_docking::visible(app, "character") {
        app.run("window.panel.activate", json!({"panel": "character"}))?;
    } else {
        crate::panel_docking::reveal_panel(app, "character")?;
    }
    if char_style(app).is_none() {
        app.character_focus = None;
        return Err("select some type first".into());
    }
    app.character_focus = Some(field);
    Ok(json!({ "field": field.name() }))
}

/// `type.underline` (Cmd+Shift+U): what the Underline button does, on the text the panels act on.
/// Returns whether the text is now underlined: off only when every character was underlined.
pub(crate) fn toggle_underline(app: &mut VectorcraftApp) -> Result<Value, String> {
    // Typing that isn't in the document yet is applied before the text is read.
    text_editing_kept(app)?;
    char_style(app).ok_or("select some type first")?;
    let on = shared(app, |s| s.underline) != Some(true);
    run_format(app, json!({"underline": on}))?;
    Ok(json!(on))
}

/// `type.superscript` (Cmd+Shift+=) and `type.subscript` (Cmd+Alt+Shift+=): what the Superscript
/// or Subscript button does, on the text the panels act on. Returns the position the text now
/// has: `"normal"` only when every character had `position`, else `position`. It needs type: with
/// none selected its keys zoom, and the panel's buttons set the position of new type.
pub(crate) fn toggle_position(app: &mut VectorcraftApp, position: &str) -> Result<Value, String> {
    // Typing that isn't in the document yet is applied before the text is read.
    text_editing_kept(app)?;
    text_style(app).ok_or("select some type first")?;
    let change = position_toggle(shared_position(app), position);
    let to = change["position"].clone();
    run_format(app, change)?;
    Ok(to)
}

/// `text.setRangeStyle` with `p` on the range the Type tool has selected (the whole text when
/// nothing is selected). Does nothing unless the Type tool edits text.
pub(crate) fn range_style(app: &mut VectorcraftApp, p: Value) {
    let Ok(Some((id, a, b))) = text_editing_kept(app) else { return };
    if let Some(first) = text_story(app).and_then(|story| story.first().copied()) {
        story_style(app, first, p).ok();
        return;
    }
    let mut q = p;
    q["id"] = json!(id.0);
    if b > a {
        q["start"] = json!(a);
        q["end"] = json!(b);
    }
    run_on_text(app, "text.setRangeStyle", q).ok();
}

// ---------- gestures over threaded type ----------

/// The undo step of a field's gesture over threaded type, named as the text commands name theirs.
const GESTURE_LABEL: &str = "Character";

/// Applies one event of a field that sets the type, through `apply`, which runs a value's command with [`run_on_text`].
/// A gesture is one undo step ([`apply_event`]). A value can move characters of threaded type from one frame to another,
/// and the Type tool's range names bytes of its own frame. So while the Type tool edits one frame of a threaded story,
/// each value of a gesture is a preview on the text the gesture began with, and the release runs the last value's
/// command on that text. A change to the Type tool's target keeps the preview as its own undo step. A target change
/// or a closed interaction stops later values and leaves typing open. A cancel ends only a preview the gesture owns.
pub(crate) fn apply_text_event<V: Clone>(app: &mut VectorcraftApp, event: &EditEvent<V>, apply: impl Fn(&mut VectorcraftApp, &V)) {
    if let EditEvent::Begin { id, .. } = event
        && !app.settled_previews.contains(id)
    {
        settle_other_preview(app, Some(id));
    }
    let id = event.id().filter(|id| {
        !app.settled_previews.contains(id) && (app.edit_previews.contains_key(id) || (!app.edit_scopes.contains_key(id) && edits_threaded_frame(app)))
    });
    let Some(id) = id else { return apply_event(app, event, &EditPath::Scope, &mut |app, value, _| apply(app, value)) };
    let retargeted = matches!(event, EditEvent::Update { .. } | EditEvent::Commit { .. })
        && app.edit_previews.get(&id).is_some_and(|open| crate::edits::is_open(open, app) && !open.matches_text_target(app));
    if retargeted {
        settle_open_preview(app, id);
        app.settled_previews.insert(id);
    }
    if retargeted || app.edit_previews.get(&id).is_some_and(|open| !crate::edits::is_open(open, app)) {
        if matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. }) {
            app.edit_previews.remove(&id);
            app.settled_previews.remove(&id);
        }
        if matches!(event, EditEvent::Commit { .. }) {
            app.canvas.committed_preview = false;
        }
        return;
    }
    // Typing in progress is kept as its own undo step: the value previews on the text it leaves.
    if matches!(event, EditEvent::Update { .. } | EditEvent::Commit { .. }) {
        end_typing(app);
    }
    let owned = removed_preview_may_commit(app, id);
    if matches!(event, EditEvent::Cancel { .. }) && !owned {
        app.edit_previews.remove(&id);
        app.settled_previews.remove(&id);
        return;
    }
    apply_event(app, event, &EditPath::Preview, &mut |app, value, phase| match phase {
        Live::Dragging => {
            if let Err(e) = begin_gesture_preview(app) {
                app.status(e);
                return;
            }
            app.text_preview = true;
            apply(app, value);
            app.text_preview = false;
        }
        Live::Released => {
            // A press on the canvas can also keep a preview the gesture joins without recording it.
            if std::mem::take(&mut app.canvas.committed_preview) {
                return;
            }
            if owned {
                end_preview(app, CancelReason::Dismissed);
            } else {
                font_menu::cancel_preview(app);
            }
            apply(app, value);
        }
    });
}

/// Applies one event of a number field that sets the type, as [`apply_text_event`] does. A field whose number is deleted
/// gives the number it showed when the edit began, or no value where the text differs. The text then goes back to what it
/// was when the edit began, so a value the text takes from elsewhere is not set on it, and a field left blank keeps it
/// so. Typing in progress is kept as its own undo step when the edit begins, so taking the number back leaves the typed
/// characters.
pub(crate) fn apply_text_number(app: &mut VectorcraftApp, event: &EditEvent<Option<f64>>, apply: impl Fn(&mut VectorcraftApp, f64)) {
    let blank = blank_commit(event);
    let event = blank.as_ref().unwrap_or(event);
    if let EditEvent::Begin { id, before, .. } = event
        && !app.settled_previews.contains(id)
    {
        app.text_number_start = if let Mixed::Same(Some(number)) = before { Some((*id, *number)) } else { None };
        end_typing(app);
    }
    let taken_back = match event {
        EditEvent::Update { id, value, .. } if value.is_none_or(|number| app.text_number_start == Some((*id, number))) => Some(*id),
        _ => None,
    };
    if let Some(id) = taken_back
        && !app.edit_scopes.contains_key(&id)
        && take_back_text_preview(app, id)
    {
        return;
    }
    apply_text_event(app, event, |app, value| {
        if taken_back.is_some_and(|id| restart_scope(app, id)) {
            return;
        }
        if let Some(number) = *value {
            apply(app, number);
        }
    });
}

/// Ends the preview gesture `id` owns without keeping it, so the gesture's next value previews on the text the gesture
/// began with. A preview that another edit has changed or taken over stays. Returns false, and does nothing, when the
/// Type tool's target has changed: [`apply_text_event`] then keeps the preview as its own undo step.
///
/// When the preview made no objects, every node ID still names the same object, so the count of rollbacks stays as it
/// was. The count is part of the field's target ([`character_target`]), and the field keeps its blank draft with it.
fn take_back_text_preview(app: &mut VectorcraftApp, id: GestureId) -> bool {
    if app.edit_previews.get(&id).is_some_and(|open| crate::edits::is_open(open, app) && !open.matches_text_target(app)) {
        return false;
    }
    if removed_preview_may_commit(app, id) {
        app.edit_previews.remove(&id);
        let count = |app: &VectorcraftApp| app.session.active().map(|st| (st.uid, st.doc.peek_next_id(), st.rollbacks));
        let before = count(app);
        end_preview(app, CancelReason::Dismissed);
        if let Some((uid, next_id, rollbacks)) = before
            && let Some(st) = app.session.active_mut().filter(|st| st.uid == uid && st.doc.peek_next_id() == next_id)
        {
            st.rollbacks = rollbacks;
        }
    }
    true
}

/// Whether a field can preview edits to one frame of a threaded story. It can do so with no open interaction,
/// during typing or a field's gesture, or during a font picker hover that the gesture dismisses.
fn edits_threaded_frame(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    (st.interaction.as_ref().is_none_or(|it| it.label == "Typing") || gesture_base(st).is_some() || font_menu::owns_preview(app))
        && text_story(app).is_none()
        && text_editing(app).is_some_and(|(id, ..)| st.doc.story_of(id).len() >= 2)
}

/// Opens the interaction a gesture previews on ([`gesture_base`]). A command from outside the gesture runs as its own
/// undo step under it, as it does under a dialog's preview.
fn begin_gesture_preview(app: &mut VectorcraftApp) -> Result<(), String> {
    font_menu::cancel_preview(app);
    app.begin_interaction(GESTURE_LABEL)?;
    app.session.move_dialog_text_place_to_base();
    if let Some(it) = app.session.active_mut().and_then(|st| st.interaction.as_mut()) {
        it.label = GESTURE_LABEL.into();
        it.dialog = true;
        it.dialog_preview = false;
        it.keep_on_switch = true;
        it.field_preview = true;
    }
    Ok(())
}

/// The document the gesture in progress previews on ([`apply_text_event`]).
fn gesture_base(st: &DocState) -> Option<&Arc<vectorcraft_doc::Document>> {
    st.interaction.as_ref().filter(|it| it.label == GESTURE_LABEL && it.dialog && !it.dialog_preview).map(|it| &it.doc)
}

/// The document a command on the Type tool's text changes: the one a field's gesture previews on, whose frames can hold
/// other characters than they show, else the document.
pub(crate) fn edited_doc(st: &DocState) -> &Arc<vectorcraft_doc::Document> {
    gesture_base(st).unwrap_or(&st.doc)
}

/// The document a panel or menu text command changes: the document without a dialog's live preview while that preview
/// keeps outside edits as steps of their own ([`crate::dialogs::preview::LivePreview::keep_outside_edits`]), else
/// [`edited_doc`].
pub(crate) fn command_text_doc(st: &DocState) -> &Document {
    st.interaction.as_ref().filter(|it| it.dialog && it.dialog_preview).map_or(edited_doc(st).as_ref(), |it| it.doc.as_ref())
}

/// Runs `cmd` with `params` on the text the Type tool edits: as the preview of the gesture whose value
/// [`apply_text_event`] applies, else as a command, whose result it returns. An action that records the command changes
/// the text selected when it plays ([`TYPE_SELECTION`]).
pub(crate) fn run_on_text(app: &mut VectorcraftApp, cmd: &str, mut params: Value) -> Result<Value, String> {
    params[TYPE_SELECTION] = json!(true);
    if std::mem::take(&mut app.text_preview) {
        return super::try_live_run(app, GESTURE_LABEL, cmd, params, Live::Dragging).map(|()| Value::Null);
    }
    app.run(cmd, params)
}

/// The length of the text of frame `id`, in bytes.
fn frame_len(doc: &vectorcraft_doc::Document, id: NodeId) -> usize {
    match doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => vectorcraft_text::edit::runs_len(&t.runs),
        _ => 0,
    }
}

/// Where document `to` holds the characters that `range` (a frame and bytes of its text) covers in document `from`,
/// whose story reads the same and flows through its frames differently: the bytes of each frame, in thread order.
fn reflowed(from: &vectorcraft_doc::Document, to: &vectorcraft_doc::Document, range: (NodeId, usize, usize)) -> Vec<(NodeId, usize, usize)> {
    let (id, a, b) = range;
    let story = from.story_of(id);
    let before: usize = story.iter().take_while(|&&frame| frame != id).map(|&frame| frame_len(from, frame)).sum();
    let (start, end) = (before + a, before + b);
    let (mut pieces, mut at) = (Vec::new(), 0);
    for frame in story {
        let next = at + frame_len(to, frame);
        if start.max(at) < end.min(next) {
            pieces.push((frame, start.max(at) - at, end.min(next) - at));
        }
        if next >= end {
            break;
        }
        at = next;
    }
    pieces
}

/// [`reflowed`] `range` of [`edited_doc`] in the document on show.
fn shown_pieces(st: &DocState, range: (NodeId, usize, usize)) -> Vec<(NodeId, usize, usize)> {
    gesture_base(st).filter(|base| !Arc::ptr_eq(base, &st.doc)).map_or_else(|| vec![range], |base| reflowed(base, &st.doc, range))
}

/// The characters whose style the panels show while the Type tool edits text, as frames and bytes of the document on
/// show: the editing `range`, or the characters it covers where a gesture's preview moved them. At a caret the preview gives
/// the character whose style the caret takes.
fn shown_characters(st: &DocState, (id, a, b): (NodeId, usize, usize)) -> Vec<(NodeId, usize, usize)> {
    let moved = gesture_base(st).and_then(|base| {
        let range = if b > a {
            (id, a, b)
        } else {
            let NodeKind::Text(t) = &base.node(id)?.kind else { return None };
            let text = t.plain_text();
            if a == 0 { (id, 0, vectorcraft_text::edit::next_char(&text, 0)) } else { (id, vectorcraft_text::edit::prev_char(&text, a), a) }
        };
        Some(shown_pieces(st, range)).filter(|pieces| !pieces.is_empty())
    });
    moved.unwrap_or_else(|| vec![(id, a, b)])
}

/// The paragraphs the Paragraph panel shows while the Type tool edits text, as frames and bytes of the document on show
/// that touch them ([`vectorcraft_doc::TextObject::paragraphs_in`]): [`text_editing`], or where a gesture's preview moved
/// them.
pub(crate) fn shown_paragraphs(app: &VectorcraftApp) -> Option<Vec<(NodeId, usize, usize)>> {
    let st = app.session.active()?;
    let (id, a, b) = text_editing(app)?;
    let Some(base) = gesture_base(st).filter(|base| !Arc::ptr_eq(base, &st.doc)) else { return Some(vec![(id, a, b)]) };
    // Map the byte at the range's end to include its paragraph, even when it starts in the next frame.
    let mut pieces = reflowed(base, &st.doc, (id, a, b + 1));
    let mapped: usize = pieces.iter().map(|&(_, start, end)| end - start).sum();
    if let Some((last, rest)) = pieces.split_last_mut() {
        // Each piece ends at its last included byte. At the story's end, keep the final caret position.
        for piece in rest {
            piece.2 -= 1;
        }
        if mapped == b + 1 - a {
            last.2 -= 1;
        }
    } else {
        // The caret is at the end of the story.
        let last = st.doc.story_of(id).last().copied().unwrap_or(id);
        let len = frame_len(&st.doc, last);
        pieces.push((last, len, len));
    }
    Some(pieces)
}

// ---------- Type tool editing glue (selection, clipboard, keys) ----------

/// The text object the Type tool is editing and its selection, clamped to the text a command on it changes
/// ([`edited_doc`]).
pub(crate) fn text_editing(app: &VectorcraftApp) -> Option<(NodeId, usize, usize)> {
    editing_in(app, edited_doc(app.session.active()?))
}

/// The Type tool's selection clamped to the text on show, including the field preview.
pub(crate) fn text_editing_shown(app: &VectorcraftApp) -> Option<(NodeId, usize, usize)> {
    editing_in(app, &app.session.active()?.doc)
}

/// The Type tool's selection in the text a live preview edits ([`preview_base`]).
pub(crate) fn text_editing_for_preview(app: &VectorcraftApp) -> Option<(NodeId, usize, usize)> {
    editing_in(app, preview_base(app)?)
}

/// The document a live preview edits: the document of the interaction in progress, which each preview
/// starts from again (`Session::preview`), else the document. A preview reflows a threaded story, so a
/// frame can hold fewer characters while it shows. The Type tool's own typing interaction is not one a
/// preview edits, so the document is read while it lasts; a caller begins its preview's interaction
/// first, which keeps the typing in the document.
pub(crate) fn preview_base(app: &VectorcraftApp) -> Option<&vectorcraft_doc::Document> {
    Some(preview_base_with_selection(app.session.active()?).0)
}

/// The document and object selection from the same preview baseline.
pub(super) fn preview_base_with_selection(st: &DocState) -> (&Document, &Selection) {
    match st.interaction.as_ref().filter(|it| it.label != "Typing") {
        Some(it) => (&it.doc, &it.selection),
        None => (&st.doc, &st.selection),
    }
}

/// The Type tool's selection in `doc`, mapped from story positions when reading a preview baseline.
pub(super) fn editing_in(app: &VectorcraftApp, doc: &Document) -> Option<(NodeId, usize, usize)> {
    if !app.session.tool_has_text_selection() {
        return None;
    }
    if let Some(st) = app.session.active()
        && !std::ptr::eq(doc, st.doc.as_ref())
        && st.interaction.as_ref().is_some_and(|it| std::ptr::eq(doc, it.doc.as_ref()))
        && app.session.has_preview_text_place()
    {
        return app.session.preview_text_offsets().map(|(id, anchor, caret)| (id, anchor.min(caret), anchor.max(caret)));
    }
    let o = app.session.tool_options();
    let id = NodeId(o.get("editing")?.as_u64()?);
    let len = match &doc.node(id)?.kind {
        NodeKind::Text(t) => vectorcraft_text::edit::runs_len(&t.runs),
        _ => return None,
    };
    let g = |k: &str| o.get(k).and_then(Value::as_u64).map_or(0, |v| (v as usize).min(len));
    Some((id, g("start"), g("end")))
}

/// The Type tool's frame and range in [`command_text_doc`]. Returns an error if the range cannot be mapped to one
/// frame there, or if a dialog preview that keeps outside edits shows the tool on different characters.
fn command_text_editing(app: &VectorcraftApp) -> Result<Option<(NodeId, usize, usize)>, String> {
    if app.session.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog && it.dialog_preview)
        && app.session.preview_hides_text_place()
    {
        return Err(vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME.to_owned());
    }
    let editing = app.session.active().and_then(|st| editing_in(app, command_text_doc(st)));
    if editing.is_none() && text_editing_shown(app).is_some() {
        return Err(vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME.to_owned());
    }
    Ok(editing)
}

/// The Type tool's range in the document the edit changes, after keeping typing and an owned text-field preview as
/// separate undo steps. A font hover is dismissed. Then type measured before the fonts changed is laid out again, as
/// the edit's command would before it runs, with the selected characters kept ([`lay_out_in_fonts_now`]).
/// A failure appears in the status bar and stops the edit.
pub(crate) fn text_editing_kept(app: &mut VectorcraftApp) -> Result<Option<(NodeId, usize, usize)>, String> {
    try_end_typing(app)?;
    if app.text_preview {
        check_panel_preview_text_range(app)?;
        return Ok(text_editing_for_preview(app));
    }
    font_menu::dismiss_preview(app);
    let gesture = text_field_preview_gesture(app);
    if shows_field_preview(app) {
        let kept = commit_panel_preview(app, gesture).map_err(|e| e.to_string());
        app.sync_views();
        match kept {
            Ok(Some(pick)) => pick.apply(app),
            Ok(None) => {}
            Err(e) => {
                app.status(e.clone());
                return Err(e);
            }
        }
    }
    if let Err(e) = lay_out_in_fonts_now(app) {
        app.status(e);
        return Err(e.into());
    }
    command_text_editing(app).inspect_err(|e| app.status(e.clone()))
}

/// [`text_editing_kept`] for an edit that puts text at the caret or in place of the selection. A field's preview can
/// move the selected characters of threaded type to another frame; once it is kept, the Type tool edits the frame that
/// holds them. When the preview shows them in more than one frame, that is an error, also in the status bar, and the
/// preview stays open.
pub(crate) fn text_editing_kept_in_story(app: &mut VectorcraftApp) -> Result<Option<(NodeId, usize, usize)>, String> {
    let refuse = |app: &mut VectorcraftApp| {
        let message = vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME.to_owned();
        app.status(message.clone());
        Err(message)
    };
    font_menu::dismiss_preview(app);
    let story = app.session.preview_text_place();
    if story.is_some_and(|story| shows_field_preview(app) && app.session.text_place_on_show(story).is_none()) {
        return refuse(app);
    }
    let editing = text_editing_kept(app)?;
    let Some(story) = story.filter(|_| editing.is_some() && !app.session.in_interaction()) else { return Ok(editing) };
    if app.session.move_text_place_to_story(story) { Ok(text_editing(app)) } else { refuse(app) }
}

/// Whether a field's gesture previews on the open interaction, which [`text_editing_kept`] keeps as an undo step.
fn shows_field_preview(app: &VectorcraftApp) -> bool {
    text_field_preview_gesture(app).is_some() || app.session.active().and_then(gesture_base).is_some()
}

/// Lay out type measured before the fonts changed ([`vectorcraft_engine::Session::poll_fonts`]). In a
/// threaded story it can flow into other frames, so the characters the Type tool selects are found
/// again from their place in the story, and the tool edits the frame that holds them now. An error
/// when it cannot select them all there: they are in more than one frame, or in a frame it cannot
/// enter. A caret, and the whole story selected by Select All, stay as the tool keeps them.
fn lay_out_in_fonts_now(app: &mut VectorcraftApp) -> Result<(), &'static str> {
    let range = text_editing(app).filter(|(_, a, b)| a != b && text_story(app).is_none());
    let Some(((text, start, end), before)) = range.zip(app.session.active().map(|st| st.doc.clone())) else {
        app.session.poll_fonts();
        return Ok(());
    };
    app.session.poll_fonts();
    let Some(now) = app.session.active().map(|st| st.doc.clone()).filter(|now| !Arc::ptr_eq(now, &before)) else { return Ok(()) };
    let at_story = crate::menus::story_start(&before, text) + start;
    let selected = text_editing(app).is_some_and(|(frame, a, b)| crate::menus::story_start(&now, frame) + a == at_story && b - a == end - start);
    if selected {
        Ok(())
    } else {
        let (_, warning) = app.session.poll_fonts_with_warning();
        Err(warning.unwrap_or(vectorcraft_engine::FONT_REFLOW_SELECTION_WARNING))
    }
}

/// The Font Family wheel or Tabs X gesture that owns the last write to the open interaction.
fn text_field_preview_gesture(app: &VectorcraftApp) -> Option<craft::behavior::GestureId> {
    let is_font = app.session.active()?.interaction.as_ref()?.label == font_menu::PREVIEW_LABEL;
    if is_font { app.edit_previews.keys().copied().find(|&id| removed_preview_may_commit(app, id)) } else { super::tabs::owned_position_gesture(app) }
}

/// The frames of the threaded story whose whole text the Type tool has selected after Select All,
/// in the order of the edited frame's thread as the document holds it now; `None` when its
/// selection is in one type object.
pub(crate) fn text_story(app: &VectorcraftApp) -> Option<Vec<NodeId>> {
    let o = app.session.tool_options();
    let st = app.session.active()?;
    let id = NodeId(o.get("editing")?.as_u64()?);
    if o.get("story")?.as_array()?.is_empty() {
        return None;
    }
    let ids = st.doc.story_of(id);
    (ids.len() >= 2).then_some(ids)
}

/// Whether the Type tool's `range` is a caret: it covers no characters, and Select All has not selected a whole
/// threaded story ([`text_story`]), whose edited frame can be empty.
pub(crate) fn at_caret(app: &VectorcraftApp, (_, start, end): (NodeId, usize, usize)) -> bool {
    end <= start && text_story(app).is_none()
}

/// The type objects the panels act on with the Selection tool: the selected type objects and those
/// in selected groups, each with every frame of its threaded story (locked and hidden frames
/// included), each once, the frames of a story in thread order.
pub(crate) fn selected_stories(app: &VectorcraftApp) -> Vec<NodeId> {
    app.session.active().map_or_else(Vec::new, |st| story_frames(st).to_vec())
}

/// The last list [`selected_stories`] worked out, with the document version (its address, which
/// the held `Weak` keeps from being reused, and its revision) and the selected objects it was
/// worked out for. The Character and Paragraph panels read the list once for each field they show.
struct StoryFrames {
    doc: Weak<vectorcraft_doc::Document>,
    revision: u64,
    selection: Vec<NodeId>,
    frames: Rc<[NodeId]>,
}

thread_local! {
    static STORY_FRAMES: RefCell<Option<StoryFrames>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many times [`build_selected_stories`] ran on this thread.
    static STORY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whether [`story_frames`] builds the list on every read instead of keeping it.
    static STORIES_UNKEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`selected_stories`] of `st`: the kept list while `st`'s document, revision and selected
/// objects are the ones it was worked out for, else a new one, kept in its place.
fn story_frames(st: &DocState) -> Rc<[NodeId]> {
    #[cfg(test)]
    if STORIES_UNKEPT.get() {
        return build_selected_stories(st).into();
    }
    STORY_FRAMES.with_borrow_mut(|kept| {
        if let Some(k) = kept.as_ref()
            && k.revision == st.revision
            && k.doc.strong_count() > 0
            && std::ptr::eq(k.doc.as_ptr(), Arc::as_ptr(&st.doc))
            && k.selection == st.selection.objects
        {
            return k.frames.clone();
        }
        let frames: Rc<[NodeId]> = build_selected_stories(st).into();
        *kept = Some(StoryFrames {
            doc: Arc::downgrade(&st.doc),
            revision: st.revision,
            selection: st.selection.objects.clone(),
            frames: frames.clone(),
        });
        frames
    })
}

/// The list [`selected_stories`] describes, worked out from `st`'s selection.
fn build_selected_stories(st: &DocState) -> Vec<NodeId> {
    #[cfg(test)]
    STORY_BUILDS.set(STORY_BUILDS.get() + 1);
    let mut frames = Vec::new();
    let mut taken = HashSet::new();
    for selected in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        selected.walk(&mut |child| {
            if matches!(child.kind, NodeKind::Text(_)) && !taken.contains(&child.id) {
                for id in st.doc.story_of(child.id) {
                    if taken.insert(id) {
                        frames.push(id);
                    }
                }
            }
        });
    }
    frames
}

/// The type objects of [`selected_stories`].
pub(crate) fn selected_story_texts(app: &VectorcraftApp) -> Vec<&vectorcraft_doc::TextObject> {
    let Some(st) = app.session.active() else { return Vec::new() };
    story_frames(st)
        .iter()
        .filter_map(|&id| match st.doc.node(id).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => Some(t.as_ref()),
            _ => None,
        })
        .collect()
}

/// Give the command parameters `p` the `ids` of [`selected_stories`], so a command run with the
/// Selection tool sets every frame of each selected story. `p` stays as it is when it names its
/// targets, with no type selected, and while an object of a symbol instance's art is selected,
/// which the commands refuse.
pub(crate) fn target_selected_stories(app: &VectorcraftApp, p: &mut Value) {
    if p.get("ids").is_some() || p.get("id").is_some() || app.session.active().is_none_or(|st| st.selection.symbol_part.is_some()) {
        return;
    }
    let ids = selected_stories(app);
    if let Some(params) = p.as_object_mut()
        && !ids.is_empty()
    {
        params.insert("ids".into(), json!(ids.iter().map(|id| id.0).collect::<Vec<_>>()));
        params.insert(TYPE_SELECTION.into(), json!(true));
    }
}

/// `text.setRangeStyle` with `p` on all the text of every frame of the story that `first` is a
/// frame of, as one undo step.
fn story_style(app: &mut VectorcraftApp, first: NodeId, mut p: Value) -> Result<Value, String> {
    end_typing(app);
    p["id"] = json!(first.0);
    p["story"] = json!(true);
    p[TYPE_SELECTION] = json!(true);
    app.run("text.setRangeStyle", p)
}

/// Close the Type tool's typing session (one undo step) before another command edits the text.
/// Typing that isn't in the document yet is applied first; when it can't be kept, the error
/// shows and the session goes on.
pub(crate) fn end_typing(app: &mut VectorcraftApp) {
    try_end_typing(app).ok();
}

/// [`end_typing`] that also returns the error when the typing can't be kept.
pub(crate) fn try_end_typing(app: &mut VectorcraftApp) -> Result<(), String> {
    if app.session.tool_options().get("typing").and_then(Value::as_bool) == Some(true) {
        if let Err(e) = app.keep_typing() {
            app.status(e.clone());
            return Err(e);
        }
        app.session.set_tool_option("commitTyping", &json!(true));
        app.session.commit_interaction().ok();
        app.sync_views();
    }
    Ok(())
}

/// Copies or cuts the Type tool's selected text, returning whether it reached the clipboard.
pub(crate) fn text_copy(app: &mut VectorcraftApp, cut: bool) -> bool {
    copy_or_cut_text(app, cut).unwrap_or(false)
}

/// Checks that the Type tool's range fits in one frame of the document the panel previews on.
pub(crate) fn check_panel_preview_text_range(app: &mut VectorcraftApp) -> Result<(), String> {
    let panel_preview = app.text_preview
        || font_menu::owns_preview(app)
        || app.session.active().and_then(gesture_base).is_some()
        || text_field_preview_gesture(app).is_some();
    if panel_preview && text_editing_for_preview(app).is_none() && text_editing_shown(app).is_some() {
        let message = vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME.to_owned();
        app.status(message.clone());
        return Err(message);
    }
    Ok(())
}

/// [`text_copy`], with a Cut's delete: the clipboard takes the text only once the delete succeeds. Returns the message
/// the status bar shows when the edit is refused.
pub(crate) fn copy_or_cut_text(app: &mut VectorcraftApp, cut: bool) -> Result<bool, String> {
    app.session.text_used();
    // Validate deferred typing before settling: other commands cancel a failed preview, but
    // Copy and Cut must leave it pending rather than read stale text or formatting.
    if app.session.tool_options().get("typing").and_then(Value::as_bool) == Some(true)
        && let Some((cmd, p)) =
            app.session.active().and_then(|st| st.interaction.as_ref().filter(|it| Arc::ptr_eq(&it.doc, &st.doc)).and_then(|it| it.preview.clone()))
    {
        match app.session.preview(&cmd, &p) {
            Ok(v) => {
                let warnings = super::primary_warnings(&v);
                if !warnings.is_empty() {
                    app.status_with_command_warnings(&warnings);
                }
            }
            Err(e) => {
                if let Some(it) = app.session.active_mut().and_then(|st| st.interaction.as_mut()) {
                    it.preview = Some((cmd, p));
                }
                let message = e.to_string();
                app.status(message.clone());
                return Err(message);
            }
        }
    }
    try_end_typing(app)?;
    if cut {
        let options = app.session.tool_options();
        if app.session.tool_composing() || (options["start"] == options["end"] && text_story(app).is_none()) {
            return Ok(false);
        }
        check_panel_preview_text_range(app)?;
        text_editing_kept(app)?;
    }
    let Some(st) = app.session.active() else { return Ok(false) };
    let baseline = st.interaction.as_ref().filter(|it| cut && it.dialog_preview);
    let doc = baseline.map_or(&st.doc, |it| &it.doc);
    let Some((id, a, b)) = editing_in(app, doc) else {
        if baseline.is_some() && text_editing_shown(app).is_some() {
            let message = vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME.to_owned();
            app.status(message.clone());
            return Err(message);
        }
        return Ok(false);
    };
    let range = text_story(app).is_none().then_some(a..b);
    let Some(clip) = Clipboard::of_type_in(doc, Some(st), id, range) else { return Ok(false) };
    if cut {
        let before = Arc::clone(doc);
        text_key_result(app, ToolKey::Delete, Mods::default())?;
        if app.session.active().is_none_or(|st| Arc::ptr_eq(&st.doc, &before)) {
            return Ok(false);
        }
    }
    app.session.clipboard = clip;
    // The desktop clipboard must own the same styled art as the internal clipboard. An egui
    // plain-text copy would replace its formats, so let the publisher provide both text and
    // rich art. Paste on the canvas can then keep the formatting after Type editing ends.
    if app.clipboard.readable_any_time() {
        app.publish_clipboard(cut);
    } else if let Some(ctx) = app.ui_ctx.clone() {
        // Such a host can't tell whose text a paste brings, so a forced line break goes out as it is.
        ctx.copy_text(app.session.clipboard.text().unwrap_or_default());
    }
    Ok(true)
}

pub(crate) fn text_key(app: &mut VectorcraftApp, k: ToolKey, m: Mods) {
    // The status bar shows a refused key.
    let _ = text_key_result(app, k, m);
}

/// [`text_key`], returning the message the status bar shows when the key is refused.
pub(crate) fn text_key_result(app: &mut VectorcraftApp, k: ToolKey, m: Mods) -> Result<(), String> {
    if matches!(k, ToolKey::Delete | ToolKey::Backspace) {
        check_panel_preview_text_range(app)?;
    }
    let v = app.view_info();
    app.session.tool_key(k, m, v).map(|_| ()).map_err(|e| {
        let message = e.to_string();
        app.status(message.clone());
        message
    })
}

/// The command the Type tool pastes characters of another document with. Paste Profile Mismatch and Swatch Conflict
/// ask about it with the params of [`type_paste_params`].
pub(crate) const TYPE_PASTE: &str = "text.paste";

/// The keys of a paste command that answer its questions.
const PASTE_ANSWERS: [&str; 2] = ["swatchConflict", "profileMismatch"];

/// The values `keys` have in `params`, those it leaves out left out.
fn picked_keys(params: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter().filter_map(|k| Some(((*k).to_owned(), params.get(*k)?.clone()))).collect()
}

/// Where the paste with `params` ([`type_paste_params`]) puts its characters, as the `into` of `clipboard.conflicts`
/// and `clipboard.profileMismatch` takes it.
pub(crate) fn type_paste_into(params: &Value) -> Value {
    Value::Object(picked_keys(params, &["id", "start", "end", "clear"]))
}

/// The params of a paste over the Type tool's selection: those of `text.paste` with `answers`, and `asked`, what its
/// question was asked about: the tool's selection and the text of the type it changes. `None` with no type being
/// edited.
fn type_paste_params(app: &VectorcraftApp, answers: &Map<String, Value>) -> Option<Value> {
    let (id, start, end) = text_editing_shown(app)?;
    let selection = picked_keys(&app.session.tool_options(), &SELECTION_OPTIONS);
    let mut params = json!({"id": id.0, "start": start, "end": end, "clear": [], "asked": {"selection": selection}});
    // After Select All in threaded text, the other frames' text goes too.
    let doc = &app.session.active()?.doc;
    let NodeKind::Text(edited) = &doc.node(id)?.kind else { return None };
    if start == 0 && end == vectorcraft_text::edit::runs_len(&edited.runs) {
        let others = text_story(app).into_iter().flatten().filter(|f| *f != id).map(|f| f.0);
        params["clear"] = json!(others.collect::<Vec<_>>());
    }
    params["asked"]["texts"] = type_paste_texts(doc, &params);
    params.as_object_mut()?.extend(answers.clone());
    Some(params)
}

/// The tool options that hold the Type tool's selection, as its `textSelection` option takes them.
const SELECTION_OPTIONS: [&str; 4] = ["editing", "anchor", "caret", "story"];

/// The plain text of each type object of `doc` that the paste with `params` changes; null for one that is gone.
fn type_paste_texts(doc: &Document, params: &Value) -> Value {
    let text = |id: &Value| match &doc.node(NodeId(id.as_u64()?))?.kind {
        NodeKind::Text(t) => Some(t.plain_text()),
        _ => None,
    };
    let cleared = params["clear"].as_array().into_iter().flatten();
    json!(std::iter::once(&params["id"]).chain(cleared).map(text).collect::<Vec<_>>())
}

/// Runs the paste into type whose Paste Profile Mismatch or Swatch Conflict question was answered, with the answers in
/// `params` ([`type_paste_params`]), over the selection it was asked for. What the clipboard holds now is pasted, and
/// a question about it that `params` don't answer is asked. Pastes nothing, with a message, when that type is no
/// longer being edited or its text has changed.
pub(crate) fn answered_type_paste(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    try_end_typing(app)?;
    let selection = &params["asked"]["selection"];
    let options = app.session.tool_options();
    if !app.session.tool_wants_text() || options["editing"] != selection["editing"] {
        return Err("Couldn't paste: the type it was pasted in is no longer being edited".into());
    }
    let changed = || "Couldn't paste: the text it was pasted in has changed".to_owned();
    if app.session.active().is_none_or(|st| type_paste_texts(&st.doc, params) != params["asked"]["texts"]) {
        return Err(changed());
    }
    if Value::Object(picked_keys(&options, &SELECTION_OPTIONS)) != *selection {
        app.session.set_tool_option("textSelection", selection);
    }
    let mut answers = picked_keys(params, &PASTE_ANSWERS);
    // Profiles that changed since the question are asked about again (with Ask When Pasting on), and then the swatches,
    // whose colors they convert.
    // Ask When Pasting may have been turned on since, too.
    if let Some(asked) = params["asked"]["mismatches"].as_array() {
        let ask = vectorcraft_color::cms::working_settings().ask_mismatch_paste;
        let changed = crate::dialogs::profile_mismatch::paste_changed(app, TYPE_PASTE, params, asked);
        let unasked = ask && !asked.is_empty() && answers.get("profileMismatch").is_none_or(Value::is_null);
        if (changed || unasked) && params["asked"]["swatchConflictGiven"] != json!(true) {
            answers.remove("swatchConflict");
        }
        if changed && ask {
            answers.remove("profileMismatch");
        }
    }
    // A frame threaded into the story or out of it since would lose or keep its text unasked.
    if type_paste_params(app, &answers).is_none_or(|now| type_paste_into(&now) != type_paste_into(params)) {
        return Err(changed());
    }
    // A queued paste keeps the characters it asked about, whatever was copied since.
    let text =
        if app.placing.takes_internal_clipboard() { Ok(Some(app.session.clipboard.text().unwrap_or_default())) } else { newest_import_text(app) };
    let text = text.and_then(|text| pasted_text(app, text));
    let result = text.and_then(|text| {
        // The clipboard can lose its text while a question about it is open.
        if text.is_empty() {
            return Err("Couldn't paste: the clipboard no longer holds text".into());
        }
        text_paste_answered(app, Some(text), false, &answers)
    });
    app.sync_views();
    result
}

/// Pastes `s`, or with `None` the clipboard's text, into the type being edited. While another app holds the clipboard
/// open, or when the edit is refused, pastes nothing and returns the message the status bar shows. Characters copied
/// from another document whose colors or swatches raise a question open it instead, and the result is `{dialog}`.
pub(crate) fn text_paste(app: &mut VectorcraftApp, s: Option<String>, plain: bool) -> Result<Value, String> {
    text_paste_answered(app, s, plain, &Map::new())
}

/// Before the Type tool pastes the characters copied last over its selection: when they come from another document,
/// opens the question Paste asks about their color profiles, then about their swatches, unless `answers` hold its
/// answer. `None` when the paste goes on.
fn ask_type_paste(app: &mut VectorcraftApp, answers: &Map<String, Value>) -> Option<Result<Value, String>> {
    let from = app.session.clipboard.source_doc;
    // Marked text of an IME takes pasted text plain, as the preference does.
    if app.session.active().is_none_or(|st| Some(st.uid) == from)
        || app.session.prefs.paste_text_formatting == "plain"
        || app.session.tool_composing()
    {
        return None;
    }
    // The paste ends the typing in progress: the questions are about the text it leaves.
    if let Err(e) = try_end_typing(app) {
        return Some(Err(e));
    }
    let mut params = type_paste_params(app, answers)?;
    // Both questions' answers are about the colors as these profiles convert them.
    if let Some(asked) = crate::dialogs::profile_mismatch::paste_mismatches(app, TYPE_PASTE, &params) {
        params["asked"]["mismatches"] = json!(asked);
    }
    // Given before any question about the swatches.
    params["asked"]["swatchConflictGiven"] = json!(answers.contains_key("swatchConflict"));
    crate::dialogs::profile_mismatch::ask_paste(app, TYPE_PASTE, &params)
        .or_else(|| crate::dialogs::swatch_conflict::ask(app, TYPE_PASTE, &params))
        .map(|asked| asked.inspect_err(|e| app.status(e.clone())))
}

/// The text a paste of `s` into type takes: with `None` the clipboard's. An error while another app holds it open.
fn pasted_text(app: &mut VectorcraftApp, s: Option<String>) -> Result<String, String> {
    match s {
        Some(text) => Ok(text),
        None if app.clipboard.readable_any_time() => {
            let text = app.field_paste_text();
            let busy = text.is_err();
            let text = app.text_or_paste_error(text);
            if busy { Err(app.ui.status.clone()) } else { Ok(text.unwrap_or_default()) }
        }
        // The native menu can't read the system clipboard.
        None => Ok(app.session.clipboard.text().unwrap_or_default()),
    }
}

/// [`text_paste`] with `answers` to the questions it asks (`swatchConflict`, `profileMismatch`).
fn text_paste_answered(app: &mut VectorcraftApp, s: Option<String>, plain: bool, answers: &Map<String, Value>) -> Result<Value, String> {
    check_panel_preview_text_range(app)?;
    let mut s = pasted_text(app, s)?;
    // The system clipboard holds a forced line break as a line feed: our own copy goes back as it was. A host that
    // can't tell whether the copy is still ours holds the break itself, and its line feeds stay.
    if app.clipboard.readable_any_time()
        && let Some(own) = app.session.clipboard.text().filter(|own| own.contains('\u{2028}'))
        && app.session.clipboard.plain_text().is_some_and(|plain| plain == s.replace("\r\n", "\n"))
        && (app.placing.takes_internal_clipboard() || app.type_paste_has_our_clipboard())
    {
        s = own;
    }
    // A paste owns the fragment for this input only, including an empty clipboard.
    app.session.set_tool_option("copy", &json!([]));
    if !s.is_empty() {
        // What the Type tool copied last, while the clipboard still holds it.
        let ours = app.placing.takes_internal_clipboard() || app.type_paste_has_our_clipboard();
        let copied = if !plain && ours { app.session.clipboard.type_range.clone() } else { None };
        let v = app.view_info();
        // A clipboard may give line breaks back as CR LF. Text that the tool changes, such as a lone straight quote with
        // Use Typographer's Quotes on, goes in plain, so nothing is asked about its colors.
        let copied = copied.filter(|f| {
            let text = f.text();
            text == s.replace("\r\n", "\n") && app.session.tool_text_inserts(&s, &text, v)
        });
        if let Some(f) = copied {
            let mut copy = json!(*f);
            // The document gets the resources of the copied characters with them.
            if app.session.active().is_some_and(|st| app.session.clipboard.type_brings_resources(st)) {
                if let Some(asked) = ask_type_paste(app, answers) {
                    return asked;
                }
                copy["clipboard"] = Value::Object(answers.clone());
            }
            app.session.set_tool_option("copy", &copy);
        }
        let v = app.view_info();
        let result = app.session.tool_text(&s, v);
        // Only this paste takes the copied formatting: typing the same text does not.
        app.session.set_tool_option("copy", &json!([]));
        match result {
            // The warnings of a paste that adds resources go to the status bar.
            Ok(requests) => crate::canvas::apply_requests(app, Ok(requests)),
            Err(e) => {
                let message = e.to_string();
                app.status(message.clone());
                return Err(message);
            }
        }
    }
    Ok(Value::Null)
}

/// After a `clipboard.import*` command with nothing copied since: its text, or no text when it is not all type. `None`
/// when a paste reads the clipboard. When that can't be told, returns the message the status bar shows.
fn newest_import_text(app: &mut VectorcraftApp) -> Result<Option<String>, String> {
    match app.import_is_newest() {
        Ok(newest) => Ok(newest.then(|| app.session.clipboard.text().unwrap_or_default())),
        Err(e) => {
            app.text_or_paste_error(Err(e));
            Err(app.ui.status.clone())
        }
    }
}

/// `edit.paste` and `edit.pasteWithoutFormatting` with `params` while the Type tool edits text paste into the text: the
/// answers in `params` (`swatchConflict`, `profileMismatch`) go with the characters. `None` = not intercepted.
pub(crate) fn intercept_text_paste(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if !matches!(id, "edit.paste" | "edit.pasteWithoutFormatting") || !app.session.tool_wants_text() {
        return None;
    }
    if let Err(e) = vectorcraft_engine::cmd::clipboard::check_paste_answers(params, id) {
        return Some(Err(e.to_string()));
    }
    let result = newest_import_text(app)
        .and_then(|imported| text_paste_answered(app, imported, id == "edit.pasteWithoutFormatting", &picked_keys(params, &PASTE_ANSWERS)));
    if result.is_ok() {
        app.sync_views();
    }
    Some(result)
}

/// Edit-menu commands while the Type tool edits text act on the text (Cut/Copy/Paste/Clear;
/// Select All is the engine's `select.all`). `None` = not intercepted.
pub(crate) fn intercept_text_command(app: &mut VectorcraftApp, id: &str) -> Option<Result<Value, String>> {
    if !app.session.tool_wants_text() {
        return None;
    }
    match id {
        "edit.copy" => {
            text_copy(app, false);
        }
        "edit.cut" => {
            if let Err(e) = copy_or_cut_text(app, true) {
                return Some(Err(e));
            }
        }
        "edit.paste" | "edit.pasteWithoutFormatting" => return intercept_text_paste(app, id, &Value::Null),
        "edit.clear" => {
            if let Err(e) = text_key_result(app, ToolKey::Delete, Mods::default()) {
                return Some(Err(e));
            }
        }
        _ => return None,
    }
    app.sync_views();
    Some(Ok(Value::Null))
}

/// The anti-aliasing method of the type objects the panel acts on: the one the Type tool edits,
/// else every frame of the selected stories ([`selected_stories`]). `None` where they differ, or
/// with no type.
fn shared_anti_alias(app: &VectorcraftApp) -> Option<TypeAntiAlias> {
    let st = app.session.active()?;
    let mut acc = Shared::None;
    match text_editing(app) {
        Some((id, _, _)) => {
            if let Some(NodeKind::Text(t)) = st.doc.node(id).map(|n| &n.kind) {
                acc.add(t.anti_alias);
            }
        }
        None => {
            for t in selected_story_texts(app) {
                acc.add(t.anti_alias);
            }
        }
    }
    acc.value()
}

/// Set the anti-aliasing method `m` of the frame the Type tool edits, whatever part of its text
/// is selected, else every frame of the selected stories (`text.setFormat {antiAlias}`).
fn set_anti_alias(app: &mut VectorcraftApp, m: TypeAntiAlias) {
    let mut p = json!({"antiAlias": m.id()});
    if let Some((id, _, _)) = text_editing(app) {
        end_typing(app);
        p["ids"] = json!([id.0]);
        p[TYPE_SELECTION] = json!(true);
    } else {
        target_selected_stories(app, &mut p);
    }
    app.run("text.setFormat", p).ok();
}

/// Set Variable Font settings `axes` on the text the panel acts on, inside the caller's undo scope.
pub(crate) fn axes_cmd(app: &mut VectorcraftApp, axes: Value) {
    match text_editing_kept(app) {
        // The typing can't be kept (the error shows): nothing is set.
        Err(_) => {}
        Ok(Some((id, a, b))) => {
            let mut q = json!({"id": id.0, "fontAxes": axes});
            // After Select All in threaded text: every frame of the story.
            if let Some(first) = text_story(app).and_then(|story| story.first().copied()) {
                q["id"] = json!(first.0);
                q["story"] = json!(true);
            } else if b > a {
                q["start"] = json!(a);
                q["end"] = json!(b);
            }
            run_on_text(app, "text.setRangeStyle", q).ok();
        }
        Ok(None) if sets_new_type(app) => {
            set_new_type(app, json!({ "fontAxes": axes })).ok();
        }
        Ok(None) => {
            let mut p = json!({ "fontAxes": axes });
            target_selected_stories(app, &mut p);
            app.run("text.setFormat", p).ok();
        }
    }
}

/// The anti-aliasing methods the panel offers, in the order of [`TypeAntiAlias::ALL`].
const ANTI_ALIAS_METHODS: [TextAntiAlias; 4] = [TextAntiAlias::None, TextAntiAlias::Sharp, TextAntiAlias::Crisp, TextAntiAlias::Strong];

/// The baseline positions with their `text.setFormat` ids.
const POSITIONS: [(BaselinePosition, &str); 3] =
    [(BaselinePosition::Normal, "normal"), (BaselinePosition::Superscript, "superscript"), (BaselinePosition::Subscript, "subscript")];

/// The font height references: the document's, the controls' and the `text.setFormat` id.
const HEIGHTS: [(vectorcraft_doc::FontHeightReference, HeightReference, &str); 4] = [
    (vectorcraft_doc::FontHeightReference::EmBox, HeightReference::EmBox, "emBox"),
    (vectorcraft_doc::FontHeightReference::CapHeight, HeightReference::CapHeight, "capHeight"),
    (vectorcraft_doc::FontHeightReference::XHeight, HeightReference::XHeight, "xHeight"),
    (vectorcraft_doc::FontHeightReference::IcfBox, HeightReference::IcfBox, "icfBox"),
];

/// Whether a style has one of the two-state attributes on.
type IsOn = fn(&CharStyle) -> bool;

/// The two-state style attributes the panel menu toggles, by `text.setFormat` key. A mixed selection
/// reads as off, so choosing the row turns it on.
const TOGGLES: [(&str, IsOn); 10] = [
    ("allCaps", |s| s.all_caps),
    ("smallCaps", |s| s.small_caps.is_some()),
    ("underline", |s| s.underline),
    ("strikethrough", |s| s.strikethrough),
    ("proportionalMetrics", |s| s.proportional_metrics),
    ("tateChuYoko", |s| s.tate_chu_yoko),
    ("warichu", |s| s.warichu),
    ("standardVerticalRoman", |s| s.standard_vertical_roman),
    ("noBreak", |s| s.no_break),
    ("kashidas", |s| s.kashidas),
];

/// Whether every character the panel acts on has the attribute `key` of [`TOGGLES`].
fn toggled(app: &VectorcraftApp, key: &str) -> bool {
    TOGGLES.iter().find(|(k, _)| *k == key).is_some_and(|(_, on)| shared(app, on) == Some(true))
}

/// A control value as the command's JSON number: the controls hold `f32`, and a plain widening would
/// write 0.1 as 0.10000000149.
fn number(v: f32) -> f64 {
    (f64::from(v) * 1e4).round() / 1e4
}

/// The unit the type lengths show in.
pub(crate) fn type_unit(app: &VectorcraftApp) -> DocUnit {
    input_unit(app, app.session.type_unit())
}

/// `unit` as the controls' length unit: pixels are points in the document.
pub(crate) fn doc_unit(unit: vectorcraft_doc::Unit) -> DocUnit {
    // PLAN: assumed canvas::rulers::unit_kind(Unit) -> UnitKind (canvas-w15).
    DocUnit::new(crate::canvas::rulers::unit_kind(unit), 72.0)
}

/// Apply the picas bare-number preference without changing the displayed unit.
fn input_unit(app: &VectorcraftApp, unit: vectorcraft_doc::Unit) -> DocUnit {
    let unit = doc_unit(unit);
    if app.session.prefs.numbers_without_units_are_points && unit.kind == UnitKind::Picas { unit.bare_in(UnitKind::Points) } else { unit }
}

/// How many of `unit` a point is.
fn unit_scale(unit: DocUnit) -> f64 {
    unit.kind.per_inch(72.0).unwrap_or(unit.pixels_per_inch) / 72.0
}

/// The axes and named instances of the current face when it has a visible axis.
pub(crate) fn face_axes(app: &VectorcraftApp) -> Option<(Vec<FontAxis>, Vec<NamedInstance>)> {
    let s = char_style(app)?;
    let face = vectorcraft_text::FontDb::global().face_version(&s.font_family, &s.font_style, s.font_version.as_deref())?;
    let axes = craft::font_manager::axes::read_axes(face.metadata_data(), face.face_index());
    if axes.iter().all(|a| a.hidden) {
        return None;
    }
    Some((axes, craft::font_manager::axes::read_named_instances(face.metadata_data(), face.face_index())))
}

/// A variation axis's tag and value.
type AxisSetting = ([u8; 4], f32);

/// The axis settings the selection shares, and the axes whose settings differ. The first is `None`
/// while the font has no visible axis.
fn axis_values(app: &VectorcraftApp) -> (Option<Vec<AxisSetting>>, Vec<[u8; 4]>) {
    let Some((axes, _)) = face_axes(app) else { return (None, Vec::new()) };
    let db = vectorcraft_text::FontDb::global();
    let (mut held, mut mixed) = (Vec::new(), Vec::new());
    for axis in axes.iter().filter(|a| !a.hidden) {
        let tag = String::from_utf8_lossy(&axis.tag).into_owned();
        // Each character style's setting: its own, else its face's (a named instance's, or the default).
        let setting = |s: &CharStyle| {
            s.font_axes.get(&tag).copied().or_else(|| {
                let face = db.face_version(&s.font_family, &s.font_style, s.font_version.as_deref())?;
                face.axis_value(axis.tag).map(f64::from)
            })
        };
        match shared(app, setting) {
            Some(Some(v)) => held.push((axis.tag, v as f32)),
            Some(None) => {}
            None => mixed.push(axis.tag),
        }
    }
    (Some(held), mixed)
}

/// The character attributes the controls show, `None` where the selection differs.
pub(crate) fn values(app: &mut VectorcraftApp) -> CharacterValues {
    values_with(app, true)
}

/// [`values`] without the kerning Metrics or Optical gives the pair at the caret (`auto_kerning`, which no control
/// shows): reading them does not lay out the text.
pub(crate) fn shown_values(app: &mut VectorcraftApp) -> CharacterValues {
    values_with(app, false)
}

/// [`values`], with `auto_kerning` read from the text's layout when `auto` is set.
fn values_with(app: &mut VectorcraftApp, auto: bool) -> CharacterValues {
    let single = |v: Option<f64>| v.map(|v| v as f32);
    let mode = shared(app, |s| (s.optical_kerning, s.kerning));
    let at_caret = caret_kerning_with(app, auto);
    let optical = mode.is_some_and(|(optical, _)| optical);
    let (kerning, auto_kerning) = match at_caret {
        Some((v, true)) => (Some(if optical { Kerning::Optical } else { Kerning::Metrics }), Some(v as f32)),
        Some((v, false)) => (Some(Kerning::Manual(v as f32)), None),
        None => (
            mode.map(|(optical, manual)| match manual {
                Some(v) => Kerning::Manual(v as f32),
                None if optical => Kerning::Optical,
                None => Kerning::Metrics,
            }),
            None,
        ),
    };
    let leading =
        if shared(app, |s| s.leading.is_none()) == Some(true) { Some(Leading::Auto) } else { shared_leading(app).map(|v| Leading::Fixed(v as f32)) };
    // The two flags are one choice here: both on, or a selection that differs, is mixed.
    let caps = match (shared(app, |s| s.all_caps), shared(app, |s| s.small_caps.is_some())) {
        (Some(false), Some(false)) => Some(Caps::Normal),
        (Some(true), Some(false)) => Some(Caps::AllCaps),
        (Some(false), Some(true)) => Some(Caps::SmallCaps),
        _ => None,
    };
    let position = shared_position(app);
    let (axes, mixed_axes) = axis_values(app);
    let language =
        shared(app, |s| s.language.clone()).map(|l| char_language_name(l.as_deref()).map_or_else(|| l.unwrap_or_default(), str::to_string));
    let mut values = CharacterValues::default();
    // The font shows as the type takes it: the insertion style while editing, else the first selected text's first run,
    // else new type's. Empty frames of a story selected whole that differ show a mixed value.
    (values.family, values.style) = char_style(app).map(|s| shown_font(app, &s)).unwrap_or_default();
    values.size = single(shared_effective(app, |s| s.size));
    values.leading = leading;
    values.kerning = kerning;
    values.tracking = single(shared(app, |s| s.tracking));
    values.vertical_scale = single(shared(app, |s| s.v_scale));
    values.horizontal_scale = single(shared_effective(app, |s| s.h_scale));
    values.baseline_shift = single(shared_effective(app, |s| s.baseline_shift));
    values.caps = caps;
    values.position = POSITIONS.iter().find(|(_, id)| *id == position).map(|(p, _)| *p);
    values.underline = shared(app, |s| s.underline);
    values.strikethrough = shared(app, |s| s.strikethrough);
    values.language = language;
    values.axes = axes;
    values.mixed_axes = mixed_axes;
    values.rotation = single(shared(app, |s| s.rotation));
    values.aki_left = single(shared(app, |s| s.aki_left));
    values.aki_right = single(shared(app, |s| s.aki_right));
    values.tsume = single(shared(app, |s| s.tsume));
    values.diacritic_x = single(shared(app, |s| s.diacritic_horizontal));
    values.diacritic_y = single(shared(app, |s| s.diacritic_vertical));
    values.auto_kerning = auto_kerning;
    values.anti_alias =
        shared_anti_alias(app).and_then(|m| TypeAntiAlias::ALL.iter().position(|d| *d == m)).and_then(|i| ANTI_ALIAS_METHODS.get(i).copied());
    values.font_height = shared(app, |s| s.font_height_reference).and_then(|r| HEIGHTS.iter().find(|(d, ..)| *d == r).map(|(_, h, _)| *h));
    values
}

/// The row groups the panel shows. Hide Options leaves out everything below the metrics; Show East
/// Asian and Indic Options add their rows. The anti-aliasing method is a type object's, so its row
/// is left out while the panel sets new type.
fn rows(app: &VectorcraftApp) -> CharacterRows {
    let shown = !app.ui.character_hide_options;
    let prefs = &app.session.prefs;
    CharacterRows::default()
        .with(CharacterRows::COLOR, false)
        .with(CharacterRows::FAUX, false)
        .with(CharacterRows::OPENTYPE, false)
        .with(CharacterRows::SCALES, shown)
        .with(CharacterRows::BASELINE, shown)
        .with(CharacterRows::ROTATION, shown)
        .with(CharacterRows::ANTI_ALIAS, shown && !sets_new_type(app))
        .with(CharacterRows::SUPERSCRIPT, shown)
        .with(CharacterRows::STYLE_TOGGLES, shown)
        .with(CharacterRows::FONT_HEIGHT, app.ui.character_font_height)
        .with(CharacterRows::EAST_ASIAN, shown && prefs.show_east_asian_options)
        .with(CharacterRows::MIDDLE_EASTERN, shown && prefs.show_indic_options)
}

/// Runs one change of the controls on the text the panel acts on.
fn apply(app: &mut VectorcraftApp, change: &CharacterChange) {
    use CharacterChange as C;
    let max_diacritic = vectorcraft_doc::text::MAX_DIACRITIC_POSITION;
    let max_shift = vectorcraft_doc::text::MAX_BASELINE_SHIFT;
    // The tracking, kerning and scales stop at the ends of the ranges the commands take.
    let within = |v: f32, range: std::ops::RangeInclusive<f64>| number(v).clamp(*range.start(), *range.end());
    let spacing = |v: f32| within(v, vectorcraft_doc::text::CHAR_SPACING);
    let scale = |v: f32| within(v, vectorcraft_doc::text::CHAR_SCALE);
    match change {
        C::Style(s) => style(app, json!({"style": s})),
        C::Size(v) => style(app, json!({"size": number(*v)})),
        C::Leading(Leading::Auto) => style(app, json!({"leading": "auto"})),
        C::Leading(Leading::Fixed(v)) => style(app, json!({"leading": within(*v, vectorcraft_doc::text::LEADING)})),
        C::Tracking(v) => style(app, json!({"tracking": spacing(*v)})),
        C::Kerning(Kerning::Metrics) => set_kerning(app, json!("auto")),
        C::Kerning(Kerning::Optical) => set_kerning(app, json!("optical")),
        C::Kerning(Kerning::Manual(v)) => set_kerning(app, json!(spacing(*v))),
        C::VerticalScale(v) => format(app, json!({"vScale": scale(*v)})),
        C::HorizontalScale(v) => format(app, json!({"hScale": scale(*v)})),
        C::BaselineShift(v) => format(app, json!({"baselineShift": number(*v).clamp(-max_shift, max_shift)})),
        C::Rotation(v) => format(app, json!({"rotation": number(*v)})),
        // The fields stop at the largest value the commands take.
        C::AkiLeft(v) => format(app, json!({"akiLeft": number(*v).min(vectorcraft_doc::text::MAX_AKI)})),
        C::AkiRight(v) => format(app, json!({"akiRight": number(*v).min(vectorcraft_doc::text::MAX_AKI)})),
        C::Tsume(v) => format(app, json!({"tsume": number(*v).min(vectorcraft_doc::text::MAX_TSUME)})),
        C::DiacriticX(v) => format(app, json!({"diacriticHorizontal": number(*v).min(max_diacritic)})),
        C::DiacriticY(v) => format(app, json!({"diacriticVertical": number(*v).min(max_diacritic)})),
        C::Caps(c) => format(app, json!({"allCaps": *c == Caps::AllCaps, "smallCaps": *c == Caps::SmallCaps})),
        C::Position(p) => {
            if let Some((_, id)) = POSITIONS.iter().find(|(d, _)| d == p) {
                format(app, json!({"position": id}));
            }
        }
        C::Underline(on) => format(app, json!({"underline": on})),
        C::Strikethrough(on) => format(app, json!({"strikethrough": on})),
        C::Language(name) => format(app, json!({"language": name})),
        C::AntiAlias(method) => {
            if let Some(m) = ANTI_ALIAS_METHODS.iter().position(|f| f == method).and_then(|i| TypeAntiAlias::ALL.get(i)) {
                set_anti_alias(app, *m);
            }
        }
        C::FontHeight(h) => {
            if let Some((_, _, id)) = HEIGHTS.iter().find(|(_, f, _)| f == h) {
                format(app, json!({"fontHeightReference": id}));
            }
        }
        C::Axes(axes) => {
            // The sliders send every axis the selection shares plus the changed one: only the axes
            // that differ from the document are set, so a mixed axis stays as it is.
            let held = axis_values(app).0.unwrap_or_default();
            let changed: serde_json::Map<String, Value> = axes
                .iter()
                .filter(|(tag, v)| held.iter().find(|(t, _)| t == tag).is_none_or(|(_, h)| h != v))
                .map(|(tag, v)| (String::from_utf8_lossy(tag).into_owned(), json!((f64::from(*v) * 10.0).round() / 10.0)))
                .collect();
            if !changed.is_empty() {
                axes_cmd(app, Value::Object(changed));
            }
        }
        // The family goes through its own event (`apply_character_event`); the faux styles and OpenType rows are off.
        _ => {}
    }
}

/// Runs edits in order, pairing a family event with an immediately following style pick in one undo step.
fn apply_character_events(app: &mut VectorcraftApp, edits: Vec<EditEvent<CharacterChange>>) {
    let mut edits = edits.into_iter().peekable();
    while let Some(event) = edits.next() {
        let row_style = if matches!(event.value(), Some(CharacterChange::Family(_)))
            && let Some(EditEvent::Set { after: CharacterChange::Style(style), .. } | EditEvent::Commit { after: CharacterChange::Style(style), .. }) =
                edits.peek()
        {
            let style = style.clone();
            let _ = edits.next();
            Some(style)
        } else {
            None
        };
        apply_character_event(app, event, row_style);
    }
}

/// Runs one edit event of the controls, each gesture as one undo step: a family pick goes to the
/// font menu's own path, with the style `row_style` of the picked row.
fn apply_character_event(app: &mut VectorcraftApp, event: EditEvent<CharacterChange>, row_style: Option<String>) {
    if matches!(event.value(), Some(CharacterChange::Family(_))) {
        let family = event.filter_map(|change| match change {
            CharacterChange::Family(f) => Some(f),
            _ => None,
        });
        if let Some(family) = family {
            font_menu::apply_family(app, family, row_style);
        }
        return;
    }
    // Style navigation is local to the list. Only an accepted choice edits the document, even with previews off.
    let event = match event {
        EditEvent::Begin { before: Mixed::Same(CharacterChange::Style(_)), .. }
        | EditEvent::Update { value: CharacterChange::Style(_), .. }
        | EditEvent::Cancel { before: Some(Mixed::Same(CharacterChange::Style(_))), .. } => return,
        EditEvent::Commit { before, after: after @ CharacterChange::Style(_), .. } => EditEvent::set(before, after, tl!("Style").into(), None),
        event => event,
    };
    apply_text_event(app, &event, apply);
}

/// The controls over the selected type, or over new type with none selected, with the row groups
/// `rows`: the Character panel shows [`rows`], Properties a shorter set. Nothing shows without a document.
pub(crate) fn controls(app: &mut VectorcraftApp, ui: &mut Ui, rows: CharacterRows) {
    let values = values(app);
    controls_showing(app, ui, rows, values);
}

/// [`controls`] showing `values`, which the caller read with [`values`] or [`shown_values`] from `app` as it is.
pub(crate) fn controls_showing(app: &mut VectorcraftApp, ui: &mut Ui, rows: CharacterRows, values: CharacterValues) {
    let Some(current) = char_style(app) else { return };
    let styles = style_choices(app, &current);
    let face = face_axes(app);
    let languages: Option<Vec<(String, String)>> =
        rows.contains(CharacterRows::STYLE_TOGGLES).then(|| LANGUAGES.iter().map(|(name, _, _)| (name.to_string(), name.to_string())).collect());
    let catalog = vectorcraft_text::FontDb::global().catalog();
    let mut hold = font_menu::hold(app);
    let before = hold.settings.clone();
    let sets = font_menu::family_sets(hold.document.as_deref(), &hold.recently_added, &hold.library);
    let sample = font_menu::sample_text(app);
    let unit = type_unit(app);
    let target = character_target(app, true);
    let mut source = FontPickerSource::new(catalog)
        .settings(Bind::bound(&mut hold.settings))
        .filters(Bind::bound(&mut hold.filters))
        .properties(true)
        .sets(&sets)
        .scripts(&FontScript::ALL)
        .remember_popup_size(font_menu::FONT_FAMILY_POPUP)
        .filter_layout(FilterLayout::Toolbar);
    if let Some(text) = &sample {
        source = source.preview_text(text);
    }
    // With previews on, the Style select raises one event for the accepted choice. A gesture that begins from a mixed
    // value does not name the setting it changes, so [`apply_character_event`] could not keep it local to the list: a
    // mixed style takes the one event too, and its previews are left out below.
    let previews = app.session.prefs.font_preview;
    let mut controls = CharacterControls::new(tl!("Character"), &values, &[], &styles)
        .unit(unit)
        .leading_unit(input_unit(app, app.session.east_asian_type_unit()))
        .rows(rows)
        .font_picker(source)
        .axes_layout(AxesLayout::Button)
        .axes_optical_size(OpticalSize::Slider)
        .preview_font_choices(previews || values.style.is_none())
        .anti_alias_methods(&ANTI_ALIAS_METHODS)
        .edit_target(target);
    if let Some(languages) = &languages {
        controls = controls.languages(languages);
    }
    if let Some((axes, instances)) = &face {
        controls = controls.axes(FaceAxes::new(axes, instances).italic(face_of(&current.font_style).2));
    }
    let out = controls.show(ui);
    hold.store(app, &before);
    let CharacterControlsOutput { picker, preview_family, preview_style, size_picker, preview_size, style_picker, preview_face_style, edits, .. } =
        out;
    if edits.iter().any(|event| {
        matches!(event, EditEvent::Set { .. } | EditEvent::Commit { .. })
            && matches!(event.value(), Some(CharacterChange::Family(_) | CharacterChange::Style(_)))
    }) && check_panel_preview_text_range(app).is_err()
    {
        return;
    }
    if let Some(owner) = picker {
        font_menu::apply_preview(app, owner, preview_family, preview_style.as_deref());
    }
    if let Some(owner) = size_picker.filter(|_| previews) {
        font_menu::apply_style_preview(app, owner, preview_size.map(|size| json!({"size": number(size)})));
    }
    if let Some(owner) = style_picker.filter(|_| previews) {
        font_menu::apply_style_preview(app, owner, preview_face_style.map(|style| json!({"style": style})));
    }
    apply_character_events(app, edits);
}

/// Whether the panel has type to set: a text-editing caret, selected type (in groups too), or the
/// type made next.
pub(crate) fn has_text(app: &VectorcraftApp) -> bool {
    char_style(app).is_some()
}

/// Whether [`show`] draws only the empty state: there is no type to set and the Snap to Glyph options are hidden.
pub(crate) fn shows_only_empty_state(app: &VectorcraftApp) -> bool {
    !has_text(app) && !app.ui.snap_to_glyph_options
}

/// Whether the Ruby section is shown: on with the East Asian options under Show East Asian Options
/// and off under Hide Options, as the East Asian rows are.
fn ruby_visible(app: &VectorcraftApp) -> bool {
    !app.ui.character_hide_options && app.session.prefs.show_east_asian_options
}

/// The Character panel: the controls over the selected type or over new type (an empty state without
/// a document), then the Snap to Glyph options while they are shown, which need no type.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if !has_text(app) {
        app.character_focus = None;
        super::empty_state(ui, "dc-character-panel", tl!("No text selected"), tl!("Select a text object to edit its character attributes."));
    } else {
        controls(app, ui, rows(app));
        // The Highlight commands' request is a signal the framework resolves once the field exists.
        if let Some(field) = super::take_request(ui, &mut app.character_focus) {
            focus::request(ui.ctx(), FocusTarget::Doc(field.key()));
        }
        // Ruby (ふりがな): the reading over the selected characters, its placement and options.
        if ruby_visible(app) {
            ruby_section(app, ui);
        }
    }
    if app.ui.snap_to_glyph_options {
        snap_to_glyph(app, ui);
    }
}

/// The Snap to Glyph block (Show Snap to Glyph Options): View › Snap to Glyph itself, then which
/// guides it gives, each running `view.snapToGlyph.options` (dimmed while Snap to Glyph is off).
/// Showing the block scrolls the panel to it (#5273); it does not turn snapping on.
fn snap_to_glyph(app: &mut VectorcraftApp, ui: &mut Ui) {
    let reveal = std::mem::take(&mut app.ui.snap_to_glyph_reveal);
    // The estimate is the block's length before it first runs: a checkbox and three rows of two.
    Lazy::new("ch-snap-to-glyph", 120.0).reveal(reveal).show(ui, |ui| {
        let enabled = app.ui.view.snap_to_glyph;
        let mut on = enabled;
        Checkbox::new(Bind::bound(&mut on)).label(tl!("Snap to Glyph")).show(ui);
        if on != enabled {
            // A UI command that takes no params: it can't refuse.
            app.run("view.snapToGlyph", json!({})).ok();
        }
        let o = app.session.prefs.glyph_snap;
        let options = [
            (tl!("Baseline"), "baseline", o.baseline),
            (tl!("x-height"), "xHeight", o.x_height),
            (tl!("Glyph Bounds"), "bounds", o.bounds),
            (tl!("Proximity Guides"), "proximity", o.proximity),
            (tl!("Angular Guides"), "angular", o.angular),
            (tl!("Anchor Point"), "anchors", o.anchors),
        ];
        for pair in options.chunks(2) {
            Row::new().show(ui, |ui, _| {
                for &(label, key, held) in pair {
                    let mut value = held;
                    Checkbox::new(Bind::bound(&mut value)).label(label).enabled(enabled).show(ui);
                    if value != held {
                        // A known key and a bool: the command can't refuse it.
                        app.run("view.snapToGlyph.options", json!({ key: value })).ok();
                    }
                }
            });
        }
    });
}

/// The byte length of unthreaded text `id` with unapplied typing included ([`pending_parts`]).
fn pending_text_len(st: &DocState, id: NodeId) -> Option<usize> {
    pending_parts(st, id).map(|parts| parts.iter().map(|part| part.len()).sum())
}

/// The bytes of unthreaded text `id` with its `text.editRange` preview included ([`preview_parts`]).
/// Returns `None` for a frame of a threaded story, whose text can reflow from other frames, or when
/// the preview cannot be read.
fn pending_parts(st: &DocState, id: NodeId) -> Option<Vec<&[u8]>> {
    if st.doc.story_of(id).len() > 1 {
        return None;
    }
    preview_parts(st, id)
}

/// The bytes of frame `id` with its `text.editRange` preview included, in order and without
/// copying: the stored runs before the preview's range, the preview's runs, then the stored runs
/// after the range. Returns `None` when the preview is not an edit of `id`, its range does not fit
/// the stored text, or its parameters cannot be read. This does not account for threaded reflow.
fn preview_parts(st: &DocState, id: NodeId) -> Option<Vec<&[u8]>> {
    let (cmd, params) = st.interaction.as_ref()?.preview.as_ref()?;
    if cmd != "text.editRange" || params.get("id")?.as_u64()? != id.0 {
        return None;
    }
    let NodeKind::Text(text) = &st.doc.node(id)?.kind else { return None };
    let start = usize::try_from(params.get("start")?.as_u64()?).ok()?;
    let end = usize::try_from(params.get("end")?.as_u64()?).ok()?;
    if end > vectorcraft_text::edit::runs_len(&text.runs) || start > end {
        return None;
    }
    // The bytes of the stored runs from byte `from` to byte `to` of the stored text.
    let stored = |from: usize, to: usize| {
        let mut at = 0;
        text.runs.iter().filter_map(move |run| {
            let bytes = run.text.as_bytes();
            let (a, b) = (at, at + bytes.len());
            at = b;
            bytes.get(from.clamp(a, b) - a..to.clamp(a, b) - a).filter(|part| !part.is_empty())
        })
    };
    let mut parts: Vec<&[u8]> = stored(0, start).collect();
    for run in params.get("runs")?.as_array()? {
        parts.push(run.get("text")?.as_str()?.as_bytes());
    }
    parts.extend(stored(end, usize::MAX));
    Some(parts)
}

/// The paragraph byte `at` of `parts`, read one after another, is in: how many `\n` come before it.
fn paragraph_index(parts: &[&[u8]], at: usize) -> usize {
    let mut left = at;
    parts
        .iter()
        .map(|part| {
            let taken = left.min(part.len());
            left -= taken;
            part.iter().take(taken).filter(|&&c| c == b'\n').count()
        })
        .sum()
}

/// Whether the Type tool's typing is not in the document yet, so the tool's offsets can reach past
/// the stored text.
fn unapplied_typing(app: &VectorcraftApp, st: &DocState) -> bool {
    app.session.tool_options().get("typing").and_then(Value::as_bool) == Some(true)
        && st.interaction.as_ref().is_some_and(|it| it.label == "Typing" && it.preview.is_some() && Arc::ptr_eq(&it.doc, &st.doc))
}

/// The document's uid, revert, history restore and rollback counts, the Type tool's offsets during
/// unapplied typing in threaded text or when its preview cannot be read, the text hash, the count
/// of story edits ([`story_edits`]), and the paragraphs a change goes to ([`paragraph_target`]).
/// The hash covers the story's text from its start through the last targeted paragraph, read
/// across frame breaks, or all of the story's text when the change goes to the whole story. The
/// hash and the count are 0 when no frame is edited.
pub(crate) type ParagraphTarget = (u64, u64, u64, u64, Option<(usize, usize)>, u64, u64, FormatTarget);

/// The story text that [`paragraph_target`] last read, for the document uid and first frame in
/// `key`, with the story byte its targeted paragraphs end at and its count of edits. `doc` is the
/// document it was read from when no typing preview was read, and the held `Weak` keeps that
/// allocation from being reused.
struct StoryEdits {
    key: (u64, NodeId),
    doc: Option<Weak<vectorcraft_doc::Document>>,
    text: Vec<u8>,
    through: usize,
    edits: u64,
    /// The newest undo step's serial ([`vectorcraft_engine::HistoryEntry::serial`]) when the text
    /// was read, 0 for none.
    step: u64,
}

thread_local! {
    static STORY_EDITS: RefCell<Option<StoryEdits>> = const { RefCell::new(None) };
}

/// How many edits to the story's text before byte `through` (`usize::MAX` for all of it) this
/// thread has seen for the story `key`, with `parts` giving its text now. An edit counts when the
/// text differs from the last read and the changed bytes can start before the last read's
/// `through`. The changed bytes are placed as early as the common end of the two texts allows, so
/// deleting or inserting text that repeats the text next to it counts, also where the edit was
/// after `through`. The count starts at 0 for another story or document. With `doc` set (no
/// typing preview is read) and the same as the last read's, the text is not read again.
/// When the text reads the same as the last read's, an undo step made since that is not the first
/// one is checked as well ([`story_text_changed_between`]): when the story's text in the state it
/// keeps differs from the last read's in bytes that can start before the last read's `through`, edits between the reads canceled out in the text (deleting a paragraph and
/// typing it back), and that counts as an edit too. One step that only reflows or formats the text
/// does not count.
fn story_edits<'a>(
    key: (u64, NodeId),
    doc: Option<&Arc<vectorcraft_doc::Document>>,
    history: &vectorcraft_engine::History,
    parts: impl FnOnce() -> Vec<&'a [u8]>,
    through: usize,
) -> u64 {
    let step = history.undo.last().map_or(0, vectorcraft_engine::HistoryEntry::serial);
    STORY_EDITS.with_borrow_mut(|kept| {
        if let Some(k) = kept.as_mut().filter(|k| k.key == key)
            && let (Some(was), Some(doc)) = (&k.doc, doc)
            && std::ptr::eq(was.as_ptr(), Arc::as_ptr(doc))
        {
            k.through = through;
            return k.edits;
        }
        let parts = parts();
        let len: usize = parts.iter().map(|part| part.len()).sum();
        let edits = match kept.as_mut() {
            Some(k) if k.key == key => {
                let same = k.text.len() == len && parts.iter().flat_map(|part| part.iter()).eq(k.text.iter());
                if same {
                    if step != k.step && story_text_changed_between(history, k.step, key.1, &k.text, k.through) {
                        k.edits += 1;
                    }
                    k.through = through;
                    k.doc = doc.map(Arc::downgrade);
                    k.step = step;
                    return k.edits;
                }
                let new = parts.iter().flat_map(|part| part.iter());
                let suffix = k.text.iter().rev().zip(new.rev()).take_while(|(x, y)| x == y).count();
                let removed = k.text.len().saturating_sub(len);
                k.edits + u64::from(k.text.len().saturating_sub(suffix).saturating_sub(removed) < k.through)
            }
            _ => 0,
        };
        *kept = Some(StoryEdits { key, doc: doc.map(Arc::downgrade), text: parts.concat(), through, edits, step });
        edits
    })
}

/// Whether the story that starts at frame `first`, going from `text` through the states kept by
/// the undo steps made after the step `since` (by serial, 0 for none), other than the first such
/// step, and back to `text`, had an edit whose changed bytes can start before byte `through`
/// (`usize::MAX` for all of the story), placed as [`story_edits`] places them. The first step's
/// state is the one the panel read last, or that state without its unapplied typing, so it is not
/// checked. → `false` when `since` is no longer in the undo history
/// (it was undone or trimmed).
fn story_text_changed_between(history: &vectorcraft_engine::History, since: u64, first: NodeId, text: &[u8], through: usize) -> bool {
    let start = if since == 0 {
        0
    } else {
        match history.undo.iter().rposition(|e| e.serial() == since) {
            Some(i) => i + 1,
            None => return false,
        }
    };
    // No state other than the first one's.
    if history.undo.len() <= start + 1 {
        return false;
    }
    // Whether going from `old` to `new` changes bytes that can start before byte `through` of
    // `old`: the texts differ before `through` (with inserted or removed text placed as early as
    // the text before it allows), or the changed bytes, placed as early as the
    // common end of the two texts allows as in [`story_edits`], start before it.
    let changed = |old: &[u8], new: &[u8]| {
        if old == new {
            return false;
        }
        let mut prefix = old.iter().zip(new.iter()).take_while(|(x, y)| x == y).count();
        // Text inserted or removed at the first difference can be placed earlier where it repeats
        // the text before it.
        let (long, d) = if old.len() >= new.len() { (old, old.len() - new.len()) } else { (new, new.len() - old.len()) };
        if d > 0 {
            while prefix > 0 && long[prefix - 1] == long[prefix - 1 + d] {
                prefix -= 1;
            }
        }
        let suffix = old.iter().rev().zip(new.iter().rev()).take_while(|(x, y)| x == y).count();
        prefix < through || old.len().saturating_sub(suffix).saturating_sub(old.len().saturating_sub(new.len())) < through
    };
    // Each state is compared with the one before it, and the last with `text`. An edit that does
    // not count is after `through`, so it leaves the bytes before `through` where they were.
    let mut prev = std::borrow::Cow::Borrowed(text);
    // A kept state is read without building its lookup table ([`vectorcraft_doc::Document::node_uncached`]):
    // a table per step would add up. The frames are found as [`vectorcraft_doc::Document::story_of`] finds them.
    for entry in history.undo.iter().skip(start + 1) {
        let doc = &entry.doc;
        let frame = |f: &NodeId| matches!(doc.node_uncached(*f).map(|n| &n.kind), Some(NodeKind::Text(t)) if !matches!(t.kind, TextKind::Point));
        let frames: Vec<NodeId> = match doc.text_threads.iter().find(|thread| thread.contains(&first)) {
            Some(thread) if frame(&first) => thread.iter().filter(|f| frame(f)).copied().collect(),
            _ => vec![first],
        };
        let next: Vec<u8> = frames
            .into_iter()
            .filter_map(|frame| match doc.node_uncached(frame).map(|node| &node.kind) {
                Some(NodeKind::Text(t)) => Some(t.runs.iter().flat_map(|run| run.text.as_bytes().iter().copied())),
                _ => None,
            })
            .flatten()
            .collect();
        if changed(&prev, &next) {
            return true;
        }
        prev = std::borrow::Cow::Owned(next);
    }
    changed(&prev, text)
}

/// What the Paragraph panel's number fields edit, as their edit target: the document, counts of
/// File › Revert, Undo or Redo and other rollbacks (`DocState::rollbacks`) that replace its
/// content (after which a node id can name another object), and the paragraphs the changes go to
/// ([`format_target`]): the first and last paragraph the Type tool's selection or caret touches,
/// counted from the start of the story across frame breaks, the story after Select All, else the
/// selected stories. While typing isn't in the document yet, the paragraphs are read in the frame's
/// text with that typing ([`preview_parts`]).
/// A hash of the story's text from its start through the last targeted paragraph's terminating
/// `\n`, read across frame breaks, is a separate part of the target. Reflow that only moves text
/// between frames leaves it unchanged; an edit to the text before or in the targeted paragraphs
/// changes it. When the change goes to the
/// whole story, the hash covers the whole story's text, so inserting or removing a paragraph
/// changes the target and moving unchanged text between the story's frames does not. Text after
/// the last targeted paragraph does not change the hash otherwise. It is 0 when no frame is
/// edited. It stays the same when unthreaded typing is applied.
/// The count of edits to the story's text before the end of the targeted paragraphs
/// ([`story_edits`]) is part of the target too, so deleting or inserting text before them changes
/// it even when the hashed text reads the same afterward. The targeted paragraphs are named by the
/// story's first frame, so reflow that moves them to another frame keeps the target.
/// During unapplied typing in a frame of threaded text, whose text can reflow to other frames when
/// the typing is applied, the Type tool's offsets are part of the target as well. When the preview
/// cannot be read, the stored text is read, and the offsets are also part of the target.
/// A field drops a value typed and not yet committed when this changes, even where the new
/// paragraphs have the same value.
pub(crate) fn paragraph_target(app: &VectorcraftApp) -> Option<ParagraphTarget> {
    let st = app.session.active()?;
    let o = app.session.tool_options();
    let offset = |k: &str| o.get(k).and_then(Value::as_u64).map_or(0, |v| v as usize);
    let mut unread = None;
    let mut text_hash = 0;
    let mut story_edit_count = 0;
    // The change goes to the whole story ([`format_target`]).
    let whole_story = text_story(app).is_some();
    let editing = text_editing(app).and_then(|(id, a, b)| {
        let doc = edited_doc(st);
        let NodeKind::Text(text) = &doc.node(id)?.kind else { return None };
        let typing = unapplied_typing(app, st);
        if typing && doc.story_of(id).len() > 1 {
            unread = Some((offset("start"), offset("end")));
        }
        let (parts, a, b) = match typing.then(|| preview_parts(st, id)).flatten() {
            Some(parts) => (parts, offset("start"), offset("end")),
            None => {
                if typing {
                    unread = Some((offset("start"), offset("end")));
                }
                (text.runs.iter().map(|run| run.text.as_bytes()).collect(), a, b)
            }
        };
        // The story's text, frame after frame, with the edited frame's text read as above.
        let story = doc.story_of(id);
        let frame_parts = |frame: &NodeId| -> Vec<&[u8]> {
            match doc.node(*frame).map(|node| &node.kind) {
                Some(NodeKind::Text(text)) => text.runs.iter().map(|run| run.text.as_bytes()).collect(),
                _ => Vec::new(),
            }
        };
        let earlier: Vec<&[u8]> = story.iter().take_while(|&&frame| frame != id).flat_map(frame_parts).collect();
        let before: usize = earlier.iter().map(|part| part.len()).sum();
        let head: Vec<&[u8]> = earlier.into_iter().chain(parts.iter().copied()).collect();
        // Paragraph formatting keeps the selection inside the edited frame.
        let len: usize = parts.iter().map(|part| part.len()).sum();
        let first = paragraph_index(&head, before + a.min(b).min(len));
        let last = paragraph_index(&head, before + a.max(b).min(len));
        // The story's text from its start through the last targeted paragraph's terminating `\n`,
        // or all of it when the change goes to the whole story. Later frames are read only as far
        // as needed.
        let later = || story.iter().skip_while(|&&frame| frame != id).skip(1).flat_map(frame_parts);
        let all = || head.iter().copied().chain(later()).collect::<Vec<&[u8]>>();
        let mut hasher = DefaultHasher::new();
        let mut paragraph = 0;
        // The story byte just after the last targeted paragraph's terminating `\n`, if it has one
        // and the change does not go to the whole story.
        let mut through = None;
        let mut at = 0;
        for part in head.iter().copied().chain(later()) {
            let mut end = part.len();
            if !whole_story {
                for (i, &byte) in part.iter().enumerate() {
                    if byte == b'\n' {
                        paragraph += 1;
                        if paragraph > last {
                            end = i + 1;
                            through = Some(at + end);
                            break;
                        }
                    }
                }
            }
            hasher.write(&part[..end]);
            at += end;
            if through.is_some() {
                break;
            }
        }
        text_hash = hasher.finish();
        // Paragraphs are keyed by the story rather than the frame, so reflow that moves them to
        // another frame of the story keeps the target.
        let first_frame = story.first().copied().unwrap_or(id);
        // Without a typing preview, the story's text changes only with the document.
        let doc = (!typing).then_some(doc);
        story_edit_count = story_edits((st.uid, first_frame), doc, &st.history, all, through.unwrap_or(usize::MAX));
        Some((first_frame, first, last))
    });
    let target = format_target(app, editing);
    Some((st.uid, st.reverts, st.history_restores, st.rollbacks, unread, text_hash, story_edit_count, target))
}

/// The Font Size field of the bars, named `name`: typed, stepped, scrubbed or picked from the
/// presets, in the type unit, blank where the selected text's sizes differ. A value typed and not
/// yet committed stays with the text it was typed for ([`character_target`]).
fn size_field(app: &mut VectorcraftApp, ui: &mut Ui, name: &'static str) {
    let target = character_target(app, false);
    let unit = type_unit(app);
    let mut lengths = LengthUnits::new(UnitKind::Points, unit.kind, unit.pixels_per_inch);
    lengths.bare = unit.bare;
    let scale = unit_scale(unit);
    let units = Env::of(ui).units();
    let presets: Vec<Entry<NumberPick>> = SIZE_PRESETS
        .iter()
        .map(|&p| {
            let points = f64::from(p);
            Entry::new(NumberPick::Number(points), units.number(points * scale, 0..=2))
        })
        .collect();
    let mut size = shared_effective(app, |s| s.size);
    let out = NumberField::length(name, Bind::bound(&mut size), lengths)
        .range(0.1..=1296.0)
        .presets(&presets)
        .preview_presets(app.session.prefs.font_preview)
        .edit_target(&target)
        .show(ui);
    let preview = match out.preset_preview {
        Preview::Shows(NumberPick::Number(size)) => Preview::Shows(json!({"size": size})),
        Preview::Ended | Preview::Shows(_) => Preview::Ended,
        _ => Preview::Unchanged,
    };
    font_menu::apply_style_preview(app, out.edit.response.id, preview);
    for event in out.edit.events.iter() {
        apply_text_number(app, event, |app, size| style(app, json!({ "size": size })));
    }
}

/// The Control bar's type controls, for type that is selected or edited, or for new type: the
/// Character link (the Character panel in a popover), the font family and style menus and the Font
/// Size field. The bar's own elision trims them, so they always show: it returns `true`.
pub(crate) fn control_bar(app: &mut VectorcraftApp, ui: &mut Ui) -> bool {
    if char_style(app).is_none() {
        return true;
    }
    Divider::vertical().show(ui);
    let link = crate::panels::option_link(tl!("Character:")).show(ui).response;
    Popover::new(tl!("Character options"), Bind::kept()).overlay(|overlay| overlay.opened_by(&link, Trigger::Click)).show(ui, |ui, _| {
        Stack::new().fill_width().least_width(LeastWidth::DockColumn).show(ui, |ui, _| super::popup_view::show(app, ui, show));
    });
    Row::new().show(ui, |ui, _| {
        font_menu::font_fields(app, ui);
        size_field(app, ui, tl!("Font Size"));
    });
    true
}

/// The Contextual Task Bar's type controls while type is selected or edited: the font fields and the
/// Font Size field, named for screen readers.
pub(crate) fn task_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    if text_style(app).is_none() {
        return;
    }
    font_menu::font_fields(app, ui);
    size_field(app, ui, tl!("Font Size"));
}

/// What [`size_field`] shows and edits, besides the language and Font Preview: the size, the type unit, whether numbers
/// without units are points, and the edit target.
pub(crate) fn size_inputs(app: &VectorcraftApp) -> impl PartialEq + Send + Sync + 'static + use<> {
    let bare_points = app.session.prefs.numbers_without_units_are_points;
    (shared_effective(app, |s| s.size), app.session.type_unit(), bare_points, character_target(app, false))
}

/// The position kind (`normal`, `superscript` or `subscript`) that every character a Superscript
/// or Subscript toggle changes has, else `""`: at a Type tool caret with no characters selected
/// every character of the text (of each frame of a threaded story), as the toggle changes all of
/// it there ([`run_format`], [`range_style`]), else the characters [`shared`] reads. Superscripts
/// in different proportions count as superscript.
fn shared_position(app: &VectorcraftApp) -> &'static str {
    let Some((id, _, _)) = text_editing(app).filter(|&(_, a, b)| b <= a) else {
        return shared(app, |s| s.position.id()).unwrap_or("");
    };
    let Some(st) = app.session.active() else { return "" };
    let mut acc = Shared::None;
    for frame in text_story(app).unwrap_or_else(|| vec![id]) {
        if let Some(NodeKind::Text(t)) = st.doc.node(frame).map(|n| &n.kind) {
            each_paragraph_run(t, None, |_, style, _| acc.add(style.position.id()));
        }
    }
    acc.value().unwrap_or("")
}

/// The `text.setFormat` params of the Superscript or Subscript toggle `p` for text whose
/// position is `position`: `normal` when `p` is on, else `p`, which turns the other one off.
fn position_toggle(position: &str, p: &str) -> Value {
    json!({"position": if position == p { "normal" } else { p }})
}

/// A panel menu row: a command with its label and state, a command that takes both from the command catalog
/// ([`option_rows`]), a separator, or a submenu.
enum Item {
    Row(CommandRef, String, CommandState),
    Option(&'static str),
    Separator,
    Submenu(String, Vec<Item>),
}

/// The row of command `id` with `params`.
fn row(id: &str, params: Value, label: &str, state: CommandState) -> Item {
    Item::Row(CommandRef::with_params(id, params), label.to_string(), state)
}

/// A `ui.character.set` row: attribute `key` set to `value`, checked while the selection has it.
fn set_row(key: &str, value: &str, label: &str, checked: bool, enabled: bool) -> Item {
    row("ui.character.set", json!({"key": key, "value": value}), label, CommandState::new().enabled(enabled).checked(checked))
}

/// The Character Direction submenu: Default, Left to Right and Right to Left set the characters the
/// panel acts on ([`char_cmd`]) as the bidi algorithm sets them, or left to right or right to left
/// inside their paragraph. The direction those characters share is checked, and none is checked
/// when they differ. At a caret in text the Type tool edits ([`at_caret`]) the items are disabled.
fn char_direction_items(app: &VectorcraftApp, has: bool) -> Vec<Item> {
    use vectorcraft_doc::ParaDirection;
    let direction = shared(app, |s| s.char_direction);
    let enabled = has && text_editing(app).is_none_or(|range| !at_caret(app, range));
    [
        (tl!("Default"), None, "default"),
        (tl!("Left to Right"), Some(ParaDirection::LeftToRight), "leftToRight"),
        (tl!("Right to Left"), Some(ParaDirection::RightToLeft), "rightToLeft"),
    ]
    .into_iter()
    .map(|(label, d, key)| set_row("charDirection", key, label, direction == Some(d), enabled))
    .collect()
}

/// The Character Alignment submenu: where characters smaller than the largest on their line line up.
fn char_align_items(app: &VectorcraftApp, has: bool) -> Vec<Item> {
    use vectorcraft_doc::CharAlign;
    let align = shared(app, |s| s.char_align);
    [
        (tl!("Roman Baseline"), CharAlign::RomanBaseline, "romanBaseline"),
        (tl!("Em Box Top/Right"), CharAlign::EmBoxTop, "emBoxTop"),
        (tl!("Em Box Center"), CharAlign::EmBoxCenter, "emBoxCenter"),
        (tl!("Em Box Bottom/Left"), CharAlign::EmBoxBottom, "emBoxBottom"),
        (tl!("ICF Top/Right"), CharAlign::IcfTop, "icfTop"),
        (tl!("ICF Bottom/Left"), CharAlign::IcfBottom, "icfBottom"),
    ]
    .into_iter()
    .map(|(label, a, key)| set_row("charAlign", key, label, align == Some(a), has))
    .collect()
}

/// The numeral systems Character panel menu › Digits lists after Default, with their English
/// labels, translated in the `digits` context (Hindi, Bengali, Tamil… are also languages): the
/// Arabic-script ones, then the Indic scripts' own digits from Devanagari on.
pub(crate) const DIGITS: [(&str, vectorcraft_doc::Digits); 12] = {
    use vectorcraft_doc::Digits;
    [
        ("Arabic", Digits::Arabic),
        ("Hindi", Digits::Hindi),
        ("Farsi", Digits::Farsi),
        ("Devanagari", Digits::Devanagari),
        ("Bengali", Digits::Bengali),
        ("Gurmukhi", Digits::Gurmukhi),
        ("Gujarati", Digits::Gujarati),
        ("Odia", Digits::Odia),
        ("Tamil", Digits::Tamil),
        ("Telugu", Digits::Telugu),
        ("Kannada", Digits::Kannada),
        ("Malayalam", Digits::Malayalam),
    ]
};

/// Character panel menu › Digits: the numeral system the selected characters' digits are drawn in
/// (checked when they share it).
fn digits_items(app: &VectorcraftApp, has: bool) -> Vec<Item> {
    use vectorcraft_doc::Digits;
    let digits = shared(app, |s| s.digits);
    let mut items = vec![set_row("digits", Digits::Default.id(), tl!("Default"), digits == Some(Digits::Default), has)];
    for (label, d) in DIGITS {
        if d == Digits::Devanagari {
            items.push(Item::Separator);
        }
        items.push(set_row("digits", d.id(), crate::i18n::tr_ctx(crate::i18n::current(), "digits", label), digits == Some(d), has));
    }
    items
}

/// The panel menu's rows with their labels and states: the one list [`menu_rows`] shows and
/// [`menu_states`] describes.
fn menu_items(app: &VectorcraftApp) -> Vec<Item> {
    let has = char_style(app).is_some();
    // Superscript and Subscript are commands of selected type, and Fractional Widths is a type object's.
    let typed = has && !sets_new_type(app);
    let prefs = &app.session.prefs;
    // A check item is checked when every character the panel acts on has it; choosing it with a
    // mixed selection turns it on.
    let toggle = |key: &str, label: &str, enabled: bool| {
        row("ui.character.toggle", json!({"key": key}), label, CommandState::new().enabled(enabled).checked(toggled(app, key)))
    };
    let option = |option: &str, shown: bool, hide: &str, show: &str| {
        row("ui.character.show", json!({"option": option}), if shown { hide } else { show }, CommandState::new())
    };
    let position = shared_position(app);
    let place = |id: &str, label: &str, p: &str| row(id, Value::Null, label, CommandState::new().enabled(typed).checked(position == p));
    let mut items = vec![
        option("options", !app.ui.character_hide_options, tl!("Hide Options"), tl!("Show Options")),
        option("snapToGlyph", app.ui.snap_to_glyph_options, tl!("Hide Snap to Glyph Options"), tl!("Show Snap to Glyph Options")),
        option("fontHeight", app.ui.character_font_height, tl!("Hide Font Height Options"), tl!("Show Font Height Options")),
        Item::Option(option_rows::EAST_ASIAN),
        Item::Option(option_rows::INDIC),
        Item::Separator,
        toggle("allCaps", tl!("All Caps"), has),
        toggle("underline", tl!("Underline"), has),
        toggle("strikethrough", tl!("Strikethrough"), has),
        toggle("smallCaps", tl!("Small Caps"), has),
        place("type.superscript", tl!("Superscript"), "superscript"),
        place("type.subscript", tl!("Subscript"), "subscript"),
        Item::Separator,
    ];
    if prefs.show_east_asian_options {
        items.push(Item::Submenu(tl!("Character Alignment").to_string(), char_align_items(app, has)));
        items.extend([
            toggle("proportionalMetrics", tl!("Proportional Metrics"), has),
            toggle("tateChuYoko", tl!("Tate-chu-yoko"), has),
            row("ui.tateChuYokoSettings", Value::Null, tl!("Tate-chu-yoko Settings…"), CommandState::new().enabled(has)),
            toggle("warichu", tl!("Warichu"), has),
            row("ui.warichuSettings", Value::Null, tl!("Warichu Settings…"), CommandState::new().enabled(has)),
            toggle("standardVerticalRoman", tl!("Standard Vertical Roman Alignment"), has),
            Item::Separator,
        ]);
    }
    if prefs.show_indic_options {
        // A mixed selection is unchecked; choosing Kashidas enables them for the whole range. A caret has none to set.
        let selected_characters = text_editing(app).is_none_or(|range| !at_caret(app, range));
        items.extend([
            Item::Submenu(tl!("Digits").to_string(), digits_items(app, has)),
            Item::Submenu(tl!("Character Direction").to_string(), char_direction_items(app, has)),
            toggle("kashidas", tl!("Kashidas"), has && selected_characters),
            Item::Separator,
        ]);
    }
    let open = app.session.active().is_some();
    let system = app.session.active().is_some_and(|st| st.doc.setup.system_layout);
    items.extend([
        toggle("noBreak", tl!("No Break"), has),
        row("type.fractionalWidths", Value::Null, tl!("Fractional Widths"), CommandState::new().enabled(typed).checked(fractional_widths_on(app))),
        // System Layout is whole-point spacing for every text object in the document: a document is enough.
        row("type.systemLayout", Value::Null, tl!("System Layout"), CommandState::new().enabled(open).checked(system)),
        Item::Separator,
    ]);
    // The installed fonts are always listed; this picks up fonts installed since the app started.
    #[cfg(not(target_arch = "wasm32"))]
    items.push(row("ui.character.refreshFonts", json!({}), tl!("Refresh Font List"), CommandState::new()));
    items.push(row("ui.character.reset", json!({}), tl!("Reset Panel"), CommandState::new().enabled(has)));
    items
}

/// `items` as the panel menu's rows.
fn panel_rows(items: Vec<Item>) -> Vec<PanelRow> {
    // PLAN: assumed PanelRow::{Command, Separator, Submenu} as ui-widgets menu/panel.rs defines them.
    items
        .into_iter()
        .map(|item| match item {
            Item::Row(command, ..) => PanelRow::Command(command),
            Item::Option(id) => option_rows::row(id),
            Item::Separator => PanelRow::Separator,
            Item::Submenu(label, rows) => PanelRow::Submenu(label.into(), panel_rows(rows)),
        })
        .collect()
}

/// The Character panel menu's rows.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    panel_rows(menu_items(app))
}

/// Gives each row of the Character panel menu its label, check and enabled state, except the ones the command catalog
/// gives theirs.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    fn record(items: Vec<Item>, states: &mut CommandStates) {
        for item in items {
            match item {
                Item::Row(command, label, state) => states.set(command, state.title(label)),
                Item::Submenu(_, rows) => record(rows, states),
                Item::Option(_) | Item::Separator => {}
            }
        }
    }
    record(menu_items(app), states);
}

/// Runs the `ui.character.*` command `id`; `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let action = id.strip_prefix("ui.character.")?;
    // A row the menu shows disabled does nothing, however it is run.
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    if states.get(&CommandRef::with_params(id, params.clone())).is_some_and(|state| !state.is_enabled()) {
        return Some(Err(format!("{id} is not available now")));
    }
    Some(run_action(app, action, params))
}

fn run_action(app: &mut VectorcraftApp, action: &str, params: &Value) -> Result<Value, String> {
    let text = |name: &str| params.get(name).and_then(Value::as_str).ok_or_else(|| format!("ui.character.{action} needs {name}"));
    match action {
        "toggle" => {
            let key = text("key")?;
            if !TOGGLES.iter().any(|(k, _)| *k == key) {
                return Err(format!("unknown character attribute {key}"));
            }
            text_editing_kept(app)?;
            let on = !toggled(app, key);
            format(app, json!({ key: on }));
            Ok(json!(on))
        }
        "set" => {
            let key = text("key")?;
            if !["charAlign", "charDirection", "digits"].contains(&key) {
                return Err(format!("unknown character attribute {key}"));
            }
            let value = params.get("value").cloned().ok_or("ui.character.set needs value")?;
            format(app, json!({ key: value }));
            Ok(Value::Null)
        }
        "show" => {
            let flip = |flag: &mut bool| {
                *flag = !*flag;
                *flag
            };
            let on = match text("option")? {
                "options" => flip(&mut app.ui.character_hide_options),
                "fontHeight" => flip(&mut app.ui.character_font_height),
                "snapToGlyph" => {
                    let on = flip(&mut app.ui.snap_to_glyph_options);
                    app.ui.snap_to_glyph_reveal = on;
                    on
                }
                other => return Err(format!("unknown character option {other}")),
            };
            Ok(json!(on))
        }
        "reset" => {
            reset_panel(app)?;
            Ok(Value::Null)
        }
        #[cfg(not(target_arch = "wasm32"))]
        "refreshFonts" => {
            let r = app.run("text.rescanFonts", json!({}))?;
            if r["warning"].is_null() {
                app.status(format!("{} font families available", r["families"]));
            }
            Ok(r)
        }
        other => Err(format!("unknown command ui.character.{other}")),
    }
}

/// Whether Fractional Widths is on for the type the panel shows: the object being edited, else
/// the first selected text object. On when there is no type (the item is disabled then).
fn fractional_widths_on(app: &VectorcraftApp) -> bool {
    if let Some((id, _, _)) = text_editing(app)
        && let Some(NodeKind::Text(t)) = app.session.active().and_then(|d| d.doc.node(id)).map(|n| &n.kind)
    {
        return t.fractional_widths;
    }
    first_selected_text(app).is_none_or(|t| t.fractional_widths)
}

/// Reset Panel, in one undo step: the type objects the panel acts on take the Sharp anti-aliasing
/// method, and the characters the panel acts on ([`char_cmd`]) take tracking 0, Auto leading and
/// kerning, no baseline shift, 100% scales, no rotation, no underline or strikethrough, All Caps
/// and Small Caps off, the normal position (neither superscript nor subscript), Roman Baseline
/// character alignment, Proportional Metrics, Tate-chu-yoko, Warichu, Standard Vertical Roman Alignment and
/// No Break off, Tate-chu-yoko Settings Up/Down and Left/Right 0, the default Warichu Settings (2 lines, no
/// line gap, 50%, Auto alignment, 1 character before and after a break), Insert Aki Left and Right 0, Tsume 0, the Default character direction,
/// Kashidas on, the Default digits, Adjust Horizontal and Vertical Diacritic Position 0 and the Em Box
/// font height reference, whether or not Show East Asian
/// Options, Show Indic Options and Show Font Height Options are on. Area type with Dynamic Text
/// (Block) on keeps its frame's Line Gap. Keep typing and the active text-field edit before grouping the
/// reset. Inside an undo group that is already open, the reset is part of that group's step. With no
/// type selected, new type takes the character settings, and there is no undo step.
fn reset_panel(app: &mut VectorcraftApp) -> Result<(), String> {
    text_editing_kept(app)?;
    let new_type = sets_new_type(app);
    let open = new_type || app.session.active().is_some_and(|st| st.undo_group.is_some());
    if !open {
        app.session.begin_named_undo_group(Some("Reset Panel".into()));
    }
    let d = CharStyle::default();
    // Dynamic Text's Line Gap is the frame's, so the reset leaves it as it is.
    style(app, json!({"tracking": 0, "leading": "auto", "keepLineGap": true}));
    format(
        app,
        json!({
            "kerning": "auto", "baselineShift": 0, "hScale": 100, "vScale": 100, "rotation": 0, "underline": false, "strikethrough": false,
            "allCaps": false, "smallCaps": d.small_caps.is_some(), "position": d.position.id(), "charAlign": d.char_align,
            "proportionalMetrics": d.proportional_metrics, "tateChuYoko": d.tate_chu_yoko,
            "tcyUpDown": d.tcy_up_down, "tcyLeftRight": d.tcy_left_right, "akiLeft": d.aki_left, "akiRight": d.aki_right,
            "tsume": d.tsume, "warichu": d.warichu, "warichuLines": d.warichu_lines, "warichuGap": d.warichu_gap, "warichuScale": d.warichu_scale,
            "warichuAlign": d.warichu_align, "warichuCharsBefore": d.warichu_chars_before, "warichuCharsAfter": d.warichu_chars_after,
            "standardVerticalRoman": d.standard_vertical_roman, "noBreak": d.no_break, "charDirection": "default", "kashidas": d.kashidas,
            "digits": d.digits, "diacriticHorizontal": d.diacritic_horizontal, "diacriticVertical": d.diacritic_vertical,
            "fontHeightReference": d.font_height_reference
        }),
    );
    if !new_type {
        set_anti_alias(app, TypeAntiAlias::Sharp);
    }
    // Closes the active document's undo group only, so an undo group open in another document
    // stays open.
    if !open && let Some(st) = app.session.active_mut() {
        st.undo_group = None;
    }
    Ok(())
}

// ---------- Ruby (ふりがな, phonetic guide) ----------

/// The Ruby section's fields, kept between frames; `synced` is the selection and ruby they were
/// read from, so they reload when either changes.
#[derive(Clone, Debug, PartialEq)]
struct RubyFields {
    reading: String,
    /// "above" or "below" (right/left of the column in vertical type).
    position: String,
    /// "start", "center" or "end".
    align: String,
    /// Percentage of the base text's size, 1–100.
    size: f64,
    overhang: bool,
    synced: String,
}

impl Default for RubyFields {
    fn default() -> Self {
        Self { reading: String::new(), position: "above".into(), align: "center".into(), size: 50.0, overhang: true, synced: String::new() }
    }
}

impl RubyFields {
    /// The fields of `span`, or the defaults (no reading, above, centred, half size, overhanging).
    fn from_span(span: Option<&RubySpan>) -> Self {
        let mut f = Self::default();
        if let Some(r) = span {
            f.reading.clone_from(&r.text);
            f.position = ruby_position_id(r.position).into();
            f.align = ruby_align_id(r.align).into();
            f.size = r.safe_size_percent();
            f.overhang = r.overhang;
        }
        f
    }
}

/// Every type node of the selection: each selected object and, below a group, its type objects —
/// in selection order, and a selected type object itself counts ([`ruby_target`] and
/// [`ruby_blocked`] both read the selection through this, so they agree on how many there are).
fn ruby_nodes(app: &VectorcraftApp) -> Vec<(NodeId, TextKind)> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let mut out = Vec::new();
    for node in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        node.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                out.push((n.id, t.kind.clone()));
            }
        });
    }
    out
}

/// The text the Ruby section acts on: the Type tool's selected characters when it edits a range,
/// else the selected type's whole text. None when the selection is not exactly one text object
/// ([`ruby_blocked`] tells the section why: several type objects, or type on a path), so a Ruby
/// action never runs on only the first of several objects. On type on a path the section offers
/// no Apply (ruby is not drawn there); the command itself does not refuse it.
fn ruby_target(app: &VectorcraftApp) -> Option<(NodeId, usize, usize)> {
    if let Some((id, a, b)) = text_editing(app) {
        return (b > a).then_some((id, a, b));
    }
    let texts = ruby_nodes(app);
    if texts.len() != 1 {
        return None;
    }
    let st = app.session.active()?;
    let id = texts[0].0;
    let NodeKind::Text(t) = &st.doc.node(id)?.kind else { return None };
    let len = t.plain_text().len();
    (len > 0).then_some((id, 0, len))
}

/// Why the Ruby section cannot act on the current selection: more than one type object is
/// selected, or the type is on a path (ruby is drawn only for point and area type). None when
/// [`ruby_target`] names one text object, or when there is no type at all.
fn ruby_blocked(app: &VectorcraftApp) -> Option<RubyBlocked> {
    if let Some((id, a, b)) = text_editing(app)
        && b > a
    {
        // The edited range is in one text: its kind decides, whatever else is selected.
        let on_path = app
            .session
            .active()
            .and_then(|st| st.doc.node(id))
            .is_some_and(|n| matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::OnPath { .. })));
        return on_path.then_some(RubyBlocked::OnPath);
    }
    let texts = ruby_nodes(app);
    if texts.len() > 1 {
        return Some(RubyBlocked::Many);
    }
    let on_path = texts.iter().any(|(_, kind)| matches!(kind, TextKind::OnPath { .. }));
    (texts.len() == 1 && on_path).then_some(RubyBlocked::OnPath)
}

/// Why the Ruby section cannot act on the current selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RubyBlocked {
    /// More than one type object is selected (with the Type tool, only one text is edited).
    Many,
    /// Type on a path: the ruby is not drawn there.
    OnPath,
}

/// The ruby over `a..b` of `t`: the first span touching the range.
fn ruby_in(t: &TextObject, a: usize, b: usize) -> Option<&RubySpan> {
    t.ruby_in(a, b).next()
}

/// `position` as `type.ruby` takes it.
fn ruby_position_id(position: RubyPosition) -> &'static str {
    match position {
        RubyPosition::Above => "above",
        RubyPosition::Below => "below",
    }
}

/// `align` as `type.ruby` takes it.
fn ruby_align_id(align: RubyAlign) -> &'static str {
    match align {
        RubyAlign::Center => "center",
        RubyAlign::Start => "start",
        RubyAlign::End => "end",
    }
}

/// One option the section changes on its own, without the reading: `type.ruby`'s `optionsOnly`
/// sets it on every reading under the selection and leaves their readings and ranges alone.
#[derive(Clone, Copy)]
enum RubyOption {
    Position(&'static str),
    Align(&'static str),
    Size(f64),
    Overhang(bool),
}

/// The selection and ruby the section's fields were built from, for the document `uid` at revert
/// count `reverts`. Node ids are only unique within a document (and a reverted document restarts
/// its ids), so two documents or two versions of one can share id, range and ruby: the key names
/// the document and its revert count too, so a draft reading never moves to another one.
fn ruby_sync_key(uid: u64, reverts: u64, id: NodeId, a: usize, b: usize, span: Option<&RubySpan>) -> String {
    let ruby = span.map_or_else(String::new, |r| format!("{}|{:?}|{:?}|{}|{}", r.text, r.position, r.align, r.size_percent, r.overhang));
    format!("{uid}:{reverts}:{}:{a}:{b}:{ruby}", id.0)
}

/// The `type.ruby` params of the section: set the reading over `a..b`, or `remove` it.
fn ruby_params(id: NodeId, a: usize, b: usize, f: &RubyFields, remove: bool) -> Value {
    let mut p = json!({"id": id.0, "start": a, "end": b, TYPE_SELECTION: true});
    if remove {
        p["remove"] = json!(true);
        return p;
    }
    p["text"] = json!(f.reading.trim());
    p["position"] = json!(f.position);
    p["align"] = json!(f.align);
    p["size"] = json!(f.size);
    p["overhang"] = json!(f.overhang);
    p
}

/// The `type.ruby` params of an option edit: the one option changed and `optionsOnly`, so every
/// reading under `a..b` takes it without a reading being replaced or merged into another.
fn ruby_option_params(id: NodeId, a: usize, b: usize, option: RubyOption) -> Value {
    let mut p = json!({"id": id.0, "start": a, "end": b, "optionsOnly": true, TYPE_SELECTION: true});
    match option {
        RubyOption::Position(value) => p["position"] = json!(value),
        RubyOption::Align(value) => p["align"] = json!(value),
        RubyOption::Size(value) => p["size"] = json!(value),
        RubyOption::Overhang(value) => p["overhang"] = json!(value),
    }
    p
}

/// A dim secondary label, as the section's applied mark draws: theme `text.muted` through `Text`.
fn dim_label(ui: &mut Ui, text: &str) {
    Text::new(text.to_owned()).shade(Shade::Muted).show(ui);
}

/// A row of the Ruby section: `label` (the catalog word, without its colon) names the row and its
/// control, and the control sits in the field's slot beside it. The colon is added to the word so
/// the catalog keeps the word it already has (`Reading`, `Position`, `Align`, `Size`).
fn ruby_row(ui: &mut Ui, label: &str, mut body: impl FnMut(&mut Ui, &str)) {
    let name = format!("{label}:");
    FormField::new(name.clone()).show(ui, |ui, _| body(ui, &name));
}

/// The Ruby section's controls of one frame: whether Apply and Remove are enabled, the option the
/// frame raised, and whether an action button already fired (so the framework's second pass of the
/// body leaves it alone).
struct RubyButtons {
    /// Apply is enabled: there is a reading to write.
    reading: bool,
    /// Remove is enabled: there is a ruby under the selection to take off.
    remove: bool,
    option: Option<RubyOption>,
    /// Apply or Remove fired this frame.
    apply: bool,
    remove_fired: bool,
    taken: bool,
}

/// Draw the Ruby section: the reading over the selected characters, its position, alignment, size
/// and overhang, with Apply and Remove. Every action goes through `type.ruby` in one undo step; the
/// fields follow the selection and the first ruby under it. An option edit sets that option on
/// every reading under the selection, each keeping its reading and its range (`optionsOnly`); Apply
/// replaces the ruby over the selection with the reading and options shown. With more than one
/// type object selected (`ruby_blocked`) the section only says so, since an action would reach the
/// first object alone. On type on a path it offers no action but Remove.
fn ruby_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    if ruby_blocked(app) == Some(RubyBlocked::Many) {
        ui.add_space(4.0);
        Divider::horizontal().show(ui);
        Stack::new().show(ui, |ui, _| {
            Text::new(tl!("Ruby")).role(TypeRole::BodyStrong).show(ui);
            dim_label(ui, tl!("Select a single text object to edit its ruby."));
        });
        return;
    }
    let Some((id, a, b)) = ruby_target(app) else { return };
    // Type on a path draws no ruby, so only Remove stays available: it takes off a reading the
    // file may carry there.
    let blocked = ruby_blocked(app);
    // The readings the selection touches, as they are before this frame's edit: their first one
    // fills the fields, and an option edit goes to every one of them. Cloned, since the commands
    // below take the app mutably.
    let under: Vec<RubySpan> = app.session.active().and_then(|st| st.doc.node(id)).map_or_else(Vec::new, |n| match &n.kind {
        NodeKind::Text(t) => t.ruby_in(a, b).cloned().collect(),
        _ => Vec::new(),
    });
    let span = under.first().cloned();
    // The document's identity, so a draft reading does not follow a same-numbered node in another
    // document or after a Revert.
    let (uid, reverts) = app.session.active().map_or((0, 0), |st| (st.uid, st.reverts));
    let key = ruby_sync_key(uid, reverts, id, a, b, span.as_ref());
    let mut f = pstate::<RubyFields>(ui.ctx(), "ruby-fields");
    if f.synced != key {
        f = RubyFields::from_span(span.as_ref());
        f.synced.clone_from(&key);
    }
    let blocked_action = blocked.is_some();
    // The selected characters the fields stand for: a value typed and not yet committed there is kept
    // while they stay selected, and dropped when the selection moves to other text or a range.
    let target = character_target(app, false);
    let mut buttons = RubyButtons {
        reading: !f.reading.trim().is_empty() && !blocked_action,
        remove: span.is_some() && blocked != Some(RubyBlocked::Many),
        option: None,
        apply: false,
        remove_fired: false,
        taken: false,
    };
    ui.add_space(4.0);
    Divider::horizontal().show(ui);
    Stack::new().show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            Text::new(tl!("Ruby")).role(TypeRole::BodyStrong).show(ui);
            if span.is_some() && blocked != Some(RubyBlocked::OnPath) {
                dim_label(ui, tl!("applied"));
            }
        });
        if blocked == Some(RubyBlocked::OnPath) {
            dim_label(ui, tl!("Ruby is not drawn on type on a path."));
        }
        // On type on a path nothing is applied, so the fields are disabled and show no offer.
        ruby_row(ui, tl!("Reading"), |ui, name| {
            let field = TextField::new(name.to_owned(), Bind::bound(&mut f.reading)).placeholder(tl!("Reading")).enabled(!blocked_action);
            field.edit_target(&target).show(ui);
        });
        // Options and reading are edited normally; below, a blocked section sends nothing but Remove.

        ruby_row(ui, tl!("Position"), |ui, name| {
            // A Select, not an editable ComboBox: only the stored values can be picked.
            let options = [Entry::new("above".to_string(), tl!("Above")), Entry::new("below".to_string(), tl!("Below"))];
            let pick = Select::new(name.to_owned(), Bind::given(f.position.clone()), &options).enabled(!blocked_action).show(ui);
            let picked = pick.events.committed().cloned().filter(|value| *value != f.position);
            if let Some(value) = picked {
                // Every reading under the selection takes it; a selection without one takes it
                // when Apply writes the reading.
                if under.iter().any(|r| ruby_position_id(r.position) != value) {
                    // One of the two stored values: `Select` offers nothing else.
                    let option = match value.as_str() {
                        "below" => RubyOption::Position("below"),
                        _ => RubyOption::Position("above"),
                    };
                    buttons.option = Some(option);
                }
                f.position = value;
            }
        });
        ruby_row(ui, tl!("Align"), |ui, name| {
            let options = [
                Entry::new("start".to_string(), tl!("Start")),
                Entry::new("center".to_string(), tl!("Center")),
                Entry::new("end".to_string(), tl!("End")),
            ];
            let pick = Select::new(name.to_owned(), Bind::given(f.align.clone()), &options).enabled(!blocked_action).show(ui);
            let picked = pick.events.committed().cloned().filter(|value| *value != f.align);
            if let Some(value) = picked {
                if under.iter().any(|r| ruby_align_id(r.align) != value) {
                    let option = match value.as_str() {
                        "start" => RubyOption::Align("start"),
                        "end" => RubyOption::Align("end"),
                        _ => RubyOption::Align("center"),
                    };
                    buttons.option = Some(option);
                }
                f.align = value;
            }
        });
        ruby_row(ui, tl!("Size"), |ui, name| {
            let out = NumberField::new(name.to_owned(), Bind::given(Some(f.size)))
                .range(1.0..=100.0)
                .step(1.0)
                .unit("%")
                .enabled(!blocked_action)
                .edit_target(&target)
                .show(ui);
            // Scrubbing sets the value as it goes and commits at the release; typed, it commits on
            // Enter or focus loss. The committed size then goes to every reading under the
            // selection, unless they all have it.
            if let Some(size) = out.events.committed().copied().flatten() {
                f.size = size;
                if under.iter().any(|r| r.safe_size_percent() != f.size) {
                    buttons.option = Some(RubyOption::Size(f.size));
                }
            }
        });
        // On a line of its own: the Size field's slot has the width of its number, which cuts the label off.
        let on = Checkbox::new(Bind::given(f.overhang)).label(tl!("Overhang")).enabled(!blocked_action).show(ui);
        if let Some(&on) = on.events.committed() {
            f.overhang = on;
            if under.iter().any(|r| r.overhang != on) {
                buttons.option = Some(RubyOption::Overhang(on));
            }
        }
        Row::new().show(ui, |ui, _| {
            if buttons.taken {
                return;
            }
            let a = Button::new(tl!("Apply")).enabled(buttons.reading).show(ui);
            let r = Button::new(tl!("Remove")).enabled(buttons.remove).show(ui);
            if a.clicked() {
                buttons.apply = true;
                buttons.taken = true;
            } else if r.clicked() {
                buttons.remove_fired = true;
                buttons.taken = true;
            }
        });
    });
    // Apply replaces the ruby over the selection with the reading and options shown; Remove takes
    // the ruby off it; an option edit sends only that option (`optionsOnly`), so the readings under
    // the selection keep their readings and ranges instead of collapsing into one.
    let params = if buttons.remove_fired {
        Some(ruby_params(id, a, b, &f, true))
    } else if buttons.apply {
        Some(ruby_params(id, a, b, &f, false))
    } else if blocked_action {
        None
    } else {
        buttons.option.map(|option| ruby_option_params(id, a, b, option))
    };
    if let Some(params) = params {
        // A typing session is its own undo step; the ruby command is the next one.
        end_typing(app);
        app.run("type.ruby", params).ok();
        // An option edit changes no reading and no range, so the fields need no reload: the values
        // they show are the ruby's now, and a reading typed but not applied yet stays in its field.
        if buttons.option.is_some() && !buttons.apply && !buttons.remove_fired {
            let (uid, reverts) = app.session.active().map_or((0, 0), |st| (st.uid, st.reverts));
            let first = app.session.active().and_then(|st| st.doc.node(id)).and_then(|n| match &n.kind {
                NodeKind::Text(t) => ruby_in(t, a, b).cloned(),
                _ => None,
            });
            f.synced = ruby_sync_key(uid, reverts, id, a, b, first.as_ref());
        }
    }
    set_pstate(ui.ctx(), "ruby-fields", f);
}

#[cfg(test)]
mod tests;
