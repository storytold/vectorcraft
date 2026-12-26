//! History panel: the document's states; click one to go back (or forward) to it. A state can
//! carry a bookmark (`history.addBookmark`, the panel menu's and a row menu's Add Bookmark): its
//! row shows the bookmark's name, its note and a picture of the document at that state, and the
//! panel menu's Show Bookmarks Only lists only those rows. Edit Bookmark… shows the bookmark's name
//! and note under the list (`history.editBookmark`), and Remove Bookmark removes it
//! (`history.removeBookmark`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use craft::behavior::{IconId, Selection, SelectionChange, keyed};
use craft::keymap::CommandRef;
use craft::ui::buttons::Button;
use craft::ui::contract::{
    Bind, CollectionEvent, FieldLayout, Props as _, ScrollAnchor, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing,
};
use craft::ui::display::Divider;
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow, RowInk, ThumbSize};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::patterns::panels::{HistoryKey, HistoryRow};
use craft::ui::primitives::{LoadedPicture, Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::text::TextField;
use craft_geom::Rect as DRect;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::{Bookmark, DocState, EngineError, cmd::bookmarks};
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};

use crate::VectorcraftApp;

/// The History panel's session state, which is not saved: the panel menu's Show Bookmarks Only
/// and the bookmark whose name and note show under the list.
#[derive(Clone, Debug, Default)]
pub struct HistoryUi {
    /// Show Bookmarks Only: the list holds only the states that have a bookmark.
    pub bookmarks_only: bool,
    /// The bookmark whose fields show under the list.
    pub editing: Option<EditedBookmark>,
    /// The editor's rejected field text, and the bookmark it is for.
    rejected: Option<(EditedBookmark, BookmarkEdits)>,
}

/// A bookmark whose name and note the panel edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EditedBookmark {
    /// The document (its uid).
    document: u64,
    /// The document's [`DocState::reverts`]: File → Revert starts a new history, whose bookmark
    /// ids start over.
    reverts: u64,
    /// The bookmark's id.
    id: u64,
}

impl EditedBookmark {
    fn new(st: &DocState, id: u64) -> Self {
        Self { document: st.uid, reverts: st.reverts, id }
    }
}

/// The bookmark being edited, with its name and note.
#[derive(Clone, Debug, PartialEq)]
struct Mark {
    target: EditedBookmark,
    name: String,
    note: String,
}

#[derive(Clone, Debug, Default)]
struct BookmarkEdits {
    name: Option<String>,
    note: Option<String>,
}

/// Undo (negative) / redo (positive) steps to reach row `target` when `current` is the current
/// row (row 0 = the document as opened).
pub fn steps_to(current: usize, target: usize) -> i64 {
    target as i64 - current as i64
}

/// A step's name in `lang`: its plain row, else the row of the same name with an ellipsis (a menu
/// item's, such as an effect's) without the ellipsis; `None` when the catalog has neither.
pub fn step_name(lang: crate::i18n::Lang, label: &str) -> Option<String> {
    use crate::i18n::{has, tr};
    if has(lang, label) {
        return Some(tr(lang, label).to_string());
    }
    let dotted = format!("{label}…");
    has(lang, &dotted).then(|| tr(lang, &dotted).trim_end_matches('…').to_string())
}

/// A step's name in `lang`. A name made from a template (`Apply {name}`,
/// [`vectorcraft_engine::HistoryEntry::named`]) takes the template's plain row with the name in its
/// placeholder. A name VectorCraft gives is shown in `lang`, and any other name is shown as the
/// document holds it. It returns `None` when the catalog has no row for the template. A step that
/// applied or edited a built-in effect ([`vectorcraft_engine::HistoryEntry::effect`]) takes the
/// effect's name as the Effect menu shows it ([`crate::i18n::effect_name`]), `None` when the
/// catalog has no row for it. Any other step takes [`step_name`] of its label, with the objects it
/// acted on ([`subject_name`]), `None` when the catalog has no row for the step or its template.
pub fn entry_name(lang: crate::i18n::Lang, h: &vectorcraft_engine::HistoryEntry) -> Option<String> {
    use crate::i18n::{effect_name, fmt, has, has_effect_name, label_or_name, tr};
    if let Some(effect) = h.effect() {
        return has_effect_name(lang, effect).then(|| effect_name(lang, effect)).flatten();
    }
    match h.named() {
        Some(n) => has(lang, n.template).then(|| fmt(tr(lang, n.template), &[("name", label_or_name(lang, &n.name, n.built_in))])),
        None => {
            let step = step_name(lang, &h.label)?;
            match h.subject() {
                Some(s) => subject_name(lang, &step, s),
                None => Some(step),
            }
        }
    }
}

/// The templates of a step name that says what the step acted on ([`subject_name`]): one object
/// by its kind, one by its own name, and the plural forms for a count.
const SUBJECT_KIND: &str = "{step} {kind}";
const SUBJECT_NAME: &str = "{step} “{name}”";
const SUBJECT_ONE: &str = "{step} {n} Object";
const SUBJECT_MANY: &str = "{step} {n} Objects";

/// The plain-row templates of [`subject_name`], for the translators' dump and report.
#[cfg(test)]
pub(crate) const SUBJECT_TEMPLATES: [&str; 2] = [SUBJECT_KIND, SUBJECT_NAME];
/// The `@plural` row of [`subject_name`]'s count template: its one and other forms.
pub(crate) const SUBJECT_PLURAL: (&str, &str) = (SUBJECT_ONE, SUBJECT_MANY);

/// Step `step`, already in `lang`, with the objects `subject` it acted on, as the template's row
/// in `lang` writes it; `None` when `lang` has no row for the template.
fn subject_name(lang: crate::i18n::Lang, step: &str, subject: &vectorcraft_engine::StepSubject) -> Option<String> {
    use crate::i18n::{fmt, has, tr, tr_ctx_row, trn};
    use vectorcraft_engine::StepSubject;
    let filled = match subject {
        StepSubject::One { name, built_in: true } => {
            has(lang, SUBJECT_KIND).then(|| fmt(tr(lang, SUBJECT_KIND), &[("step", step), ("kind", tr(lang, name))]))?
        }
        StepSubject::One { name, built_in: false } => {
            has(lang, SUBJECT_NAME).then(|| fmt(tr(lang, SUBJECT_NAME), &[("step", step), ("name", name)]))?
        }
        StepSubject::Many(n) => {
            tr_ctx_row(lang, "@plural", &format!("{}|{}", SUBJECT_PLURAL.0, SUBJECT_PLURAL.1))?;
            fmt(&trn(lang, *n as u64, SUBJECT_ONE, SUBJECT_MANY), &[("step", step)])
        }
    };
    Some(filled)
}

/// A step's name as the panel lists it: in the UI language, else the English name it was recorded
/// with ([`vectorcraft_engine::HistoryEntry::described`]). Edit › Undo and Redo name the step the
/// same way.
pub(crate) fn shown(h: &vectorcraft_engine::HistoryEntry) -> String {
    entry_name(crate::i18n::current(), h).unwrap_or_else(|| h.described())
}

/// The names of the rows, top to bottom: the document as opened, each step to undo, then each step
/// to redo with the next one first. Empty with no document.
fn names(app: &VectorcraftApp) -> Vec<String> {
    let Some(st) = app.session.active() else { return Vec::new() };
    row_steps(st).map(row_name).collect()
}

/// The opening state and each history step, in list order, without formatting any labels yet.
fn row_steps(st: &DocState) -> impl Iterator<Item = Option<&vectorcraft_engine::HistoryEntry>> {
    std::iter::once(None).chain(st.history.undo.iter().map(Some)).chain(st.history.redo.iter().rev().map(Some))
}

fn row_name(step: Option<&vectorcraft_engine::HistoryEntry>) -> String {
    step.map_or_else(|| tl!("Open").to_string(), shown)
}

/// The rows of the list: row `i` is state `i`, and the rows after the last undo step are redo
/// states. A bookmarked state's row carries its bookmark for drawing. With Show
/// Bookmarks Only, only the bookmarked rows are listed.
fn rows(app: &VectorcraftApp) -> Vec<(HistoryRow, Option<&Bookmark>)> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let history = &st.history;
    let now = st.history_document();
    let undone = history.undo.len();
    let only = app.ui.history_ui.bookmarks_only;
    let mut bookmarks = HashMap::with_capacity(history.bookmarks().len());
    for bookmark in history.bookmarks() {
        if let Some(state) = bookmark.state() {
            bookmarks.entry(Arc::as_ptr(&state)).or_insert(bookmark);
        }
    }
    row_steps(st)
        .enumerate()
        .filter_map(|(i, step)| {
            let mark = history.state(now, i).and_then(|state| bookmarks.get(&Arc::as_ptr(state))).copied();
            if only && mark.is_none() {
                return None;
            }
            let icon = IconId::new(match (mark, i) {
                (Some(_), _) => "bookmark",
                (None, 0) => "new_file",
                (None, _) => "history",
            });
            Some((HistoryRow::state(i as u64, row_name(step)).icon(icon).redo(i > undone), mark))
        })
        .collect()
}

/// The picture of a bookmarked state: the document (its uid) and the bookmark's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct BookmarkThumb {
    uid: u64,
    id: u64,
}

/// The pictures of one document's bookmarked states, drawn from the states the bookmarks mark.
struct BookmarkThumbs {
    /// Each bookmark's id and state, in increasing ID (creation) order.
    states: Vec<(u64, Weak<Document>)>,
    /// The stroke trimming cache key, whose low bit is the render setting.
    trim: u64,
    /// The text layout cache key for the fonts and hyphenation settings.
    layout_inputs: u64,
}

impl BookmarkThumbs {
    /// The pictures of the bookmarks of `history`.
    fn of(history: &vectorcraft_engine::History) -> Self {
        Self::with_layout_inputs(history, vectorcraft_text::layout_inputs())
    }

    fn with_layout_inputs(history: &vectorcraft_engine::History, layout_inputs: u64) -> Self {
        let states = history.bookmarks().iter().filter_map(|b| b.state().map(|d| (b.id, Arc::downgrade(&d)))).collect();
        Self { states, trim: trim_key(), layout_inputs }
    }

    fn state(&self, key: &BookmarkThumb) -> Option<&Weak<Document>> {
        self.states.binary_search_by_key(&key.id, |(id, _)| *id).ok().map(|at| &self.states[at].1)
    }
}

impl ThumbSource<BookmarkThumb> for BookmarkThumbs {
    /// The `Weak` keeps the state's identity allocation while the picture is stored.
    fn revision_guard(&self, key: &BookmarkThumb, _request: &ThumbRequest) -> Option<Arc<dyn std::any::Any + Send + Sync>> {
        self.state(key).map(|state| Arc::new(state.clone()) as Arc<dyn std::any::Any + Send + Sync>)
    }

    /// The state's identity (a bookmark that follows its state to a new document draws again), the
    /// state's color settings, stroke trimming and the text layout inputs.
    fn revision(&self, key: &BookmarkThumb, _request: &ThumbRequest) -> Revision {
        let state = self.state(key);
        let at = state.map_or(0, |state| state.as_ptr() as usize);
        let colors = state.and_then(Weak::upgrade).map(|doc| vectorcraft_render::color_settings_key(&state_colors(&doc)));
        Revision::of(&(at, colors, self.trim, self.layout_inputs))
    }

    fn render(&self, key: &BookmarkThumb, request: &ThumbRequest) -> ThumbRender {
        let Some(doc) = self.state(key).and_then(Weak::upgrade) else { return ThumbRender::Blank };
        let (side, cms) = (request.side, state_colors(&doc));
        let trim = self.trim & 1 != 0;
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(craft::ui::primitives::LoadFailure::Message("cancelled".to_owned()));
            }
            let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
            let picture = vectorcraft_color::cms::with_active(cms, || with_trim_inner_lobes(trim, || render_state(&doc, side)));
            Ok(LoadedPicture::Image(crate::canvas::color_image_owned(picture)))
        }))
    }
}

/// The color settings a bookmarked state is drawn with: the profiles that state assigns.
fn state_colors(doc: &Document) -> Arc<vectorcraft_color::cms::Cms> {
    vectorcraft_color::cms::for_document(doc.color_profiles.rgb.as_deref(), doc.color_profiles.cmyk.as_deref())
}

/// The part of `doc` a bookmark's picture shows: its artboards, or where it has none, the art
/// without the template layers the picture leaves out.
fn picture_region(doc: &Document) -> DRect {
    let artboards = doc.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b));
    artboards.or_else(|| doc.art_bounds_without_template_layers()).unwrap_or(DRect::new(0.0, 0.0, 612.0, 792.0))
}

/// The picture of `doc` with its longest side `side` pixels: the artboards and the art inside
/// them, as exported (template layers and guides left out).
fn render_state(doc: &Document, side: u32) -> vectorcraft_render::Rendered<Vec<u32>> {
    thread_local! {
        static RENDERER: std::cell::RefCell<vectorcraft_render::Renderer> = std::cell::RefCell::new(vectorcraft_render::Renderer::new());
    }
    let region = picture_region(doc);
    let scale = f64::from(side) / region.width().max(region.height()).max(f64::EPSILON);
    let options = vectorcraft_render::RenderOptions { skip_templates: true, image_mips: true, trim: true, ..Default::default() };
    let doc = doc.without_template_sublayers();
    RENDERER.with(|r| r.borrow_mut().render_region_with_words(&doc, region, scale, &options))
}

/// The name of the store of the [`bookmark_thumbnails`].
const BOOKMARK_THUMBS: &str = "vc-history-bookmarks";

/// The store of the bookmarks' pictures, for every document: each is at most
/// [`vectorcraft_engine::BOOKMARK_THUMBNAIL_SIDE`] pixels on its longest side, the size the
/// history's memory budget counts for it.
fn bookmark_thumbnails(ctx: &egui::Context) -> Thumbnails<BookmarkThumb> {
    Thumbnails::in_context(ctx, BOOKMARK_THUMBS, ThumbnailOptions::new().max_side(vectorcraft_engine::BOOKMARK_THUMBNAIL_SIDE))
}

/// Keeps thumbnails for bookmarks that still exist in open documents.
pub(crate) fn retain_bookmark_thumbnails(ctx: &egui::Context, docs: &[DocState]) {
    let live: HashSet<_> = docs.iter().flat_map(|st| st.history.bookmarks().iter().map(move |b| BookmarkThumb { uid: st.uid, id: b.id })).collect();
    bookmark_thumbnails(ctx).retain(ctx, |k| live.contains(k));
}

#[derive(Clone)]
struct ContextState {
    document: u64,
    snapshot: Arc<vectorcraft_doc::Document>,
    bookmark_snapshot: Arc<Document>,
}

/// What a row menu asked of the bookmarks.
enum BookmarkAct {
    /// Add a bookmark on the state.
    Add(Arc<Document>),
    /// Show the bookmark's name and note under the list.
    Edit(EditedBookmark),
    /// Remove the bookmark.
    Remove(u64),
}

/// The shared collection supplies row focus, keyboard context requests, scrolling and menu
/// dismissal. The app retains the chosen document snapshot and dispatches its history commands.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let state_id = ui.scope_id().with("history-context-state");
    let document = app.session.active().map(|st| st.uid);
    let mut context = ui.ctx().data(|d| d.get_temp::<ContextState>(state_id));
    if context.as_ref().is_some_and(|state| document != Some(state.document)) {
        craft::ui::runtime::overlay::close_popups(ui.ctx());
        context = None;
    }
    retain_bookmark_thumbnails(ui.ctx(), app.session.documents());
    let Some(st) = app.session.active() else {
        ui.ctx().data_mut(|d| d.remove::<ContextState>(state_id));
        super::empty_state(ui, "history", tl!("No document"), tl!("Open a document to see its history."));
        return;
    };
    let thumbs = bookmark_thumbnails(ui.ctx());
    let pictures = BookmarkThumbs::of(&st.history);
    let pictures = crate::ink_retry::InkRetry::new(ui.ctx(), BOOKMARK_THUMBS, &pictures);
    let document = st.uid;
    let current = st.history.undo.len();
    // The bookmark whose fields show under the list, while it is still the active document's.
    let target_of = |id| EditedBookmark::new(st, id);
    let editing = app.ui.history_ui.editing.filter(|edited| *edited == target_of(edited.id)).and_then(|EditedBookmark { id, .. }| {
        let b = st.history.bookmark(id).filter(|b| st.history.bookmark_row(st.history_document(), b).is_some())?;
        Some(Mark { target: target_of(id), name: b.name.clone(), note: b.note.clone() })
    });
    if editing.is_none() {
        app.ui.history_ui.editing = None;
    }
    let mut rejected = app
        .ui
        .history_ui
        .rejected
        .take()
        .filter(|(target, _)| Some(*target) == app.ui.history_ui.editing)
        .map(|(_, edits)| edits)
        .unwrap_or_default();
    let rows = rows(app);
    let mut selected = Selection::single(HistoryKey::State(current as u64));
    let mut new_document = false;
    let mut target = None;
    let mut action = None;
    let mut bookmark_act = None;
    let mut edits = BookmarkEdits::default();
    let mut close_editor = false;
    Stack::new()
        .fill()
        .footer(|ui, _| {
            if let Some(mark) = &editing {
                let (changes, done) = editor(ui, mark, &rejected, app.session.can_change_bookmarks());
                if !ui.is_sizing_pass() {
                    edits = changes;
                    close_editor |= done;
                }
                Divider::horizontal().show(ui);
            }
            let action = FooterAction::new(IconId::new("new_file"), tl!("Create New Document from Current State"))
                .enabled(crate::menus::enabled(app, "edit.newDocumentFromState"));
            let out = FooterBar::actions([action]).show_footer(ui);
            if !ui.is_sizing_pass() {
                new_document |= out.picked.is_some();
            }
        })
        .show(ui, |ui, _| {
            let list = List::<HistoryKey>::new(tl!("History"))
                .id(ui.scope_id().with(("history-rows", document)))
                .select(SelectMode::Single)
                .arrows_select(false)
                .selection(Bind::bound(&mut selected))
                .row_menu()
                .sizing(Sizing::Fill)
                .scroll_anchor(ScrollAnchor::End);
            let (thumbs, pictures) = (&thumbs, &pictures);
            let out = list.show_items(ui, &keyed(&rows, |(row, _): &(HistoryRow, Option<&Bookmark>)| row.key), &mut |_, icx| {
                let (row, mark) = &rows[icx.at];
                let label = mark.map_or_else(|| row.label.clone(), |mark| mark.name.clone().into());
                let mut item = ListRow::new(label).cells(icx.cells()).state(icx.row.clone());
                if let Some(icon) = row.icon.clone() {
                    item = item.icon(icon.into());
                }
                if row.redo {
                    item = item.ink(RowInk::Dimmed);
                }
                if let Some(mark) = mark {
                    if !mark.note.is_empty() {
                        item = item.detail(mark.note.clone());
                    }
                    let key = BookmarkThumb { uid: document, id: mark.id };
                    item = item.thumb(ThumbSize::Small, move |cx, rect| {
                        thumbs.paint_cell(cx, rect, pictures, &key, None);
                    });
                }
                item
            });
            let requested = out.events.iter().find_map(|event| match event {
                CollectionEvent::ContextMenu(request) => Some(request.key),
                _ => None,
            });
            if let Some(HistoryKey::State(row)) = requested {
                let row = row as usize;
                context = st.history.state(&st.doc, row).map(|snapshot| {
                    let bookmark_snapshot = if row == current { st.history_document() } else { snapshot };
                    ContextState { document, snapshot: snapshot.clone(), bookmark_snapshot: bookmark_snapshot.clone() }
                });
            } else {
                for event in &out.events {
                    if let CollectionEvent::Activate(HistoryKey::State(row)) = event {
                        target = app.session.active().and_then(|st| st.history.state(&st.doc, *row as usize)).cloned();
                    }
                    if let CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } = event
                        && let Some(HistoryKey::State(row)) = keys.last()
                        && *row as usize != current
                    {
                        target = app.session.active().and_then(|st| st.history.state(&st.doc, *row as usize)).cloned();
                    }
                }
            }
            if let Some(state) = context.as_ref() {
                let snapshot = state.snapshot.clone();
                let can_step = app.session.active().is_some_and(|st| !Arc::ptr_eq(&snapshot, &st.doc));
                let (can_add_bookmark, can_change_bookmarks) = (can_add_bookmark(app), app.session.can_change_bookmarks());
                let marked = st.history.bookmarks().iter().find(|b| b.marks(&state.bookmark_snapshot)).map(|b| b.id);
                let shown = Menu::context(tl!("History"), &out.response).show(ui, |ui, _| {
                    if MenuItem::new(tl!("New Document from State")).enabled(crate::menus::enabled(app, "edit.newDocumentFromState")).show(ui).ran {
                        action = Some(("edit.newDocumentFromState", snapshot.clone()));
                    }
                    if MenuItem::new(tl!("Step to This State")).enabled(can_step).show(ui).ran {
                        target = Some(snapshot.clone());
                    }
                    Divider::horizontal().show(ui);
                    if MenuItem::new(tl!("Add Bookmark")).enabled(can_add_bookmark && marked.is_none()).show(ui).ran {
                        bookmark_act = Some(BookmarkAct::Add(state.bookmark_snapshot.clone()));
                    }
                    if let Some(id) = marked {
                        if MenuItem::new(tl!("Edit Bookmark…")).enabled(can_change_bookmarks).show(ui).ran {
                            bookmark_act = Some(BookmarkAct::Edit(target_of(id)));
                        }
                        if MenuItem::new(tl!("Remove Bookmark")).show(ui).ran {
                            bookmark_act = Some(BookmarkAct::Remove(id));
                        }
                    }
                    Divider::horizontal().show(ui);
                    if MenuItem::new(tl!("Clear History")).enabled(crate::menus::enabled(app, "edit.clearHistory")).show(ui).ran {
                        action = Some(("edit.clearHistory", snapshot.clone()));
                    }
                });
                if shown.output.closed.is_some() || action.is_some() || target.is_some() || bookmark_act.is_some() {
                    context = None;
                }
            }
        });
    ui.ctx().data_mut(|d| {
        if let Some(state) = context {
            d.insert_temp(state_id, state);
        } else {
            d.remove::<ContextState>(state_id);
        }
    });
    if let Some((command, snapshot)) = action {
        if command == "edit.newDocumentFromState" {
            match resolve_state(app, snapshot, false) {
                Ok(row) => crate::menus::invoke(app, command, json!({ "index": row })),
                Err(e) => app.status(e),
            }
        } else {
            crate::menus::invoke(app, command, json!({}));
        }
    }
    if let Some(mark) = editing {
        // Focus can leave a field before Done fires. Retry any rejected text the user has not replaced.
        for (field, change, rejected) in [("name", edits.name, &mut rejected.name), ("note", edits.note, &mut rejected.note)] {
            let change = if close_editor { change.or_else(|| rejected.take()) } else { change };
            if let Some(text) = change {
                *rejected = match app.run("history.editBookmark", json!({ "id": mark.target.id, (field): &text })) {
                    Ok(_) => None,
                    Err(e) => {
                        app.status(e);
                        Some(text)
                    }
                };
            }
        }
        if rejected.name.is_some() || rejected.note.is_some() {
            app.ui.history_ui.rejected = Some((mark.target, rejected));
        } else if close_editor {
            app.ui.history_ui.editing = None;
        }
    }
    match bookmark_act {
        Some(BookmarkAct::Add(state)) => {
            if let Err(e) = add_bookmark(app, Some(state)) {
                app.status(e);
            }
        }
        Some(BookmarkAct::Edit(edited)) => app.ui.history_ui.editing = Some(edited),
        Some(BookmarkAct::Remove(id)) => {
            if let Err(e) = app.run("history.removeBookmark", json!({ "id": id })) {
                app.status(e);
            }
        }
        None => {}
    }
    if let Some(target) = target {
        step_to_state(app, target);
    }
    if new_document {
        crate::menus::invoke(app, "edit.newDocumentFromState", json!({}));
    }
}

/// The fields of the bookmark `mark` under the list: its name and its note, each sent with
/// `history.editBookmark` when its edit commits; both fields take input only when `enabled`.
/// Returns the edits to send and whether Done was pressed.
fn editor(ui: &mut Ui, mark: &Mark, rejected: &BookmarkEdits, enabled: bool) -> (BookmarkEdits, bool) {
    let mut edits = BookmarkEdits::default();
    let target = mark.target;
    let name = super::attributes::side_name(tl!("Name:"));
    Field::new(name.clone()).show(ui, |ui, _| {
        let edit = TextField::new(name.clone(), Bind::given(rejected.name.as_ref().unwrap_or(&mark.name).clone()))
            .enabled(enabled)
            .edit_target(target)
            .show(ui);
        edits.name = edit.events.committed().cloned();
    });
    let note = super::attributes::side_name(tl!("Note:"));
    Field::new(note.clone()).layout(FieldLayout::Above).show(ui, |ui, _| {
        let text = rejected.note.as_ref().unwrap_or(&mark.note).clone();
        let edit = TextField::new(note.clone(), Bind::given(text)).lines(3).enabled(enabled).edit_target(target).show(ui);
        edits.note = edit.events.committed().cloned();
    });
    let done = Button::new(tl!("Done")).show(ui).clicks > 0;
    (edits, done)
}

/// Adds a bookmark on `state`, else on the current state, named after its row's step as the panel
/// lists it, and shows its fields under the list. Typing or a tool edit in progress is kept first.
fn add_bookmark(app: &mut VectorcraftApp, state: Option<Arc<Document>>) -> Result<Value, String> {
    if !app.session.can_change_bookmarks() {
        return Err(EngineError::BadParams { cmd: "history.addBookmark".into(), msg: bookmarks::CHANGE_BLOCKED.into() }.to_string());
    }
    let row = match state {
        Some(state) => {
            // Keeping an edit can clear the steps to redo: refuse before it does.
            let redo = app.session.active().is_some_and(|st| {
                (st.interaction.is_some() || app.session.tool_waiting()) && st.history.redo.iter().any(|e| Arc::ptr_eq(&e.doc, &state))
            });
            if redo {
                return Err(EDIT_IN_PROGRESS.to_owned());
            }
            settle_for_bookmark(app)?;
            state_row(app, &state)?
        }
        None => {
            settle_for_bookmark(app)?;
            app.session.doc().map_err(|e| e.to_string())?.history.undo.len()
        }
    };
    let labels = names(app);
    let name = labels.get(row).map(String::as_str).map(bookmarks::default_name);
    let added = app.run("history.addBookmark", json!({ "index": row, "name": name }))?;
    if let (Some(st), Some(id)) = (app.session.active(), added["id"].as_u64()) {
        app.ui.history_ui.editing = Some(EditedBookmark::new(st, id));
    }
    Ok(added)
}

/// The error of an Add Bookmark that an edit in progress blocks.
const EDIT_IN_PROGRESS: &str = "history.addBookmark: keep or cancel the edit in progress first";

/// Keeps typing or a tool edit in progress for Add Bookmark; any other edit in progress (a drag, a
/// dialog's preview) is an error.
fn settle_for_bookmark(app: &mut VectorcraftApp) -> Result<(), String> {
    settle(app, true)?;
    if app.session.in_interaction() { Err(EDIT_IN_PROGRESS.to_owned()) } else { Ok(()) }
}

/// Whether Add Bookmark can run: bookmarks can change, and an edit in progress is one that
/// [`settle_for_bookmark`] keeps.
fn can_add_bookmark(app: &VectorcraftApp) -> bool {
    app.session.can_change_bookmarks() && (!app.session.in_interaction() || app.session.typing_in_progress() || app.session.tool_waiting())
}

/// Settles a tool edit in progress and, with `keep_typing`, keeps typing in progress as a step.
fn settle(app: &mut VectorcraftApp, keep_typing: bool) -> Result<(), String> {
    let requests = app.session.finish_tool_edit().map_err(|e| e.to_string())?;
    crate::canvas::apply_requests(app, Ok(requests));
    if keep_typing {
        app.keep_typing()?;
    }
    Ok(())
}

/// Keep the clicked snapshot while pending edits settle: they can add or trim history rows.
fn resolve_state(app: &mut VectorcraftApp, target: Arc<Document>, keep_typing: bool) -> Result<usize, String> {
    settle(app, keep_typing)?;
    state_row(app, &target)
}

/// The row of `target` in the active document's history.
fn state_row(app: &VectorcraftApp, target: &Arc<Document>) -> Result<usize, String> {
    let st = app.session.doc().map_err(|e| e.to_string())?;
    st.history.state_row(&st.doc, target).ok_or_else(|| tl!("That history state is no longer available.").to_string())
}

fn step_to_state(app: &mut VectorcraftApp, target: Arc<vectorcraft_doc::Document>) {
    let row = match resolve_state(app, target, true) {
        Ok(row) => row,
        Err(e) => {
            app.status(e);
            return;
        }
    };
    let Some(st) = app.session.active() else { return };
    let steps = steps_to(st.history.undo.len(), row);
    let (cmd, n) = if steps < 0 { ("edit.undo", -steps) } else { ("edit.redo", steps) };
    for _ in 0..n {
        if let Err(e) = app.run(cmd, json!({})) {
            app.status(e);
            break;
        }
    }
}

/// Set History Limit…: Preferences at the page with History States.
fn limit_row() -> CommandRef {
    CommandRef::with_params("edit.preferences", json!({ "category": "Performance" }))
}

/// The panel menu's rows.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![
        PanelRow::Command(CommandRef::new("ui.history.stepBackward")),
        PanelRow::Command(CommandRef::new("ui.history.stepForward")),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::new("ui.history.addBookmark")),
        PanelRow::Command(CommandRef::new("ui.history.bookmarksOnly")),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::new("edit.clearHistory")),
        PanelRow::Command(limit_row()),
        PanelRow::Command(CommandRef::new("ui.history.options")),
    ]
}

/// The titles and enabled states of [`menu_rows`].
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let state = |title: &'static str, enabled: bool| CommandState::new().title(title).enabled(enabled);
    states.set(CommandRef::new("ui.history.stepBackward"), state(tl!("Step Backward"), crate::menus::enabled(app, "edit.undo")));
    states.set(CommandRef::new("ui.history.stepForward"), state(tl!("Step Forward"), crate::menus::enabled(app, "edit.redo")));
    // Typing in progress and a pending tool edit are kept first, and can make a new, unmarked state.
    let can_add = can_add_bookmark(app)
        && app.session.active().is_some_and(|st| {
            app.session.typing_in_progress()
                || app.session.tool_waiting()
                || st.history.bookmark_at(st.history_document(), st.history.undo.len()).is_none()
        });
    states.set(CommandRef::new("ui.history.addBookmark"), state(tl!("Add Bookmark"), can_add));
    states.set(
        CommandRef::new("ui.history.bookmarksOnly"),
        state(tl!("Show Bookmarks Only"), app.session.active().is_some()).checked(app.ui.history_ui.bookmarks_only),
    );
    states.set(CommandRef::new("edit.clearHistory"), state(tl!("Clear History"), crate::menus::enabled(app, "edit.clearHistory")));
    states.set(limit_row(), state(tl!("Set History Limit…"), true));
    states.set(CommandRef::new("ui.history.options"), state(tl!("History Options…"), false));
}

/// Runs the panel menu's own rows; `None` for an id that is not one of them. Add Bookmark marks the
/// current state and shows the bookmark's fields under the list. Show Bookmarks Only takes
/// `{on?: bool}` (default: the opposite of now) → `{on}`.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    match id {
        "ui.history.stepBackward" => Some(app.run("edit.undo", json!({}))),
        "ui.history.stepForward" => Some(app.run("edit.redo", json!({}))),
        "ui.history.addBookmark" => Some(add_bookmark(app, None)),
        "ui.history.bookmarksOnly" => Some(set_bookmarks_only(app, params)),
        "ui.history.options" => Some(Err("History Options… is not available".into())),
        _ => None,
    }
}

/// Show Bookmarks Only: `on` when given, else the opposite of now; anything but true or false for
/// `on`, or params that are not an object, is an error and changes nothing.
fn set_bookmarks_only(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    if !params.is_null() && !params.is_object() {
        return Err("params must be an object or null".into());
    }
    let on = match params.get("on") {
        None => !app.ui.history_ui.bookmarks_only,
        Some(v) => v.as_bool().ok_or("`on` must be true or false")?,
    };
    app.ui.history_ui.bookmarks_only = on;
    Ok(json!({ "on": on }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::LangExt;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    /// English and two translated interface languages, one of them with another script.
    fn some_languages() -> [crate::i18n::Lang; 3] {
        [
            crate::i18n::Lang::EN,
            crate::i18n::Lang::from_code("de").expect("de registered"),
            crate::i18n::Lang::from_code("ja").expect("ja registered"),
        ]
    }

    /// A step named after a style lists the template's translation with the style's name in it as
    /// the document holds it, also when the name looks like a template, like a step with a row of
    /// its own (`Apply Brush`) or like another template's name; the Normal style's name is
    /// translated as the Character Styles panel shows it. Undone steps keep their names.
    #[test]
    fn steps_named_after_a_style_list_the_template_around_the_name() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut run = |id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
        run("file.new", json!({"width": 200, "height": 150}));
        let rect = run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
        run("graphicStyle.new", json!({"name": "S", "id": rect}));
        run("graphicStyle.redefine", json!({"name": "S", "id": rect}));
        let text = run("text.create", json!({"x": 10, "y": 100, "text": "Hello"}))["id"].clone();
        for name in ["Body", "{name}", "Apply", "Brush", "Graphic Style “X”"] {
            run("charStyle.new", json!({"name": name}));
        }
        for name in ["Body", "{name}", "Apply", "Brush", "[Normal Character Style]"] {
            run("charStyle.apply", json!({"name": name, "id": text}));
        }
        run("charStyle.setAttrs", json!({"name": "Graphic Style “X”", "attrs": {"size": 30.0}}));
        let ja = crate::i18n::Lang::from_code("ja").expect("ja registered");
        crate::i18n::set_current(ja);
        let rows = names(&app);
        let step = |template: &str, name: &str| crate::i18n::fmt(crate::i18n::tr(ja, template), &[("name", name)]);
        let apply = |name: &str| step("Apply {name}", name);
        let want = [
            step("Redefine Graphic Style “{name}”", "S"),
            apply("Body"),
            apply("{name}"),
            apply("Apply"),
            apply("Brush"),
            apply(crate::i18n::tr(ja, "[Normal Character Style]")),
            step("Redefine {name}", "Graphic Style “X”"),
        ];
        assert!(rows.contains(&want[0]), "{rows:#?}");
        assert_eq!(rows[rows.len() - 6..], want[1..], "{rows:#?}");
        app.session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(names(&app).last(), Some(&want[6]), "an undone step");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(names(&app)[rows.len() - 6..rows.len() - 4], ["Apply Body", "Apply {name}"]);
    }

    /// A step that applies no effect, named like a menu item (Object › Path › Clean Up…), takes its
    /// plain row, else the menu item's row without the ellipsis; a name with no row has none.
    #[test]
    fn plain_steps_read_the_menu_row_and_unknown_steps_have_no_name() {
        for lang in some_languages() {
            let menu_row = crate::i18n::has(lang, "Clean Up…").then(|| crate::i18n::tr(lang, "Clean Up…").trim_end_matches('…').to_string());
            let plain_row = crate::i18n::has(lang, "Clean Up").then(|| crate::i18n::tr(lang, "Clean Up").to_string());
            assert_eq!(step_name(lang, "Clean Up"), plain_row.or(menu_row), "{}", lang.code());
        }
        let ja = crate::i18n::Lang::from_code("ja").expect("ja registered");
        assert_eq!(step_name(ja, "No Such Step"), None);
    }

    /// Every built-in effect has one name in each language checked: History (and Edit › Undo and Redo)
    /// names the step that applied it, and the Appearance panel its row, with the text of its
    /// Effect menu item without the ellipsis, which is the effect's `@id` row or the row of its
    /// menu label with the ellipsis.
    #[test]
    fn effects_have_the_same_name_in_history_appearance_and_the_effect_menu() {
        let mut app = app_with_two_rectangles();
        // The step each effect that applies to a rectangle with its defaults records.
        let mut steps = Vec::new();
        for e in vectorcraft_effects::effect_catalog() {
            if app.session.execute("effect.apply", &json!({ "effect": e.id })).is_ok() {
                let h = app.session.active().unwrap().history.undo.last().cloned().unwrap();
                assert_eq!(h.effect(), Some(e.id), "{} names its step after the effect", e.id);
                steps.push((e, h));
                app.session.execute("edit.undo", &json!({})).unwrap();
            }
        }
        assert!(steps.len() * 2 > vectorcraft_effects::effect_catalog().len(), "only {} effects applied", steps.len());
        let mut differ = Vec::new();
        for lang in some_languages() {
            crate::i18n::set_current(lang);
            for (e, h) in &steps {
                let cmd = if e.defaults.as_object().is_some_and(|o| o.is_empty()) { "effect.apply" } else { "effect.dialog" };
                let item = crate::menus::shown_label(&app, cmd, &json!({ "effect": e.id }), e.label);
                let menu = item.trim_end_matches('…');
                let row = crate::i18n::tr_id(lang, e.id, e.label).trim_end_matches('…').to_string();
                let step = shown(h);
                let shown_row = super::super::appearance::shown_effect_label(e.id);
                if menu != row || step != menu || shown_row != menu {
                    differ.push(format!("{} {}: catalog {row:?}, menu {menu:?}, History {step:?}, Appearance {shown_row:?}", lang.code(), e.id));
                }
            }
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert!(differ.is_empty(), "{differ:#?}");
    }

    /// A step another command names like an effect (Object › Transform's `Transform`, the name of
    /// Distort & Transform › Transform) keeps its own name in each language checked.
    #[test]
    fn a_step_named_like_an_effect_keeps_its_own_name() {
        let mut app = app_with_two_rectangles();
        app.session.execute("object.transform", &json!({ "matrix": [1, 0, 0, 1, 5, 0] })).unwrap();
        let h = app.session.active().unwrap().history.undo.last().cloned().unwrap();
        assert_eq!((h.label.as_str(), h.effect()), ("Transform", None));
        // The step also names the rectangle it transformed; a language without a row for that
        // template shows the English name.
        assert_eq!(h.described(), "Transform Rectangle");
        for lang in some_languages() {
            if let Some(name) = entry_name(lang, &h) {
                let own = step_name(lang, "Transform").unwrap_or_default();
                assert!(!own.is_empty() && name.contains(&own), "{}: {name:?} names the step {own:?}", lang.code());
            }
        }
    }

    /// The Feather dialog's preview, kept with OK, records a step that History and Edit › Undo and
    /// Redo name as the Effect menu names Feather, in French as in English.
    #[test]
    fn an_effect_kept_from_its_dialog_preview_is_named_after_the_effect() {
        let fr = crate::i18n::Lang::from_code("fr").expect("fr registered");
        let mut app = crate::testing::windowed(app_with_two_rectangles());
        crate::i18n::set_current(fr);
        let item = crate::menus::shown_label(&app, "effect.dialog", &json!({ "effect": "stylize.feather" }), "Feather…");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let menu = item.trim_end_matches('…').to_string();
        let ctx = app.ui_ctx.clone().expect("a window");
        app.run("effect.dialog", json!({ "effect": "stylize.feather", "item": null })).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the dialog previews");
        let id = app.effect_dialogs.effect.as_ref().expect("the Feather dialog is open").id;
        app.dialogs().expect("a window").with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.effect_dialogs.effect.is_none(), "OK closed the dialog");
        let h = app.session.active().unwrap().history.undo.last().cloned().unwrap();
        assert_eq!(h.effect(), Some("stylize.feather"));
        app.session.execute("edit.undo", &json!({})).unwrap();
        let undone = app.session.active().unwrap().history.redo.last().cloned().unwrap();
        crate::i18n::set_current(fr);
        let names = (shown(&h), shown(&undone));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(names, (menu.clone(), menu), "the step, and the step undone");
    }

    /// History and Edit › Undo name a move or paint by the objects it acted on: in English
    /// as the engine recorded it; in a language with rows for the templates, the step, the kind and
    /// the count in that language with the object's own name as it is; in a language without them,
    /// in English, as a step named from a template without a row is.
    #[test]
    fn steps_name_the_objects_they_acted_on() {
        let mut app = app_with_two_rectangles();
        let mut run = |id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
        run("select.all", json!({}));
        let first = app.session.active().unwrap().selection.objects.first().copied().expect("two rectangles");
        let mut run = |id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
        run("object.move", json!({"dx": 4, "dy": 0}));
        run("select.set", json!({"ids": [first.0]}));
        run("object.nudge", json!({"dx": 1, "dy": 0}));
        run("layer.setProps", json!({"ids": [first.0], "name": "Logo"}));
        run("paint.setFill", json!({"color": "#ff0000"}));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let rows = names(&app);
        let undo = &app.session.active().unwrap().history.undo;
        let n = undo.len();
        assert_eq!([&rows[n - 3], &rows[n - 2], &rows[n]], ["Move 2 Objects", "Move Rectangle", "Fill Color “Logo”"], "{rows:#?}");
        assert_eq!(crate::menus::display_label(&app, "edit.undo", "Undo"), "Undo Fill Color “Logo”");
        let step = |i: usize| &undo[n - 4 + i];
        let pseudo = crate::i18n::Lang::PSEUDO;
        let tr = |s: &str| crate::i18n::tr(pseudo, s).to_string();
        let many = entry_name(pseudo, step(0)).expect("a pseudo row");
        assert!(many.contains(&tr("Move")) && many.contains('2') && many != "Move 2 Objects", "{many}");
        let kind = entry_name(pseudo, step(1)).expect("a pseudo row");
        assert!(kind.contains(&tr("Move")) && kind.contains(&tr("Rectangle")) && kind != "Move Rectangle", "{kind}");
        let named = entry_name(pseudo, step(3)).expect("a pseudo row");
        assert!(named.contains(&tr("Fill Color")) && named.contains("Logo") && !named.contains(&tr("Logo")), "{named}");
        let ja = crate::i18n::Lang::from_code("ja").expect("ja registered");
        let move_ja = step_name(ja, "Move").expect("ja names the step");
        let expected = crate::i18n::has(ja, SUBJECT_KIND).then(|| {
            let kind = crate::i18n::tr(ja, "Rectangle");
            crate::i18n::fmt(crate::i18n::tr(ja, SUBJECT_KIND), &[("step", &move_ja), ("kind", kind)])
        });
        assert_eq!(entry_name(ja, step(1)), expected);
        crate::i18n::set_current(ja);
        let shown_ja = shown(step(1));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(shown_ja, expected.as_deref().unwrap_or("Move Rectangle"));
    }

    fn app_with_two_rectangles() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
        for x in [10, 60] {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
        }
        app
    }

    /// Returns the number of steps to undo and to redo.
    fn depth(app: &VectorcraftApp) -> (usize, usize) {
        let h = &app.session.active().unwrap().history;
        (h.undo.len(), h.redo.len())
    }

    /// Whether the menu has Step Backward, Step Forward and Clear History enabled.
    fn enabled(app: &VectorcraftApp) -> (bool, bool, bool) {
        let mut states = CommandStates::default();
        menu_states(app, &mut states);
        let on = |id: &str| states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled);
        (on("ui.history.stepBackward"), on("ui.history.stepForward"), on("edit.clearHistory"))
    }

    /// The menu's step rows are enabled exactly when there is a step to undo or redo and move one
    /// state; Clear History empties both stacks and leaves the document as it is; a run of a
    /// disabled row changes nothing.
    #[test]
    fn the_history_rows_step_one_state_and_clear_without_touching_the_document() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert_eq!(enabled(&app), (false, false, false), "no document");
        assert!(run(&mut app, "ui.history.stepBackward", &json!({})).is_some_and(|r| r.is_err()), "no document");
        app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
        assert_eq!(enabled(&app), (false, false, false), "a new document");
        let revision = app.session.active().unwrap().revision;
        let _ = run(&mut app, "ui.history.stepBackward", &json!({}));
        let _ = run(&mut app, "ui.history.stepForward", &json!({}));
        assert_eq!((app.session.active().unwrap().revision, depth(&app)), (revision, (0, 0)), "disabled rows change nothing");
        app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        assert_eq!(enabled(&app), (true, false, true), "one step to undo");
        run(&mut app, "ui.history.stepBackward", &json!({})).unwrap().unwrap();
        assert_eq!((depth(&app), enabled(&app)), ((0, 1), (false, true, true)), "one step to redo");
        run(&mut app, "ui.history.stepForward", &json!({})).unwrap().unwrap();
        assert_eq!(depth(&app), (1, 0));
        let mut app = app_with_two_rectangles();
        run(&mut app, "ui.history.stepBackward", &json!({})).unwrap().unwrap();
        assert_eq!(depth(&app), (1, 1));
        let doc = app.session.active().unwrap().doc.clone();
        crate::menus::invoke(&mut app, "edit.clearHistory", json!({}));
        assert_eq!((depth(&app), enabled(&app)), ((0, 0), (false, false, false)));
        assert!(std::sync::Arc::ptr_eq(&app.session.active().unwrap().doc, &doc), "the document stays as it is");
        assert!(run(&mut app, "ui.history.unknown", &json!({})).is_none());
    }

    /// The bottom of the panel's New Document from State button makes a new document, the active
    /// one, from the state a click on a row moved to. The source document stays open at that state.
    #[test]
    fn the_new_document_button_makes_a_document_from_the_selected_state() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let source = app.session.active().unwrap().doc.clone();
        let mut panel = Panel::new(app, show);
        panel.click("Create New Document from Current State");
        let app = panel.app();
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.session.active_index(), Some(1), "the new document is the active one");
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.layers[0].children().unwrap().len(), 1, "the art of the selected state");
        assert!(st.is_dirty(), "the new document is unsaved");
        assert!(std::sync::Arc::ptr_eq(&app.session.documents()[0].doc, &source), "the source stays at that state");
    }

    #[test]
    fn the_new_document_button_is_disabled_during_composition() {
        let mut app = app_with_two_rectangles();
        let id = app.run("text.create", json!({"x": 100, "y": 100, "text": "One"})).unwrap()["id"].clone();
        app.run("tool.select", json!({"tool": "type"})).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
        let view = app.view_info();
        app.session.tool_preedit("xy", None, view).unwrap();
        assert!(app.session.tool_composing());

        let mut panel = Panel::new(app, show);
        let button = "Create New Document from Current State";
        assert!(!crate::menus::enabled(&panel.app(), "edit.newDocumentFromState"));
        assert!(!panel.enabled(button));
        crate::panels::character::end_typing(&mut panel.app());
        panel.frame();
        assert!(crate::menus::enabled(&panel.app(), "edit.newDocumentFromState"));
        assert!(panel.enabled(button));
        panel.click(button);
        assert_eq!(panel.app().session.documents().len(), 2);
    }

    /// The bookmarks of the active document as (row, name, note).
    fn marks(app: &VectorcraftApp) -> Vec<(usize, String, String)> {
        let st = app.session.active().unwrap();
        st.history.bookmarks().iter().filter_map(|b| Some((st.history.bookmark_row(&st.doc, b)?, b.name.clone(), b.note.clone()))).collect()
    }

    /// A row menu's Add Bookmark marks that row's state with the row's name and shows the
    /// bookmark's fields; a name typed there renames it and the row takes the new name; Done hides
    /// the fields; Remove Bookmark removes it. None of it adds a step or moves the current state.
    #[test]
    fn the_row_menu_adds_renames_and_removes_a_bookmark() {
        let app = app_with_two_rectangles();
        let wanted = names(&app)[1].clone();
        let mut h = row_menu_harness(app, 1);
        assert!(h.menu_item_enabled("Add Bookmark"));
        assert!(!h.shows("Remove Bookmark"), "no bookmark to remove yet");
        h.click_menu_item("Add Bookmark");
        h.frame();
        h.frame();
        assert_eq!(marks(&h.app()), [(1, wanted, String::new())]);
        assert_eq!(depth(&h.app()), (2, 0));
        h.type_into("Name", "Logo");
        h.frame();
        assert_eq!(marks(&h.app()), [(1, "Logo".to_owned(), String::new())]);
        assert!(h.shows("Logo"), "the row takes the bookmark's name");
        h.click("Done");
        h.frame();
        assert!(h.app().ui.history_ui.editing.is_none());
        h.secondary_click_nth(Role::LIST_ITEM, 1);
        assert!(!h.menu_item_enabled("Add Bookmark"), "one bookmark on a state");
        h.click_menu_item("Remove Bookmark");
        h.frame();
        h.frame();
        assert!(marks(&h.app()).is_empty());
        assert_eq!(depth(&h.app()), (2, 0));
    }

    #[test]
    fn bookmark_editor_fields_are_disabled_during_an_undo_group() {
        let mut app = app_with_two_rectangles();
        run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        let mut h = history_harness(app);
        let fields = |h: &Panel| (h.enabled_role("Name", Role::TEXT_INPUT), h.enabled_role("Note", Role::MULTILINE_TEXT_INPUT));
        assert_eq!(fields(&h), (true, true));

        h.app().session.execute("edit.undoGroup.begin", &json!({})).unwrap();
        h.frame();
        assert_eq!(fields(&h), (false, false));

        h.app().session.execute("edit.undoGroup.end", &json!({})).unwrap();
        h.frame();
        assert_eq!(fields(&h), (true, true));
    }

    #[test]
    fn the_bookmark_editor_commits_and_clears_a_multiline_note() {
        let mut app = app_with_two_rectangles();
        run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        let mut h = history_harness(app);
        let note = "First pass\nSecond pass";
        h.focus("Note");
        h.type_text(note);
        h.click("Done");
        h.frame();
        assert_eq!(marks(&h.app())[0].2, note);
        assert!(h.app().ui.history_ui.editing.is_none());
        assert!(h.texts().iter().any(|(text, _)| text.contains("First pass")), "the row shows the note");

        h.secondary_click_nth(Role::LIST_ITEM, 2);
        h.click_menu_item("Edit Bookmark…");
        h.frame();
        h.focus("Note");
        h.key(egui::Key::A, egui::Modifiers::COMMAND);
        h.key(egui::Key::Backspace, egui::Modifiers::NONE);
        h.click("Done");
        h.frame();
        assert!(marks(&h.app())[0].2.is_empty());
        assert!(!h.texts().iter().any(|(text, _)| text.contains("First pass")));
    }

    #[test]
    fn done_keeps_a_rejected_bookmark_name_open_for_correction() {
        let mut app = app_with_two_rectangles();
        let id = app.run("history.addBookmark", json!({ "index": 1, "name": "First" })).unwrap()["id"].as_u64().unwrap();
        let edited = EditedBookmark::new(app.session.active().unwrap(), id);
        app.ui.history_ui.editing = Some(edited);
        let saved = marks(&app);
        let mut h = history_harness(app);

        h.click_role("Name", Role::TEXT_INPUT);
        h.key(egui::Key::A, egui::Modifiers::COMMAND);
        h.type_text(" ");
        assert_eq!(h.value_role("Name", Role::TEXT_INPUT).as_deref(), Some(" "));
        h.click("Done");
        h.frame();
        assert_eq!(h.app().ui.history_ui.editing, Some(edited));
        assert_eq!(marks(&h.app()), saved);
        assert_eq!(h.value_role("Name", Role::TEXT_INPUT).as_deref(), Some(" "));

        h.click_role("Name", Role::TEXT_INPUT);
        h.key(egui::Key::A, egui::Modifiers::COMMAND);
        h.type_text("Logo");
        h.click("Done");
        h.frame();
        assert!(h.app().ui.history_ui.editing.is_none());
        assert_eq!(marks(&h.app()), [(1, "Logo".to_owned(), String::new())]);
    }

    #[test]
    fn an_unfinished_note_does_not_commit_after_switching_bookmarks() {
        let mut app = app_with_two_rectangles();
        let first = app.run("history.addBookmark", json!({ "index": 1, "name": "First" })).unwrap()["id"].as_u64().unwrap();
        let second = app.run("history.addBookmark", json!({ "index": 2, "name": "Second" })).unwrap()["id"].as_u64().unwrap();
        let [first, second] = [first, second].map(|id| EditedBookmark::new(app.session.active().unwrap(), id));
        app.ui.history_ui.editing = Some(first);
        let saved = marks(&app);
        let mut h = history_harness(app);

        h.focus("Note");
        h.type_text("First draft");
        assert_eq!(h.value("Note").as_deref(), Some("First draft"));
        assert_eq!(marks(&h.app()), saved);

        h.app().ui.history_ui.editing = Some(second);
        h.frame();
        h.click_role("Name", Role::TEXT_INPUT);
        h.frame();
        assert_eq!(marks(&h.app()), saved, "leaving Note keeps both saved notes empty");
    }

    /// Typing in progress on a bookmarked state leaves the panel menu's Add Bookmark on: the typing
    /// is kept first and the new state gets the bookmark.
    #[test]
    fn add_bookmark_stays_on_while_typing_on_a_bookmarked_state() {
        let mut app = app_with_two_rectangles();
        run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        app.session.begin_interaction("Typing").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let mut states = CommandStates::default();
        menu_states(&app, &mut states);
        assert!(states.get(&CommandRef::new("ui.history.addBookmark")).is_some_and(CommandState::is_enabled));

        run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_none(), "the typing was kept");
        assert_eq!(st.history.bookmarks().len(), 2);
        assert!(st.history.bookmark_at(&st.doc, st.history.undo.len()).is_some());
    }

    /// A row menu's Add Bookmark on a state to redo, while typing is in progress, keeps neither the
    /// typing nor a bookmark: keeping the typing would clear that state.
    #[test]
    fn adding_a_bookmark_to_a_state_to_redo_does_not_keep_typing_in_progress() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.begin_interaction("Typing").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let mut h = row_menu_harness(app, 2);
        h.click_menu_item("Add Bookmark");
        h.frame();
        h.frame();
        let app = h.app();
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_some(), "the typing goes on");
        assert_eq!(depth(&app), (1, 1), "the state to redo stays");
        assert!(st.history.bookmarks().is_empty());
    }

    #[test]
    fn the_panel_menu_disables_add_bookmark_with_an_undo_group_in_another_document() {
        let mut app = app_with_two_rectangles();
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        app.session.execute("edit.undoGroup.begin", &json!({})).unwrap();
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();

        let mut states = CommandStates::default();
        menu_states(&app, &mut states);
        assert!(states.get(&CommandRef::new("ui.history.addBookmark")).is_some_and(|state| !state.is_enabled()));
    }

    #[test]
    fn adding_a_bookmark_with_an_undo_group_in_another_document_keeps_typing_in_progress() {
        let mut app = app_with_two_rectangles();
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        app.session.execute("edit.undoGroup.begin", &json!({})).unwrap();
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();
        let expected = app.session.execute("history.addBookmark", &json!({})).unwrap_err().to_string();
        assert!(expected.contains(bookmarks::CHANGE_BLOCKED), "{expected}");

        app.session.execute("select.all", &json!({})).unwrap();
        app.session.begin_interaction("Typing").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let before = depth(&app);
        let doc = app.session.active().unwrap().doc.clone();

        assert_eq!(add_bookmark(&mut app, None).unwrap_err(), expected);
        assert!(app.session.in_interaction(), "the typing goes on");
        assert_eq!(depth(&app), before);
        assert!(Arc::ptr_eq(&app.session.active().unwrap().doc, &doc));
        assert!(marks(&app).is_empty());
    }

    /// An app whose document has forty overlapping rectangles.
    fn app_with_a_row_of_rectangles() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 800, "height": 200})).unwrap();
        for x in (0..400).step_by(10) {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app
    }

    /// Clicks the art of [`app_with_a_row_of_rectangles`] with the Shape Builder tool, whose edit
    /// then waits to be applied.
    fn start_tool_edit(s: &mut vectorcraft_engine::Session) {
        use vectorcraft_tools::{PointerEvent, PointerKind};

        s.execute("select.all", &json!({})).unwrap();
        let view = vectorcraft_engine::ViewInfo::default();
        s.select_tool("shapeBuilder", view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), view).unwrap();
        s.tool_poll(view, true).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 15.0, 10.0), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 15.0, 10.0), view).unwrap();
        assert!(s.tool_waiting());
        assert!(!s.in_interaction());
    }

    /// The command checks that bookmarks can change before it applies the edit a tool computes.
    #[test]
    fn a_refused_add_bookmark_command_does_not_apply_a_pending_tool_edit() {
        let mut app = app_with_a_row_of_rectangles();
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        app.session.execute("edit.undoGroup.begin", &json!({})).unwrap();
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();
        start_tool_edit(&mut app.session);
        let before = depth(&app);
        let doc = app.session.active().unwrap().doc.clone();

        let error = app.run("ui.history.addBookmark", json!({})).unwrap_err();
        assert!(error.contains(bookmarks::CHANGE_BLOCKED), "{error}");
        assert!(app.session.tool_waiting(), "the edit still waits");
        assert_eq!(depth(&app), before);
        assert!(Arc::ptr_eq(&app.session.active().unwrap().doc, &doc));
    }

    /// The command applies the edit a tool computes, then marks the state it leads to.
    #[test]
    fn the_add_bookmark_command_applies_a_pending_tool_edit_first() {
        let mut app = app_with_a_row_of_rectangles();
        start_tool_edit(&mut app.session);
        let (undo, _) = depth(&app);

        app.run("ui.history.addBookmark", json!({})).unwrap();
        assert!(!app.session.tool_waiting());
        let st = app.session.active().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        assert!(Arc::ptr_eq(&st.history.bookmarks()[0].state().unwrap(), &st.doc));
    }

    #[test]
    fn adding_a_bookmark_to_a_state_to_redo_does_not_apply_a_pending_tool_edit() {
        let mut app = app_with_a_row_of_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let redo = app.session.active().unwrap().history.redo.last().unwrap().doc.clone();
        start_tool_edit(&mut app.session);

        let error = add_bookmark(&mut app, Some(redo.clone())).unwrap_err();
        assert!(error.contains("keep or cancel the edit in progress first"), "{error}");
        assert!(app.session.tool_waiting());
        let st = app.session.active().unwrap();
        assert_eq!(st.history.redo.len(), 1);
        assert!(Arc::ptr_eq(&st.history.redo[0].doc, &redo));
        assert!(st.history.bookmarks().is_empty());
    }

    /// A preview keeps the bookmarked current row visible and its editor open.
    #[test]
    fn the_current_bookmark_stays_visible_during_a_preview() {
        let mut app = app_with_two_rectangles();
        run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        let editing = app.ui.history_ui.editing;
        assert!(editing.is_some());
        app.ui.history_ui.bookmarks_only = true;
        app.session.begin_interaction("Move").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let visible = rows(&app);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].1.as_ref().map(|mark| mark.id), editing.map(|edited| edited.id));
        let mut states = CommandStates::default();
        menu_states(&app, &mut states);
        assert!(states.get(&CommandRef::new("ui.history.addBookmark")).is_some_and(|state| !state.is_enabled()));
        let mut h = history_harness(app);
        h.frame();
        assert_eq!(h.app().ui.history_ui.editing, editing);
    }

    #[test]
    fn the_current_row_menu_uses_the_committed_bookmark_during_a_preview() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let current = depth(&app).0;
        app.session.begin_interaction("Move").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();

        let h = row_menu_harness(app, current);
        assert!(h.shows("Edit Bookmark…"));
        assert!(h.shows("Remove Bookmark"));
        assert!(!h.menu_item_enabled("Add Bookmark"));
    }

    /// A drag's or a dialog's preview is not kept for a bookmark: Add Bookmark is disabled while it
    /// shows, also for the state before it, and says what to do when run.
    #[test]
    fn add_bookmark_waits_for_a_preview_that_is_not_typing() {
        let mut app = app_with_two_rectangles();
        app.session.begin_interaction("Move").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let mut states = CommandStates::default();
        menu_states(&app, &mut states);
        assert!(states.get(&CommandRef::new("ui.history.addBookmark")).is_some_and(|state| !state.is_enabled()));

        let committed = app.session.active().unwrap().history_document().clone();
        for state in [None, Some(committed)] {
            assert_eq!(add_bookmark(&mut app, state).unwrap_err(), EDIT_IN_PROGRESS);
        }
        assert!(app.session.in_interaction(), "the preview goes on");
        assert!(marks(&app).is_empty());

        let current = depth(&app).0;
        assert!(!row_menu_harness(app, current).menu_item_enabled("Add Bookmark"));
    }

    /// Revert starts a new history whose bookmark ids start over: the fields of a bookmark from
    /// before it close, and its rejected text is not sent to the new bookmark with the same id.
    #[test]
    fn a_revert_while_the_panel_is_hidden_closes_the_bookmark_editor() {
        let mut app = app_with_two_rectangles();
        let id = app.run("history.addBookmark", json!({"name": "Before"})).unwrap()["id"].as_u64().unwrap();
        let edited = EditedBookmark::new(app.session.active().unwrap(), id);
        app.ui.history_ui.editing = Some(edited);
        app.ui.history_ui.rejected = Some((edited, BookmarkEdits { name: Some("Rejected".to_owned()), note: None }));

        let saved = app.session.active().unwrap().doc.as_ref().clone();
        assert!(app.session.replace_document(0, saved));
        let again = app.run("history.addBookmark", json!({"name": "After"})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(again, id, "the ids start over");

        let mut h = history_harness(app);
        h.frame();
        assert!(h.app().ui.history_ui.editing.is_none());
        assert!(h.app().ui.history_ui.rejected.is_none());
        assert_eq!(marks(&h.app()), [(0, "After".to_owned(), String::new())]);
    }

    #[test]
    fn closing_the_last_document_evicts_its_bookmark_thumbnail() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let mut h = history_harness(app);
        let thumbs = bookmark_thumbnails(h.ctx());
        let cache = thumbs.cache();
        cache.put(h.ctx(), key, Revision::of(&key), egui::ColorImage::filled([1, 1], egui::Color32::WHITE));
        assert_eq!(cache.statistics(h.ctx()).entries, 1);

        assert!(h.app().session.close_document(0));
        h.frame();
        assert_eq!(cache.statistics(h.ctx()).entries, 0);
    }

    #[test]
    fn removing_a_bookmark_from_an_inactive_document_evicts_its_thumbnail() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
        let mut h = history_harness(app);
        let thumbs = bookmark_thumbnails(h.ctx());
        let cache = thumbs.cache();
        cache.put(h.ctx(), key, Revision::of(&key), egui::ColorImage::filled([1, 1], egui::Color32::WHITE));
        assert_eq!(cache.statistics(h.ctx()).entries, 1);

        assert!(h.app().session.set_active(0));
        h.app().run("history.removeBookmark", json!({"id": key.id})).unwrap();
        assert!(h.app().session.set_active(1));
        h.frame();
        assert_eq!(cache.statistics(h.ctx()).entries, 0);
    }

    #[test]
    fn view_sync_evicts_a_removed_bookmark_thumbnail_without_showing_history() {
        let ctx = crate::testing::ui_context();
        let mut app = crate::testing::windowed_in(app_with_two_rectangles(), &ctx);
        app.session.execute("history.addBookmark", &json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let thumbs = bookmark_thumbnails(&ctx);
        let cache = thumbs.cache();
        cache.put(&ctx, key, Revision::of(&key), egui::ColorImage::filled([1, 1], egui::Color32::WHITE));
        app.sync_views();
        assert_eq!(cache.statistics(&ctx).entries, 1);

        app.session.execute("history.removeBookmark", &json!({"id": key.id})).unwrap();
        app.sync_views();
        assert_eq!(cache.statistics(&ctx).entries, 0);
    }

    /// Add Bookmark uses the displayed row's name up to the bookmark name limit.
    #[test]
    fn the_panel_cuts_a_long_row_name_when_adding_a_bookmark() {
        let mut app = app_with_two_rectangles();
        let max = vectorcraft_engine::cmd::bookmarks::MAX_NAME_CHARS;
        let prefix = "é".repeat(max);
        let label = prefix.clone() + " extra";
        let rect = json!({"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 5, "height": 5}});
        app.session.execute("command.batch", &json!({"label": label, "commands": [rect]})).unwrap();
        let added = run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        assert_eq!(added["name"], json!(prefix));
    }

    #[test]
    fn the_panel_adds_a_bookmark_to_a_row_with_a_blank_batch_label() {
        let mut app = app_with_two_rectangles();
        let rect = json!({"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 5, "height": 5}});
        app.session.execute("command.batch", &json!({"label": "   ", "commands": [rect]})).unwrap();
        let added = run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        assert_eq!(added["name"], json!("Bookmark"));
    }

    #[test]
    fn adding_a_bookmark_reports_when_keeping_typing_trims_the_requested_state() {
        let mut app = app_with_two_rectangles();
        let st = app.session.active_mut().unwrap();
        st.history.limit = st.history.undo.len();
        let oldest = st.history.state(&st.doc, 0).unwrap().clone();
        app.session.begin_interaction("Typing").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();

        let error = add_bookmark(&mut app, Some(oldest.clone())).unwrap_err();
        assert_eq!(error, tl!("That history state is no longer available."));
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_none());
        assert!(st.history.state_row(&st.doc, &oldest).is_none());
        assert!(st.history.bookmarks().is_empty());
    }

    /// The panel menu's Add Bookmark marks the current state and is disabled once it has one; Show
    /// Bookmarks Only lists only the bookmarked rows, with the note under the name; `on` that is not
    /// true or false is an error that changes nothing.
    #[test]
    fn the_panel_menu_bookmarks_the_current_state_and_filters_the_rows() {
        let mut app = app_with_two_rectangles();
        let on = |app: &VectorcraftApp, id: &str| {
            let mut states = CommandStates::default();
            menu_states(app, &mut states);
            states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled)
        };
        assert!(on(&app, "ui.history.addBookmark"));
        run(&mut app, "ui.history.addBookmark", &json!({})).unwrap().unwrap();
        assert_eq!(marks(&app).iter().map(|m| m.0).collect::<Vec<_>>(), [2]);
        assert!(!on(&app, "ui.history.addBookmark"), "the current state has one");
        let id = app.session.active().unwrap().history.bookmarks()[0].id;
        app.run("history.editBookmark", json!({ "id": id, "name": "Two boxes", "note": "before color" })).unwrap();
        let mut h = history_harness(app);
        assert!(h.count_named("Rectangle") > 0, "the other rows show");
        for refused in [json!({ "on": "yes" }), json!([]), json!(true)] {
            assert!(run(&mut h.app(), "ui.history.bookmarksOnly", &refused).unwrap().is_err(), "{refused}");
        }
        assert!(!h.app().ui.history_ui.bookmarks_only);
        assert_eq!(run(&mut h.app(), "ui.history.bookmarksOnly", &json!({})).unwrap(), Ok(json!({ "on": true })));
        h.frame();
        h.frame();
        // The row, and the fields under the list that Add Bookmark showed.
        let (name, note) = (h.painted("Two boxes"), h.painted("before color"));
        assert_eq!((name.len(), note.len()), (2, 2), "{:?}", h.texts());
        assert!(note[0].top() >= name[0].bottom(), "the row's note under its name");
        assert!(name[1].top() > note[0].bottom(), "the fields under the list");
        assert_eq!(h.count_named("Rectangle"), 0, "only the bookmarked rows");
        assert_eq!(run(&mut h.app(), "ui.history.bookmarksOnly", &json!({ "on": false })).unwrap(), Ok(json!({ "on": false })));
    }

    #[test]
    fn the_deferred_bookmark_picture_draws_the_requested_state() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({"index": 1})).unwrap();
        app.run("history.addBookmark", json!({"index": 2})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let source = BookmarkThumbs::of(&st.history);
        let request = ThumbRequest::for_cell(32.0, 1.0);
        let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("expected a deferred picture") };
        let Ok(LoadedPicture::Image(image)) = job(&craft::host::queue::Cancel::new()) else { panic!("expected the picture") };
        let expected = crate::canvas::color_image_owned(render_state(&st.history.undo[1].doc, request.side));
        let current = crate::canvas::color_image_owned(render_state(&st.doc, request.side));
        assert_ne!(expected.pixels, current.pixels);
        assert_eq!(image.pixels, expected.pixels);
    }

    #[test]
    fn a_bookmark_picture_uses_its_states_composite_fonts() {
        const FAMILY: &str = "History Bookmark Composite Font";
        let db = vectorcraft_text::FontDb::global();
        db.add_font(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
        let font = json!({"name": FAMILY, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Source Sans 3", "size": 50}}});
        app.run("type.compositeFonts.set", json!({"fonts": [font]})).unwrap();
        let fonts = app.session.active().unwrap().doc.composite_fonts.clone();
        {
            let _fonts = db.lend_document_composite_fonts(&fonts);
            app.run("text.create", json!({"x": 100, "y": 215, "text": "Hg", "font": FAMILY, "size": 100})).unwrap();
        }
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let source = BookmarkThumbs::of(&st.history);
        let doc = st.doc.clone();
        let request = ThumbRequest::for_cell(128.0, 1.0);
        let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("expected a deferred picture") };
        let draw = |doc: &Document| {
            vectorcraft_color::cms::with_active(state_colors(doc), || {
                with_trim_inner_lobes(source.trim & 1 != 0, || crate::canvas::color_image_owned(render_state(doc, request.side)))
            })
        };
        let expected = {
            let _fonts = db.lend_document_composite_fonts(&doc.composite_fonts);
            draw(&doc)
        };
        // The renderer lends nonempty definitions itself. Remove the definitions to draw
        // the same text with its composite font unavailable.
        let mut missing = (*doc).clone();
        missing.composite_fonts = Default::default();
        let missing = Arc::new(missing);
        let without = {
            let _fonts = db.lend_document_composite_fonts(&[]);
            let without = draw(&missing);
            let Ok(LoadedPicture::Image(image)) = job(&craft::host::queue::Cancel::new()) else { panic!("expected the picture") };
            assert_eq!(image.pixels, expected.pixels);
            without
        };
        assert_ne!(expected.pixels, without.pixels);

        // A state without the definition must also draw without it when another document lends
        // that font on this thread.
        let missing_source =
            BookmarkThumbs { states: vec![(key.id, Arc::downgrade(&missing))], trim: source.trim, layout_inputs: source.layout_inputs };
        let ThumbRender::Later(job) = missing_source.render(&key, &request) else { panic!("expected a deferred picture") };
        let _fonts = db.lend_document_composite_fonts(&doc.composite_fonts);
        let Ok(LoadedPicture::Image(image)) = job(&craft::host::queue::Cancel::new()) else { panic!("expected the picture") };
        assert_eq!(image.pixels, without.pixels);
    }

    #[test]
    fn a_canceled_bookmark_picture_job_returns_an_error() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let source = BookmarkThumbs::of(&st.history);
        let request = ThumbRequest::for_cell(32.0, 1.0);
        let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("expected a deferred picture") };
        let cancel = craft::host::queue::Cancel::new();
        cancel.cancel();
        assert!(matches!(job(&cancel), Err(craft::ui::primitives::LoadFailure::Message(message)) if message == "cancelled"));
    }

    #[test]
    fn bookmark_picture_cache_reuses_unchanged_states_and_redraws_a_rebound_state() {
        use craft::ui::primitives::{Priority, TextureState};
        use std::cell::RefCell;

        struct Counted<'a> {
            source: BookmarkThumbs,
            renders: &'a RefCell<HashMap<BookmarkThumb, usize>>,
        }
        impl ThumbSource<BookmarkThumb> for Counted<'_> {
            fn revision(&self, key: &BookmarkThumb, request: &ThumbRequest) -> Revision {
                self.source.revision(key, request)
            }

            fn revision_guard(&self, key: &BookmarkThumb, request: &ThumbRequest) -> Option<Arc<dyn std::any::Any + Send + Sync>> {
                self.source.revision_guard(key, request)
            }

            fn render(&self, key: &BookmarkThumb, request: &ThumbRequest) -> ThumbRender {
                *self.renders.borrow_mut().entry(*key).or_default() += 1;
                self.source.render(key, request)
            }
        }

        let mut app = app_with_two_rectangles();
        // The app's scan of the installed fonts has ended: its end changes every picture's revision.
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        app.run("history.addBookmark", json!({"index": 0})).unwrap();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let old = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let current = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[1].id };
        let ctx = crate::testing::ui_context();
        let renders = RefCell::new(HashMap::new());
        let request = ThumbRequest::for_cell(32.0, 1.0);
        let frame = |app: &VectorcraftApp| {
            let source = Counted { source: BookmarkThumbs::of(&app.session.active().unwrap().history), renders: &renders };
            let mut ready = (false, false);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let thumbs = Thumbnails::in_context(ui.ctx(), "history-cache-test", ThumbnailOptions::new().lanes(0));
                ready.0 = matches!(thumbs.state(ui.ctx(), &source, &old, &request, Priority::VISIBLE), TextureState::Ready(_));
                ready.1 = matches!(thumbs.state(ui.ctx(), &source, &current, &request, Priority::VISIBLE), TextureState::Ready(_));
            });
            out.textures_delta.clear();
            ready
        };
        let counts = || (renders.borrow()[&old], renders.borrow()[&current]);

        // One queued render completes per frame with zero lanes.
        frame(&app);
        frame(&app);
        assert_eq!(frame(&app), (true, true));
        assert_eq!(counts(), (1, 1));
        assert_eq!(frame(&app), (true, true));
        assert_eq!(counts(), (1, 1));

        let st = app.session.active_mut().unwrap();
        let before = st.doc.clone();
        vectorcraft_engine::cmd::fileio::stamp_save_dates(st, 1_900_000_000);
        assert!(!Arc::ptr_eq(&before, &st.doc));
        frame(&app);
        assert_eq!(frame(&app), (true, true));
        assert_eq!(counts(), (1, 2));
    }

    #[test]
    fn bookmark_thumbnail_revision_changes_with_text_layout_inputs() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let source = BookmarkThumbs::of(&st.history);
        let changed = BookmarkThumbs::with_layout_inputs(&st.history, source.layout_inputs.wrapping_add(1));
        let request = ThumbRequest::for_cell(32.0, 1.0);
        assert_ne!(source.revision(&key, &request), changed.revision(&key, &request));
    }

    #[test]
    fn bookmark_thumbnail_revision_changes_with_stroke_trimming() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let source = with_trim_inner_lobes(false, || BookmarkThumbs::of(&st.history));
        let changed = with_trim_inner_lobes(true, || BookmarkThumbs::with_layout_inputs(&st.history, source.layout_inputs));
        let request = ThumbRequest::for_cell(32.0, 1.0);
        assert_ne!(source.revision(&key, &request), changed.revision(&key, &request));
        let unchanged = BookmarkThumbs { states: source.states.clone(), trim: source.trim, layout_inputs: source.layout_inputs };
        assert_eq!(source.revision(&key, &request), unchanged.revision(&key, &request));
    }

    #[test]
    fn bookmark_thumbnail_revision_changes_with_state_color_settings() {
        use vectorcraft_color::cms;
        if !crate::testing::in_own_process("panels::history::tests::bookmark_thumbnail_revision_changes_with_state_color_settings") {
            return;
        }
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let st = app.session.active().unwrap();
        let key = BookmarkThumb { uid: st.uid, id: st.history.bookmarks()[0].id };
        let source = BookmarkThumbs::of(&st.history);
        let request = ThumbRequest::for_cell(32.0, 1.0);
        let before = source.revision(&key, &request);
        let settings = state_colors(&st.doc).settings().clone();
        cms::set_active(&cms::ColorSettings { bpc: !settings.bpc, ..settings }).unwrap();
        let changed = source.revision(&key, &request);
        assert_ne!(before, changed);
        assert_eq!(changed, source.revision(&key, &request));
    }

    /// A bookmark's picture leaves template sublayers out of a layer's own fill, as an export does.
    #[test]
    fn a_bookmarks_picture_leaves_template_sublayers_out_of_a_layers_fill() {
        let ink = |template| {
            let picture = render_state(&crate::testing::filled_layer_with_sublayer(template), 64);
            picture.pixels.iter().filter(|p| **p >> 24 != 0).count()
        };
        let blank = render_state(&Document::new(100.0, 100.0), 64).pixels.iter().filter(|p| **p >> 24 != 0).count();
        assert_eq!(ink(true), blank);
        assert!(ink(false) > blank, "an ordinary sublayer is drawn");
    }

    /// The bookmark picture of a document without artboards fits the art it draws, not the template
    /// layers it leaves out. A document whose only art is in a template sublayer gets the picture size
    /// of an empty one.
    #[test]
    fn a_bookmarks_picture_without_artboards_is_measured_without_template_layers() {
        let picture = |mut doc: Document| {
            doc.artboards.clear();
            render_state(&doc, 64)
        };
        let filled = |template| {
            let picture = picture(crate::testing::art_with_far_layers(template));
            picture.pixels.iter().filter(|p| **p >> 24 != 0).count() * 10 > picture.pixels.len() * 9
        };
        assert!(filled(true), "the square fills the picture");
        assert!(!filled(false), "ordinary layers are measured");
        let size = |doc| {
            let picture = picture(doc);
            (picture.width, picture.height)
        };
        let blank = size(Document::new(100.0, 100.0));
        assert_eq!(size(crate::testing::filled_layer_with_sublayer(true)), blank);
        assert_ne!(size(crate::testing::filled_layer_with_sublayer(false)), blank, "an ordinary sublayer is measured");
    }

    /// A bookmark's picture is drawn from the state it marks, at the size asked, and changes with
    /// that state; a bookmark whose state has gone draws nothing.
    #[test]
    fn a_bookmarks_picture_is_drawn_from_its_state() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({ "index": 0 })).unwrap();
        app.run("history.addBookmark", json!({ "index": 2 })).unwrap();
        let st = app.session.active().unwrap();
        let ids: Vec<u64> = st.history.bookmarks().iter().map(|b| b.id).collect();
        let source = BookmarkThumbs::of(&st.history);
        let key = |id| BookmarkThumb { uid: st.uid, id };
        let request = ThumbRequest::for_cell(32.0, 1.0);
        assert_ne!(source.revision(&key(ids[0]), &request), source.revision(&key(ids[1]), &request));
        let ink = |doc: &Document| render_state(doc, 64).pixels.iter().filter(|p| **p >> 24 != 0).count();
        let (empty, two) = (ink(&st.history.undo[0].doc), ink(&st.doc));
        assert!(two > empty, "the state with the art draws more ({two} against {empty})");
        let picture = render_state(&st.doc, 64);
        assert_eq!(picture.width.max(picture.height), 64);
        let gone = BookmarkThumbs { states: vec![(ids[0], Weak::new())], trim: 0, layout_inputs: source.layout_inputs };
        assert!(matches!(gone.render(&key(ids[0]), &request), ThumbRender::Blank));
        // A state's picture follows the profiles that state assigns, not the active settings.
        use vectorcraft_color::cms;
        let wide = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
        assert_ne!(vectorcraft_render::color_settings_key(&wide), vectorcraft_render::color_settings_key(&state_colors(&st.doc)));
        let state = |profile: Option<&str>| {
            let mut doc = (*st.doc).clone();
            doc.color_profiles.rgb = profile.map(str::to_owned);
            Arc::new(doc)
        };
        let revision = |doc: &Arc<Document>| {
            BookmarkThumbs { states: vec![(ids[1], Arc::downgrade(doc))], trim: 0, layout_inputs: source.layout_inputs }
                .revision(&key(ids[1]), &request)
        };
        let plain = state(None);
        assert_eq!(cms::with_active(wide.clone(), || revision(&plain)), revision(&plain), "the active settings do not change it");
        let assigned = state(Some(cms::WIDE_GAMUT_RGB));
        assert_eq!(cms::with_active(wide, || revision(&assigned)), revision(&assigned));
    }

    fn history_harness(app: VectorcraftApp) -> Panel {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(260.0, 400.0));
        panel.frame();
        panel
    }

    fn row_menu_harness(app: VectorcraftApp, row: usize) -> Panel {
        let mut panel = history_harness(app);
        panel.secondary_click_nth(Role::LIST_ITEM, row);
        panel
    }

    fn focus_previous_state(panel: &mut Panel) {
        for _ in 0..4 {
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            if panel.focused_nth(Role::LIST_ITEM, 2) {
                break;
            }
        }
        assert!(panel.focused_nth(Role::LIST_ITEM, 2));
        panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
        assert!(panel.focused_nth(Role::LIST_ITEM, 1));
        assert_eq!(depth(&panel.app()), (2, 0), "moving focus must not step history");
    }

    #[test]
    fn keyboard_activation_steps_to_the_focused_state() {
        let mut h = history_harness(app_with_two_rectangles());
        focus_previous_state(&mut h);
        h.key(egui::Key::Enter, egui::Modifiers::NONE);
        h.frame();
        h.frame();
        assert_eq!(depth(&h.app()), (1, 1));
        assert_eq!(h.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
    }
    #[test]
    fn switching_documents_dismisses_the_row_menu_without_clearing_either_history() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
        for x in [10, 60] {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
        }
        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();
        let mut h = row_menu_harness(app, 1);
        assert!(h.shows("Clear History"));
        h.app().session.execute("document.activate", &json!({"index": 1})).unwrap();
        h.frame();
        h.frame();
        assert!(!h.shows("Clear History"), "the other document must not inherit the popup");
        h.app().session.execute("document.activate", &json!({"index": 0})).unwrap();
        h.frame();
        h.frame();
        assert!(!h.shows("Clear History"), "switching back must not revive the popup");
        for st in h.app().session.documents() {
            assert_eq!((st.history.undo.len(), st.history.redo.len()), (1, 1));
        }
    }

    #[test]
    fn keyboard_opens_dismisses_and_activates_the_focused_rows_menu() {
        let app = app_with_two_rectangles();
        let source = app.session.active().unwrap().doc.clone();
        let wanted = app.session.active().unwrap().history.undo[1].doc.clone();
        let mut h = history_harness(app);
        focus_previous_state(&mut h);
        h.key(egui::Key::F10, egui::Modifiers::SHIFT);
        h.frame();
        h.frame();
        assert!(h.focused("New Document from State"));
        assert_eq!(depth(&h.app()), (2, 0), "opening does not step");
        h.key(egui::Key::Escape, egui::Modifiers::NONE);
        h.frame();
        h.frame();
        assert!(!h.shows("New Document from State"));
        assert!(h.focused_nth(Role::LIST_ITEM, 1));
        h.key(egui::Key::F10, egui::Modifiers::SHIFT);
        h.frame();
        h.frame();
        h.key(egui::Key::Enter, egui::Modifiers::NONE);
        h.frame();
        h.frame();
        assert_eq!(h.app().session.documents().len(), 2);
        assert_eq!(h.app().session.active().unwrap().doc.layers, wanted.layers);
        assert!(Arc::ptr_eq(&h.app().session.documents()[0].doc, &source));
        assert_eq!(h.app().session.documents()[0].history.undo.len(), 2);
    }

    #[test]
    fn right_clicking_an_earlier_state_opens_its_menu_without_stepping() {
        let h = row_menu_harness(app_with_two_rectangles(), 1);
        assert!(h.shows("New Document from State"));
        assert!(h.shows("Step to This State"));
        assert!(h.shows("Clear History"));
        assert_eq!(depth(&h.app()), (2, 0));
    }

    #[test]
    fn the_row_menu_makes_a_new_document_from_that_snapshot() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let snapshot = app.session.active().unwrap().doc.clone();
        app.session.execute("edit.redo", &json!({})).unwrap();
        let source = app.session.active().unwrap().doc.clone();
        let mut h = row_menu_harness(app, 1);
        h.click_menu_item("New Document from State");
        h.frame();
        h.frame();
        let app = h.app();
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.session.active_index(), Some(1));
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.layers, snapshot.layers, "the historic artwork");
        assert!(st.is_dirty());
        assert_eq!(depth(&app), (0, 0));
        assert!(std::sync::Arc::ptr_eq(&app.session.documents()[0].doc, &source));
        assert_eq!(app.session.documents()[0].history.undo.len(), 2);
    }

    #[test]
    fn the_row_menu_steps_backward_and_forward_to_the_target() {
        for (current, target) in [(2, 0), (0, 2), (1, 1)] {
            let mut app = app_with_two_rectangles();
            for _ in current..2 {
                app.session.execute("edit.undo", &json!({})).unwrap();
            }
            let mut h = row_menu_harness(app, target);
            assert_eq!(h.menu_item_enabled("Step to This State"), current != target);
            h.click_menu_item("Step to This State");
            h.frame();
            h.frame();
            assert_eq!(depth(&h.app()), (target, 2 - target));
            assert_eq!(h.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), target);
        }
    }

    #[test]
    fn the_row_menu_clears_undo_and_redo_without_changing_art() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let source = app.session.active().unwrap().doc.clone();
        let mut h = row_menu_harness(app, 0);
        h.click_menu_item("Clear History");
        h.frame();
        h.frame();
        assert_eq!(depth(&h.app()), (0, 0));
        assert!(std::sync::Arc::ptr_eq(&h.app().session.active().unwrap().doc, &source));
        let mut empty = app_with_two_rectangles();
        empty.session.execute("edit.clearHistory", &json!({})).unwrap();
        let h = row_menu_harness(empty, 0);
        assert!(!h.menu_item_enabled("Clear History"));
    }

    #[test]
    fn stepping_settles_typing_and_follows_the_snapshot_when_rows_shift() {
        for (limit, row) in [(10, 0), (2, 1)] {
            let mut app = app_with_two_rectangles();
            app.session.active_mut().unwrap().history.limit = limit;
            let st = app.session.active().unwrap();
            let wanted = st.history.state(&st.doc, row).unwrap().clone();
            app.session.begin_interaction("Typing").unwrap();
            app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            let mut h = row_menu_harness(app, row);
            h.click_menu_item("Step to This State");
            h.frame();
            h.frame();
            let app = h.app();
            let st = app.session.active().unwrap();
            assert_eq!(st.doc.layers, wanted.layers, "limit {limit}, row {row}");
            assert!(st.interaction.is_none());
            assert_eq!(st.history.undo.len(), 0);
        }
    }

    #[test]
    fn copying_a_state_resolves_pending_tool_edits_without_copying_a_neighbor() {
        use vectorcraft_tools::{PointerEvent, PointerKind};

        for (row, finishes_while_open) in [(0, false), (1, false), (0, true), (1, true)] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
            // A Shape Builder merge over this many segments computes on another thread.
            for k in 0..40 {
                app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
            }
            app.run("select.all", json!({})).unwrap();
            app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
            let st = app.session.active_mut().unwrap();
            st.history.limit = 2;
            st.trim_history();
            let wanted = st.history.state(&st.doc, row).unwrap().clone();
            let view = app.view_info();
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Move, 15.0, 10.0), view);
            app.session.tool_poll(view, true).unwrap();
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 15.0, 10.0), view);
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 15.0, 10.0), view);
            assert!(app.session.tool_waiting());
            let mut h = row_menu_harness(app, row);
            if finishes_while_open {
                let requests = h.app().session.finish_tool_edit();
                crate::canvas::apply_requests(&mut h.app(), requests);
                h.frame();
                h.frame();
            }
            h.click_menu_item("New Document from State");
            h.frame();
            h.frame();
            let app = h.app();
            assert!(!app.session.tool_waiting());
            if row == 0 {
                assert_eq!(app.session.documents().len(), 1, "the pruned snapshot must not copy its neighbor");
                assert_eq!(app.ui.status, "That history state is no longer available.");
            } else {
                assert_eq!(app.session.active_index(), Some(1));
                assert_eq!(app.session.active().unwrap().doc.layers, wanted.layers, "the retained snapshot moved from row 1 to row 0");
            }
        }
    }
}
