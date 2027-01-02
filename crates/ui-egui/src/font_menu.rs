//! The app's configuration of the framework font picker, shared by every font field: the Character,
//! Properties and Glyphs panels, the Control bar, Composite Fonts and the dimension dialog.
//!
//! [`family_picker`] configures standalone family fields; their settings (stars, recents, preview
//! size, names language) are a view of the app's stores ([`picker_settings`]) and are written back
//! only where the picker changed them ([`store_picker_settings`]). The Document and Recently Added
//! filters are the picker's family sets ([`family_sets`]); their families are found only while the
//! filter is on and are cached on the canvas cache ([`document_family_set`], [`recently_added_set`]).
//! The marks of the user's font library are family sets too ([`crate::font_library`]).
//! [`font_fields`] applies a pick, an arrow step or a wheel run to the selected text (one live
//! interaction while the row under the pointer previews, one undo step per pick); a host that only picks a font
//! reads the pick from a [`family_picker`] over its [`PickerHold`]. [`paint_family_sample`] and [`menu_sample`] set a sample of text in a family's own
//! face.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::SystemTime;

use craft::behavior::{EditEvent, EditPolicy, Mixed, Preview};
use craft::font_manager::picker::{
    FamilySet, FilterLayout, FontFilters, FontPicker, FontPickerSettings, FontPickerStore, FontPreviewSize, FontScript, SampleText,
};
use craft::ui::contract::{Bind, Entry, Show as _};
use craft::ui::fonts::{FaceBytes, FaceState};
use craft::ui::pickers::Select;
use craft::ui::primitives::{ContentPainterCx, DocRun, DocText, FacePaint, FacesCx as _};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::memory::{Remember, SaveKey};
use craft::ui::runtime::pending::{Job, Pending};
use craft::ui::style::DataColor;
use egui::{Color32, Rect, Ui, vec2};
use serde_json::json;
use vectorcraft_doc::{CharStyle, Digits};
use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;
use vectorcraft_text::{FontDb, FontFace, drawn_chars};

use crate::VectorcraftApp;
use crate::caches::FontsKey;
use crate::edits::{self, EditPath};
use crate::font_library::LibraryFonts;
use crate::panels::Live;

/// The label of the interaction a font preview or a wheel run over a font field runs in, and of its undo step.
pub(crate) const PREVIEW_LABEL: &str = "Font";

#[derive(Clone, Copy)]
pub(crate) struct FontPreviewOwner {
    pub(crate) widget: egui::Id,
    document: u64,
    interaction: u64,
    preview_count: u64,
}

impl FontPreviewOwner {
    fn owns(self, app: &VectorcraftApp) -> bool {
        // Another preview or a tool drag can take over without opening a new interaction.
        self.preview_count == app.session.preview_count()
            && app
                .session
                .active()
                .is_some_and(|state| state.uid == self.document && state.interaction.as_ref().is_some_and(|edit| edit.id == self.interaction))
    }
}

pub(crate) fn owns_preview(app: &VectorcraftApp) -> bool {
    app.font_preview_owner.is_some_and(|owner| owner.owns(app))
}

/// Whether a wheel run over a font family field ([`apply_family`]) previews on the text and made the last preview.
pub(crate) fn wheel_previews(app: &VectorcraftApp) -> bool {
    app.session.active().and_then(|state| state.interaction.as_ref()).is_some_and(|edit| edit.label == PREVIEW_LABEL)
        && app.edit_previews.keys().any(|id| edits::removed_preview_may_commit(app, *id))
}

/// The sample a row shows when its family lacks the characters of the text.
const FALLBACK_SAMPLE: &str = "Sample";
/// What a sample is drawn on with Show samples on white.
const SAMPLE_PAPER: Color32 = Color32::WHITE;
/// Space above and below a sample's paper.
const PAPER_INSET: f32 = 2.0;
/// Space between the left edge of a sample's paper and its type.
const PAPER_PAD: f32 = 3.0;
/// The share of a sample's height its type's size takes.
const SAMPLE_SCALE: f32 = 0.7;

/// The keys of the two family sets in [`FontFilters::sets`].
const DOCUMENT_SET: &str = "document";
const ADDED_SET: &str = "recently-added";

/// Font Preview Size's stored values (Preferences › Type) and the picker sizes they stand for.
const PREVIEW_SIZES: [(&str, FontPreviewSize); 3] =
    [("small", FontPreviewSize::Small), ("medium", FontPreviewSize::Medium), ("large", FontPreviewSize::Large)];

/// The picker's remembered state as the app's stores hold it.
pub(crate) fn picker_settings(app: &VectorcraftApp) -> FontPickerSettings {
    let prefs = &app.session.prefs;
    let preview = if prefs.font_preview {
        PREVIEW_SIZES.iter().find(|(key, _)| *key == prefs.font_preview_size).map_or(FontPreviewSize::Medium, |(_, size)| *size)
    } else {
        FontPreviewSize::None
    };
    let mut settings = FontPickerSettings::default();
    settings.favorites = app.ui.favorite_fonts.clone();
    settings.recent = app.recent_fonts().to_vec();
    settings.recent_limit = usize::try_from(prefs.recent_fonts_count).unwrap_or(usize::MAX);
    settings.preview = preview;
    settings.names_in_english = prefs.font_names_in_english;
    settings.samples_on_white = prefs.font_samples_on_white;
    settings.sample_text = app.ui.font_sample_text.clone();
    settings
}

/// Writes back what the picker changed in `after` against `before`: the stars, and a Font Preview Size
/// its row of buttons chose (written like Preferences does). Recents are not written: the app notes the fonts
/// that text takes ([`VectorcraftApp::note_recent_font`]), and Composite Fonts notes its picks when its OK is
/// accepted.
pub(crate) fn store_picker_settings(app: &mut VectorcraftApp, before: &FontPickerSettings, after: FontPickerSettings) {
    if after.favorites != before.favorites {
        app.ui.favorite_fonts = after.favorites;
    }
    if after.sample_text != before.sample_text {
        app.ui.font_sample_text = after.sample_text;
    }
    if after.preview != before.preview
        && let Some((key, _)) = PREVIEW_SIZES.iter().find(|(_, size)| *size == after.preview)
    {
        match app.run("prefs.set", json!({"key": "fontPreviewSize", "value": key})) {
            Ok(_) => {
                crate::prefs_dialog::snapshot(app);
                app.prefs_changed = true;
            }
            Err(e) => app.status(e),
        }
    }
}

/// The Document and Recently Added filters of the picker, then those of the font `library`. Document is
/// unavailable (`None`) while no document is open.
pub(crate) fn family_sets<'a>(document: Option<&'a [String]>, recently_added: &'a [String], library: &'a LibraryFonts) -> Vec<FamilySet<'a>> {
    let own = [
        FamilySet::new(DOCUMENT_SET, tl!("Document"), document.unwrap_or_default())
            .hint(tl!("Fonts used in this document"))
            .enabled(document.is_some()),
        FamilySet::new(ADDED_SET, tl!("Recently Added"), recently_added).hint(tl!("Fonts added in the last 30 days")).ordered(),
    ];
    own.into_iter().chain(library.family_sets()).collect()
}

/// Shared dropdown size for the text family fields, including the Character and Properties controls.
pub(crate) const FONT_FAMILY_POPUP: SaveKey = SaveKey::new("vectorcraft.font_family_popup");

/// The standalone font family picker of the app. Related text fields share their remembered dropdown size.
pub(crate) fn family_picker<'a>(
    label: impl Into<Label>,
    family: Bind<'a, String>,
    settings: Bind<'a, FontPickerSettings>,
    filters: Bind<'a, FontFilters>,
    sets: &'a [FamilySet<'a>],
) -> FontPicker<'a> {
    configured_picker(label, family, sets).settings(settings).filters(filters).remember_popup_size(FONT_FAMILY_POPUP)
}

/// The common picker over shared preferences, for returned table-cell components.
pub(crate) fn family_picker_with_store<'a>(
    label: impl Into<Label>,
    family: Bind<'a, String>,
    store: &'a dyn FontPickerStore,
    sets: &'a [FamilySet<'a>],
) -> FontPicker<'a> {
    configured_picker(label, family, sets).store(store)
}

/// The filter configuration shared by the standalone family pickers.
fn configured_picker<'a>(label: impl Into<Label>, family: Bind<'a, String>, sets: &'a [FamilySet<'a>]) -> FontPicker<'a> {
    FontPicker::new(label, family, FontDb::global().catalog())
        .properties(true)
        .sets(sets)
        .scripts(&FontScript::ALL)
        .filter_layout(FilterLayout::Toolbar)
}

/// What one pass of a picker reads of the app, for a host that has no `app` while it draws (a dialog).
pub(crate) struct PickerHold {
    /// The picker's remembered state.
    pub settings: FontPickerSettings,
    /// The filters every font picker shares.
    pub filters: FontFilters,
    /// The families the document's type is set in; `None` while no document is open.
    pub document: Option<Arc<[String]>>,
    /// The recently added families.
    pub recently_added: Arc<[String]>,
    /// The user's font library as last read; empty without one.
    pub library: Arc<LibraryFonts>,
}

/// The picker's inputs now. The Document and Recently Added families are found only while their filter is on;
/// otherwise their set is empty. A filter of the font library that the library no longer has is turned off.
pub(crate) fn hold(app: &mut VectorcraftApp) -> PickerHold {
    let library = crate::font_library::fonts(app);
    library.keep_known_sets(&mut app.ui.font_filters.sets);
    let filters = app.ui.font_filters.clone();
    let on = |key: &str| filters.sets.iter().any(|k| k == key);
    let (document_on, added_on) = (on(DOCUMENT_SET), on(ADDED_SET));
    let document = app.session.active().is_some().then(|| if document_on { document_family_set(app) } else { Arc::from(Vec::new()) });
    let recently_added = if added_on { recently_added_set(app, added_clock()) } else { Arc::from(Vec::new()) };
    PickerHold { settings: picker_settings(app), filters, document, recently_added, library }
}

impl PickerHold {
    /// Writes back what the picker changed, given the settings `before` it ran.
    pub(crate) fn store(self, app: &mut VectorcraftApp, before: &FontPickerSettings) {
        store_picker_settings(app, before, self.settings);
        app.ui.font_filters = self.filters;
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    /// How far ahead of the system's clock [`added_clock`] is on this thread: a test passes a recheck time with it.
    pub(crate) static ADDED_CLOCK_AHEAD: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) };
}

/// The time the Recently Added filter counts back from. On wasm, which has no installed fonts to date,
/// the Unix epoch.
fn added_clock() -> SystemTime {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    {
        SystemTime::now() + ADDED_CLOCK_AHEAD.get()
    }
    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    {
        SystemTime::now()
    }
    #[cfg(target_arch = "wasm32")]
    {
        SystemTime::UNIX_EPOCH
    }
}

/// While the Recently Added filter is on, the instant its cached list may next change and whether that instant has
/// passed. The list still includes the font at that instant, so it counts as passed only once the clock is strictly
/// past it. `None` while the filter is off or the list has no such instant.
pub(crate) fn recently_added_recheck(app: &VectorcraftApp) -> Option<(SystemTime, bool)> {
    recently_added_recheck_at(app, added_clock())
}

fn recently_added_recheck_at(app: &VectorcraftApp, now: SystemTime) -> Option<(SystemTime, bool)> {
    if !app.ui.font_filters.sets.iter().any(|set| set == ADDED_SET) {
        return None;
    }
    let at = app.canvas.recently_added.as_ref().and_then(|(_, _, _, recheck_at)| *recheck_at)?;
    Some((at, now > at))
}

/// The families the picker for `family` shows: its field, filters and sets drawn in `ui`.
fn show_picker(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    label: impl Into<Label>,
    family: Mixed<String>,
    sample: Option<&str>,
) -> craft::font_manager::picker::FontPickerOutput {
    let mut hold = hold(app);
    let before = hold.settings.clone();
    let out = {
        let PickerHold { settings, filters, document, recently_added, library } = &mut hold;
        let sets = family_sets(document.as_deref(), recently_added, library);
        let samples = sample_texts(sample);
        family_picker(label, Bind::given(family), Bind::bound(settings), Bind::bound(filters), &sets)
            .filter_layout(FilterLayout::Chips)
            .sample_texts(&samples)
            .show(ui)
    };
    hold.store(app, &before);
    out
}

/// Sample text choices for the standalone family dropdown, with the selected text first when available.
fn sample_texts(selected: Option<&str>) -> Vec<SampleText<'_>> {
    selected
        .map(|text| SampleText::new("selected", tl!("Selected Text"), text))
        .into_iter()
        .chain([
            SampleText::new("sample", tl!("Sample"), tl!("Sample")),
            SampleText::new("alphabet", tl!("Alphabet"), "Aa Bb Cc Dd Ee Ff"),
            SampleText::new("numbers", tl!("Numbers"), "0123456789"),
        ])
        .collect()
}

/// Whether the list of the font family field shown at `field` was open on the last pass. While it is closed, the arrow
/// keys and the wheel step the field through the families ([`VectorcraftApp::font_step`]).
pub(crate) fn list_open(ctx: &egui::Context, field: Rect) -> bool {
    craft::ui::runtime::overlay::open_popups(ctx).iter().any(|(_, opened_from, _)| opened_from.intersects(field))
}

/// The font family picker and the font style select of the Control bar and the Contextual Task Bar, applying what they
/// pick to the selected or edited type, or to new type. They show a mixed value where the frames of an empty story
/// selected whole differ ([`crate::panels::character::shown_font`]).
pub(crate) fn font_fields(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(s) = crate::panels::character::font_field_style(app) else { return };
    let (family, face) = crate::panels::character::shown_font(app, &s);
    let sample = sample_text(app);
    let out = show_picker(app, ui, tl!("Font Family"), family.clone().map_or(Mixed::Mixed, Mixed::Same), sample.as_deref());
    if out.picked.is_some() && crate::panels::character::check_panel_preview_text_range(app).is_err() {
        return;
    }
    apply_preview(app, out.edit.response.id, out.preview, out.preview_style.as_deref());
    let style = out.picked_style;
    let field = out.edit.response.rect;
    let mut applied = false;
    for event in out.edit.events {
        applied = true;
        if list_open(ui.ctx(), field) {
            apply_family(app, event, style.clone());
        } else {
            app.font_step(|app| apply_family(app, event, style.clone()));
        }
    }
    // A style row of the family the field shows sets no new family value.
    if !applied && let (Some(family), Some(style)) = (out.picked, style) {
        apply_font(app, &family, Some(&style), Live::Released);
    }
    let styles = crate::panels::character::style_choices(app, &s);
    let entries: Vec<Entry<String>> = styles.iter().map(|name| Entry::new(name.clone(), name.clone())).collect();
    let mut shown = face.clone().map_or(Mixed::Mixed, Mixed::Same);
    let select = Select::new(tl!("Style"), Bind::bound_mixed(&mut shown).policy(EditPolicy::OnCommit), &entries);
    let mut preview = Preview::Unchanged;
    let select = if app.session.prefs.font_preview { select.hover_preview(&mut preview) } else { select };
    let out = select.show(ui);
    let picked = match shown {
        Mixed::Same(style) if face.as_ref() != Some(&style) => Some(style),
        _ => None,
    };
    if picked.is_some() && crate::panels::character::check_panel_preview_text_range(app).is_err() {
        return;
    }
    // This field applies a choice when its bound style changes. The current row ends any other preview.
    let preview = match preview {
        Preview::Shows(style) if face.as_ref() == Some(&style) => Preview::Ended,
        preview => preview,
    };
    // A style chosen while the families differ leaves each frame its family.
    let params = |style: String| match &family {
        Some(family) => font_properties(family, Some(&style)),
        None => json!({"style": style}),
    };
    apply_style_preview(app, out.response.id, preview.map(params));
    if let Some(style) = picked {
        apply_properties(app, params(style), Live::Released);
    }
}

/// Sets `family` (and `style`, else the closest the family has) on the text the font fields act on, in
/// the phase of the gesture.
pub(crate) fn apply_font(app: &mut VectorcraftApp, family: &str, style: Option<&str>, phase: Live) {
    apply_properties(app, font_properties(family, style), phase);
}

/// Sets the font settings `p` on the text the font fields act on, in the phase of the gesture.
fn apply_properties(app: &mut VectorcraftApp, p: serde_json::Value, phase: Live) {
    if phase == Live::Released {
        if crate::panels::character::check_panel_preview_text_range(app).is_err() || crate::panels::character::text_editing_kept(app).is_err() {
            return;
        }
    } else {
        cancel_preview(app);
        // The interaction `live_run` previews on begins before the range is read, so the range is clamped
        // to the text the preview edits, with the typing that beginning it keeps. On an error `live_run`
        // runs no preview either.
        app.begin_interaction(PREVIEW_LABEL).ok();
    }
    let Some((cmd, params)) = style_command(app, p) else {
        app.status(vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
        return;
    };
    crate::panels::live_run(app, PREVIEW_LABEL, cmd, params, phase);
}

/// Applies a step of a family edit: a pick or an arrow step is one undo step, a wheel run previews per
/// notch and commits one step.
pub(crate) fn apply_family(app: &mut VectorcraftApp, event: EditEvent<String>, style: Option<String>) {
    if let EditEvent::Cancel { id, .. } = &event
        && !edits::removed_preview_may_commit(app, *id)
    {
        app.edit_previews.remove(id);
        app.settled_previews.remove(id);
        return;
    }
    edits::apply_event(app, &event, &EditPath::Preview, &mut |app, family, phase| apply_font(app, family, style.as_deref(), phase));
}

/// Shows or ends the live preview of the row under the pointer or the keyboard on the selected text, in
/// one interaction that leaves nothing in the history. `owner` is the picker that shows it; `style` is the
/// style of a style row, and without one the family takes the closest style it has.
pub(crate) fn apply_preview(app: &mut VectorcraftApp, owner: egui::Id, preview: Preview<String>, style: Option<&str>) {
    apply_style_preview(app, owner, preview.map(|family| font_properties(&family, style)));
}

/// Show a character-format preview from `owner` without writing an undo step.
pub(crate) fn apply_style_preview(app: &mut VectorcraftApp, owner: egui::Id, preview: Preview<serde_json::Value>) {
    match preview {
        Preview::Shows(params) => {
            if app.font_preview_owner.is_some_and(|previous| previous.widget != owner || !previous.owns(app)) {
                cancel_preview(app);
            }
            if app.font_preview_owner.is_none() {
                if crate::panels::character::text_editing_kept(app).is_err() || app.session.in_interaction() {
                    return;
                }
                if let Err(e) = app.begin_interaction(PREVIEW_LABEL) {
                    app.status(e);
                    return;
                }
            }
            let Some((document, interaction)) = app.session.active().and_then(|state| state.interaction.as_ref().map(|edit| (state.uid, edit.id)))
            else {
                return;
            };
            let Some((cmd, params)) = style_command(app, params) else { return };
            if let Err(e) = app.session.preview(cmd, &params) {
                app.status(e.to_string());
            }
            // A failed write also replaces the previous preview. The picker still owns the interaction it opened.
            app.font_preview_owner = Some(FontPreviewOwner { widget: owner, document, interaction, preview_count: app.session.preview_count() });
            app.sync_views();
        }
        Preview::Ended if app.font_preview_owner.is_some_and(|previous| previous.widget == owner) => cancel_preview(app),
        _ => {}
    }
}

/// Ends the preview of a picker that stopped showing (`FrameOutput::ended_previews`).
pub(crate) fn end_previews(app: &mut VectorcraftApp, ended: &[egui::Id]) {
    if app.font_preview_owner.is_some_and(|owner| ended.contains(&owner.widget)) {
        cancel_preview(app);
    }
}

/// Puts back the preview while the picker owns the last write, and clears the picker record. Fonts that
/// arrived during the preview are taken up in the next frame.
pub(crate) fn cancel_preview(app: &mut VectorcraftApp) {
    let Some(owner) = app.font_preview_owner.take() else { return };
    if owner.owns(app) {
        // No interaction left to cancel is the state this wants.
        app.session.cancel_interaction().ok();
        app.sync_views();
    }
    if let Some(ctx) = &app.ui_ctx {
        app.wake_waiting_fonts(ctx);
    }
}

/// Commands that can change the editing target close the picker before settling the preview's interaction.
pub(crate) fn dismiss_preview(app: &mut VectorcraftApp) {
    if app.font_preview_owner.is_none() {
        return;
    }
    cancel_preview(app);
    if let Some(ctx) = &app.ui_ctx {
        craft::ui::runtime::overlay::close_popups(ctx);
    }
}

/// The families the type in `doc` is set in, lowercase and by the name the menu lists them under
/// ([`vectorcraft_text::FontDb::canonical`]): the runs of every text object in the layers, symbols,
/// patterns, graph designs and stored scatter brushes, hidden, locked and masked ones included, with
/// a composite font named as such. A pattern being edited is read from its editing layer only. Each
/// run's family is looked up with its style, so a family and style split from a PostScript name
/// (`Honoka`, `Mincho`) find the installed font of that name. Styles no type uses are left out.
fn document_families(db: &vectorcraft_text::FontDb, doc: &vectorcraft_doc::Document) -> HashSet<String> {
    // Each family and style once, so a document with many runs in a few fonts looks each one up
    // once.
    let mut named: HashMap<String, HashSet<String>> = HashMap::new();
    let mut add = |n: &vectorcraft_doc::Node| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            for r in &t.runs {
                let (family, style) = (&r.style.font_family, &r.style.font_style);
                match named.get_mut(family) {
                    Some(styles) => {
                        if !styles.contains(style) {
                            styles.insert(style.clone());
                        }
                    }
                    None => {
                        named.insert(family.clone(), HashSet::from([style.clone()]));
                    }
                }
            }
        }
    };
    let editing = doc.pattern_edit.as_ref().map(|e| e.pattern.as_str());
    let patterns = doc.patterns.iter().filter(|p| Some(p.name.as_str()) != editing).flat_map(|p| p.art.iter().map(|a| &**a));
    let designs = doc.graph_designs.iter().map(|g| &*g.art);
    for n in doc.layers.iter().map(|l| &**l).chain(doc.symbols.iter().map(|s| &*s.art)).chain(patterns).chain(designs) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut add);
    }
    // A scatter brush draws copies of its art's type along a stroke; art and pattern brushes drop
    // type when they bend their art. Malformed library entries are skipped.
    let brushes = doc.unknown.get(vectorcraft_brush::DOC_KEY).map(vectorcraft_brush::parse_library).unwrap_or_default();
    for b in &brushes {
        if let vectorcraft_brush::BrushKind::Scatter(s) = &b.kind {
            vectorcraft_doc::swatches::walk_with_masks(&s.art, &mut add);
        }
    }
    named.iter().flat_map(|(f, styles)| styles.iter().map(move |s| db.canonical(f, s).0.to_lowercase())).collect()
}

/// The families the Document filter lists, sorted: those of the active document (the one a running
/// interaction shows), found again only when the document, its version or the font list changed. The
/// names are lowercase ([`document_families`]), so the filter matches them ignoring case.
pub(crate) fn document_family_set(app: &mut VectorcraftApp) -> Arc<[String]> {
    let db = FontDb::global();
    let Some(state) = app.session.active() else { return Arc::from(Vec::new()) };
    let doc = state.interaction.as_ref().map_or(&state.doc, |interaction| &interaction.doc);
    let key = FontsKey { uid: state.uid, doc: Arc::downgrade(doc), generation: db.generation() };
    if let Some((held, families)) = &app.canvas.document_families
        && *held == key
    {
        return families.clone();
    }
    let mut names: Vec<String> = document_families(db, doc).into_iter().collect();
    names.sort_unstable();
    let families: Arc<[String]> = Arc::from(names);
    app.canvas.document_families = Some((key, families.clone()));
    families
}

/// The families the Recently Added filter lists, newest first: those `FontDb` dates within
/// [`vectorcraft_text::RECENTLY_ADDED_WITHIN`] before `now`, found again only when the font list
/// changed, `now` reached the instant the list may change at, or the clock went back before the time
/// the list was found for.
pub(crate) fn recently_added_set(app: &mut VectorcraftApp, now: SystemTime) -> Arc<[String]> {
    let db = FontDb::global();
    let generation = db.generation();
    if let Some((held, asked, families, recheck_at)) = &app.canvas.recently_added
        && *held == generation
        && *asked <= now
        && recheck_at.is_none_or(|at| now < at)
    {
        return families.clone();
    }
    let list = db.recently_added(now);
    let families: Arc<[String]> = Arc::from(list.families);
    app.canvas.recently_added = Some((generation, now, families.clone(), list.recheck_at));
    families
}

#[cfg(test)]
thread_local! {
    static SAMPLE_DB_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SAMPLE_COVERAGE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn sample_db_face(db: &FontDb, family: &str, style: &str) -> Option<Arc<FontFace>> {
    #[cfg(test)]
    SAMPLE_DB_LOOKUPS.with(|count| count.set(count.get() + 1));
    db.face(family, style)
}

/// Chooses custom sample text using the document face's coverage. The visible row keeps the
/// result of its job and asks again only when the font database or requested text changes.
pub(crate) fn covered_sample<'a>(row: &mut impl Remember, family: &str, style: &str, text: Option<&'a str>) -> Option<&'a str> {
    let text = text.filter(|text| !text.trim().is_empty())?;
    let db = FontDb::global();
    let key = (db.generation(), family, style, text);
    let result = row.pending(key, || {
        let (family, style, text) = (family.to_owned(), style.to_owned(), text.to_owned());
        Job::new(move |_, _| Ok::<_, ()>(sample_covers(sample_db_face(db, &family, &style).as_deref(), &text)))
    });
    matches!(result, Pending::Ready(true)).then_some(text)
}

/// Does `text` show something other than white space, and does `face` draw all of it? The sample is
/// painted in the face with a glyph for the first character of each grapheme cluster, so every
/// character but a mark needs its own glyph, and so does a mark that starts the text. Another mark can
/// be drawn with its composed letter.
fn sample_covers(face: Option<&FontFace>, text: &str) -> bool {
    #[cfg(test)]
    SAMPLE_COVERAGE_CHECKS.with(|count| count.set(count.get() + 1));
    face.is_some_and(|face| {
        drawn_chars(text, Digits::Default).any(|c| !c.is_whitespace())
            && text.trim_start().chars().next().is_some_and(|c| face.covers(c))
            && text.chars().all(|c| c.is_whitespace() || vectorcraft_text::is_mark(c) || face.covers(c))
            && vectorcraft_text::undrawn_chars(Some(face), text, &CharStyle::default()).iter().all(|c| c.is_whitespace())
    })
}

fn sample_face_bytes(face: &FontFace) -> FaceBytes {
    FaceBytes::new(Arc::from(face.file_data()), face.face_index()).coords(face.variations().iter().copied())
}

/// A sample of `text` approved by [`covered_sample`], or the generic sample, set in `family`'s
/// `style`. Its glyphs are centered and clipped to `rect`, on white paper or in the interface's text
/// colour. Nothing is painted until the face is ready.
pub(crate) fn paint_family_sample(cx: &ContentPainterCx, rect: Rect, family: &str, style: &str, text: Option<&str>, on_white: bool) {
    let db = FontDb::global();
    let catalog = db.catalog();
    let state = match catalog.resolve(family, style) {
        Some((face, _)) => cx.document_face(&format!("font-sample/{}/{}", face.family, face.style), || {
            let catalog = Arc::clone(catalog);
            move || {
                let data = catalog.load(&face).ok()?;
                Some(FaceBytes::new(data.bytes, data.index).coords(face.variations.iter().copied()))
            }
        }),
        None => cx.document_face(&format!("font-sample/fallback/{}/{family}/{style}", db.generation()), || {
            let (family, style) = (family.to_owned(), style.to_owned());
            move || sample_db_face(db, &family, &style).as_deref().map(sample_face_bytes)
        }),
    };
    let FaceState::Ready(font) = state else { return };
    let text = text.unwrap_or(FALLBACK_SAMPLE);
    let area = if on_white {
        let paper = rect.shrink2(vec2(0.0, PAPER_INSET));
        if paper.is_positive() {
            cx.painter.rect_filled(paper, 2.0, SAMPLE_PAPER);
        }
        paper
    } else {
        rect
    };
    let pad = if on_white { PAPER_PAD } else { 0.0 };
    let color = DataColor::new(if on_white { Color32::BLACK } else { cx.ink() });
    let runs = [DocRun::new(text, font, area.height() * SAMPLE_SCALE, color)];
    let layout = cx.layout(&DocText { wrap: Some((area.width() - pad).max(0.0)), ..DocText::new(&runs).elide() });
    // The glyphs, not the face's line box, are centered: a face with a tall ascent or a deep descent sets its baseline
    // far from the middle of its line box. Text with no ink is centered by its line box.
    let ink = layout.galley.mesh_bounds;
    let middle = if ink.is_positive() { ink.center().y } else { layout.galley.size().y / 2.0 };
    let at = egui::pos2(area.left() + pad, area.center().y - middle);
    cx.painter.with_clip_rect(area).galley(at, layout.galley.clone(), color.0);
}

/// A menu row's sample of `family` in its regular style; two samples of one family and paper are equal.
pub(crate) fn menu_sample(family: &str, on_white: bool) -> FacePaint {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (family, on_white).hash(&mut hasher);
    let family = family.to_owned();
    FacePaint::new(hasher.finish(), move |cx, rect| paint_family_sample(cx, rect, &family, "Regular", None, on_white))
}

/// The font properties the picker applies to the text it targets.
fn font_properties(family: &str, style: Option<&str>) -> serde_json::Value {
    let mut p = json!({"font": family});
    if let Some(s) = style {
        p["style"] = json!(s);
    }
    p
}

fn style_command(app: &VectorcraftApp, mut p: serde_json::Value) -> Option<(&'static str, serde_json::Value)> {
    // After Select All in threaded text: every frame of the story.
    if let Some(first) = crate::panels::character::text_story(app).and_then(|story| story.first().copied()) {
        p["id"] = json!(first.0);
        p["story"] = json!(true);
        p[TYPE_SELECTION] = json!(true);
        return Some(("text.setRangeStyle", p));
    }
    // The range in the text the command edits: a preview runs on the document the interaction began
    // with, not on the one an earlier preview reflowed.
    match crate::panels::character::text_editing_for_preview(app) {
        Some((id, a, b)) => {
            p["id"] = json!(id.0);
            p[TYPE_SELECTION] = json!(true);
            if b > a {
                p["start"] = json!(a);
                p["end"] = json!(b);
            }
            Some(("text.setRangeStyle", p))
        }
        None if crate::panels::character::text_editing_shown(app).is_some() => None,
        None if crate::panels::character::sets_new_type(app) => Some(("text.newTypeStyle", p)),
        None => {
            // With the Selection tool: every frame of each selected story.
            crate::panels::character::target_selected_stories(app, &mut p);
            Some(("text.setStyle", p))
        }
    }
}

/// The text the menus sample: the first line of [`selected_text`] that is not blank, at most a dozen characters.
pub(crate) fn sample_text(app: &VectorcraftApp) -> Option<String> {
    let text = selected_text(app)?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(12).collect())
}

/// The most characters [`selected_text`] copies.
const SELECTED_CHARS: usize = 4096;

/// The first [`SELECTED_CHARS`] of the Type tool's selected characters, else of the first text object that is selected
/// or in a selected group. While a preview shows, the characters come from the text it edits, so what is drawn from
/// them does not follow the preview's reflow.
pub(crate) fn selected_text(app: &VectorcraftApp) -> Option<String> {
    let doc = crate::panels::character::preview_base(app)?;
    let (node, range) = match crate::panels::character::text_editing_for_preview(app) {
        Some((id, a, b)) if b > a => (doc.node(id)?, a..b),
        _ => (crate::panels::character::first_selected_text_node_in(doc, &app.session.active()?.selection)?, 0..usize::MAX),
    };
    let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { return None };
    let mut offset = 0;
    let mut copied = String::new();
    let mut left = SELECTED_CHARS;
    for run in &text.runs {
        let end = offset + run.text.len();
        if left == 0 || offset >= range.end {
            break;
        }
        let part = run.text.get(range.start.clamp(offset, end) - offset..range.end.clamp(offset, end) - offset)?;
        for c in part.chars().take(left) {
            copied.push(c);
            left -= 1;
        }
        offset = end;
    }
    Some(copied)
}

#[cfg(test)]
mod tests;
