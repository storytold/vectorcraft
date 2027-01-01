//! Swatches panel: a row of the proxy, the find field and the view buttons, Recent Colors (hidden by
//! the panel menu's Show Recent Colors), thumbnail grid or list, color groups inline (each folder row followed by
//! its swatches; as folders to open with the panel menu's Open Swatch Color Groups as Folders), None/Registration first, footer and panel menu. The browser, its selection rules and its keyboard are the framework's
//! [`SwatchesPanel`]; this file feeds it the document's swatches and runs what it reports.
//!
//! Swatches drag to reorder, into and out of colour groups (`swatch.move`) and onto art (the active
//! proxy's paint command with the object's id) and onto the Gradient panel's ramp; a Fill/Stroke
//! proxy or the Gradient panel's thumbnail dropped on the panel becomes a swatch (`swatch.new`).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use craft::behavior::{EditEvent, IconId, Selection};
use craft::color_ui::palette::{SwatchColor, SwatchEntry, SwatchGroup, SwatchKind, SwatchPaint};
use craft::color_ui::ui::{SwatchEdit, SwatchKey, SwatchesPanel, SwatchesState};
use craft::theme::Srgba;
use craft::ui::buttons::IconButton;
use craft::ui::choice::SwatchFace;
use craft::ui::contract::{Bind, DropPlace, ListDrag, MemoProps, Pad, PadEdges, PopupKind, SelectMode};
use craft::ui::contract::{Entry, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Text;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::patterns::presets::{PresetEvent, PresetState, PresetView, ThumbInfo};
use craft::ui::primitives::{ContentPainterCx, Glyph, IconSpec, PaintShape, StrokeWidth};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::sections::{FooterAction, FooterBar, FooterOutput};
use craft::ui::style::{DataColor, UiTokens};
use craft::ui::tile_grid::TileZoom;
use egui::{Color32, Painter, Rect, Response, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::{Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, GradientKind, Paint, Swatch};
use vectorcraft_doc::pattern::PatternDef;
use vectorcraft_doc::{ColorMode, Document, Node, inks};
use vectorcraft_engine::cmd::clipboard::{ArtLookup, ArtResources};

use super::color::printable_paint;
use super::library_panel::{self, LibraryKind};
use super::memo::Memo;
use super::{active_paint, color_json, proxy_cmd};
use crate::VectorcraftApp;
use crate::color_fields;
use crate::panel_drag::PanelDrag;

mod actions;
mod dnd;
mod index {
    pub use vectorcraft_ui_dialogs::panels::swatches::index::*;
}
mod libraries;

#[cfg(test)]
use actions::{deletable, delete, mergeable, new_swatch, selected_group};
pub(crate) use actions::{menu_rows, menu_states, popup_menu_rows, run};
pub(crate) use dnd::{DragStart, HeldRows, follow, follow_drag};
use index::{IndexCache, SwatchIndex};
pub(crate) use libraries::{
    DOCUMENT_SWATCHES, SwatchLibraries, USER_SLOT, colour_libraries, library_entries, limit_key, limit_name, load_library, open_library,
    other_library, user_library, window_menu,
};

/// View modes of the swatch list (and of the library panels: `ui.libraryPanel {view}`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum View {
    SmallThumb,
    #[default]
    MediumThumb,
    LargeThumb,
    SmallList,
    LargeList,
}

impl View {
    pub(crate) const ALL: [(View, &'static str); 5] = [
        (View::SmallThumb, "Small Thumbnail View"),
        (View::MediumThumb, "Medium Thumbnail View"),
        (View::LargeThumb, "Large Thumbnail View"),
        (View::SmallList, "Small List View"),
        (View::LargeList, "Large List View"),
    ];
    /// The browser's view and thumbnail zoom this mode stands for: thumbnails of about 12, 16 and 32 points on the
    /// 48-point large thumbnail, the 11, 15.5 and 30 point tiles of production.
    pub(crate) fn preset(self) -> (PresetView, f64) {
        match self {
            View::SmallThumb => (PresetView::Grid, 0.25),
            View::MediumThumb => (PresetView::Grid, 1.0 / 3.0),
            View::LargeThumb => (PresetView::Grid, 2.0 / 3.0),
            View::SmallList => (PresetView::List, 0.5),
            View::LargeList => (PresetView::List, 1.0),
        }
    }

    /// The Swatches panel's zoom range: from the Small Thumbnail View's zoom up to five times the large thumbnail, with
    /// the Medium Thumbnail View's zoom as its default, so every view's zoom is inside it.
    pub(crate) fn thumb_range() -> TileZoom {
        TileZoom::bounded(View::SmallThumb.preset().1, 5.0, 1.0 / 12.0, View::MediumThumb.preset().1)
    }
}

/// Swatch-kind filter (Show Swatch Kinds menu).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    All,
    Color,
    Gradient,
    Pattern,
    Groups,
}

impl Kind {
    const ALL: [(Kind, &'static str); 5] = [
        (Kind::All, "Show All Swatches"),
        (Kind::Color, "Show Color Swatches"),
        (Kind::Gradient, "Show Gradient Swatches"),
        (Kind::Pattern, "Show Pattern Swatches"),
        (Kind::Groups, "Show Color Groups"),
    ];
    /// Does a swatch with `paint` (in a group or not) pass the filter?
    pub fn accepts(self, paint: &Paint, in_group: bool) -> bool {
        match self {
            Kind::All => true,
            Kind::Color => matches!(paint, Paint::Solid { .. } | Paint::None),
            Kind::Gradient => matches!(paint, Paint::Gradient(_)),
            Kind::Pattern => matches!(paint, Paint::Pattern { .. }),
            Kind::Groups => in_group,
        }
    }
}

/// The document, its reverts ([`vectorcraft_engine::DocState::reverts`]) and the art selected in it, which the panel's
/// selection follows.
type SelectedArt = ((u64, u64), Vec<u64>);

#[derive(Clone, Debug)]
struct OpenGroup {
    document: (u64, u64),
    name: String,
    root_filter: String,
    root_focus: Option<egui::Id>,
    take_focus: bool,
}

#[derive(Clone, Debug, Default)]
struct GroupNavigation {
    open: Option<OpenGroup>,
    root_focus: Option<egui::Id>,
}

impl GroupNavigation {
    fn close(&mut self, filter: &mut String) {
        if let Some(folder) = self.open.take() {
            *filter = folder.root_filter;
            self.root_focus = folder.root_focus;
        }
    }

    fn group_changed(&mut self, document: (u64, u64), filter: &mut String, old: &str, new: Option<&str>) {
        if let Some(folder) = self.open.as_mut().filter(|folder| folder.document == document && folder.name == old) {
            if let Some(new) = new {
                if folder.name != new {
                    folder.name = new.to_owned();
                    folder.root_focus = None;
                }
            } else {
                self.close(filter);
                self.root_focus = None;
            }
        }
    }
}

/// What the panel keeps between passes (`UiState::swatches_panel`): the framework's state (browser view, open
/// groups, the selected rows), the swatch kept lit for the active paint, what the last pass saw and the panel's own
/// switches.
#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    /// The framework's panel state; its `selection` holds the selected groups and swatches by name.
    pub(crate) state: SwatchesState,
    /// The Show Swatch Kinds filter.
    pub(crate) kind: Kind,
    /// Whether the find field shows (the panel menu's Show Find Field).
    pub(crate) show_find: bool,
    /// The view last applied to the browser, so a view command and the browser's own toolbar do not fight.
    view: Option<View>,
    navigation: GroupNavigation,
    /// The paints new art gets and the swatch lit for them ([`Model::kept`]).
    kept: Option<(String, Option<String>)>,
    /// The art and the active swatch the last pass saw ([`Model::focus`]).
    seen: Option<(Option<SelectedArt>, Option<String>)>,
    /// The rows of the last drag from the list (as it started) and what its last check found
    /// ([`dnd::follow`]).
    drag: Option<(Arc<HeldRows>, HeldRows)>,
    /// The swatch and color group names of the last document asked for ([`Model::index`]).
    index: IndexCache,
}

impl Model {
    fn art(app: &VectorcraftApp) -> Option<SelectedArt> {
        app.session.active().map(|st| ((st.uid, st.reverts), st.selection.objects.iter().map(|id| id.0).collect()))
    }

    fn same_art(app: &VectorcraftApp, last: &Option<SelectedArt>) -> bool {
        match (app.session.active(), last) {
            (Some(st), Some((document, ids))) => {
                (st.uid, st.reverts) == *document && st.selection.objects.iter().map(|id| id.0).eq(ids.iter().copied())
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// The selected names, in click order, whether they are groups or swatches.
    pub(crate) fn names(&self) -> Vec<String> {
        self.state.selection.items.iter().map(|k| name_of(k).to_string()).collect()
    }

    /// Selects the swatches `names` (the copies a duplicate made, the unused ones).
    pub(crate) fn set_swatches(&mut self, names: Vec<String>) {
        let keys: Vec<SwatchKey> = names.into_iter().map(SwatchKey::Swatch).collect();
        self.state.selection = Selection::new(keys.clone(), keys.last().cloned(), keys.first().cloned());
    }

    /// Whether the selection is still the one the panel showed last: neither another document nor other art has been
    /// selected since, and File › Revert has not replaced the document, which [`Model::focus`] clears it for on the next
    /// pass.
    fn selection_is_current(&self, app: &VectorcraftApp) -> bool {
        self.seen.as_ref().is_none_or(|(last, _)| Self::same_art(app, last))
    }

    /// The swatch highlighted for the active paint (`active`): with art selected, its swatch; once the art is
    /// deselected, still that swatch, until another document shows or the paints for new art change (a swatch or
    /// colour picked with nothing selected). Deselecting doesn't jump to the swatch of the paint new art gets (White).
    fn kept(&mut self, app: &VectorcraftApp, active: Option<String>) -> Option<String> {
        let Some(st) = app.session.active() else { return active };
        let p = &app.session.paint;
        let defaults = format!("{}|{:?}|{:?}|{}", st.uid, p.fill, p.stroke, app.session.fill_active);
        if !st.selection.objects.is_empty() {
            self.kept = Some((defaults, active.clone()));
            return active;
        }
        match &self.kept {
            Some((d, kept)) if *d == defaults => kept.clone(),
            Some(_) => {
                self.kept = None;
                active
            }
            None => active,
        }
    }

    /// The swatch the browser scrolls to this pass, once: the active paint's swatch when it changed, or when other art
    /// was selected. Selecting other art also clears the panel's own selection, so its swatch is the one highlighted.
    fn focus(&mut self, app: &VectorcraftApp, active: Option<&str>) -> Option<String> {
        let reselected = !self.selection_is_current(app);
        if reselected {
            self.state.selection = Selection::default();
        }
        let changed = reselected || self.seen.as_ref().is_none_or(|(_, swatch)| swatch.as_deref() != active);
        if changed {
            self.seen = Some((Self::art(app), active.map(str::to_string)));
        }
        active.filter(|_| changed).map(str::to_string)
    }

    /// The names of `d`'s swatches and color groups, built again only when they change ([`IndexCache::get`]).
    fn index(&self, d: &Document) -> Arc<SwatchIndex> {
        self.index.get(d)
    }

    /// The selected row `old` becomes `new`, or leaves the selection with `None`; the lead and the anchor follow.
    fn replace(&mut self, old: &SwatchKey, new: Option<&SwatchKey>) {
        let s = &mut self.state.selection;
        match new {
            Some(new) => s.items.iter_mut().filter(|k| *k == old).for_each(|k| k.clone_from(new)),
            None => s.items.retain(|k| k != old),
        }
        for k in [&mut s.lead, &mut s.anchor] {
            if k.as_ref() == Some(old) {
                *k = new.cloned();
            }
        }
    }
}

/// The Swatches panel's settings in a Fill/Stroke chip pop-up ([`super::popup_view`]): its view, open groups, find
/// field, search text and Show Swatch Kinds filter. The selection is the panel's, which the commands act on.
#[derive(Clone, Debug, Default)]
pub(crate) struct PopupView {
    view: View,
    applied: Option<View>,
    browser: PresetState<SwatchKey>,
    kind: Kind,
    show_find: bool,
    navigation: GroupNavigation,
}

impl PopupView {
    /// Exchanges the settings with the panel's, its `view` and those of its `model`.
    pub(crate) fn exchange(&mut self, view: &mut View, model: &mut Model) {
        std::mem::swap(&mut self.view, view);
        std::mem::swap(&mut self.applied, &mut model.view);
        std::mem::swap(&mut self.browser, &mut model.state.browser);
        std::mem::swap(&mut self.kind, &mut model.kind);
        std::mem::swap(&mut self.show_find, &mut model.show_find);
        std::mem::swap(&mut self.navigation, &mut model.navigation);
    }
}

/// The panel's browser settings and the selection, which a paint chip popover can change, without its document caches.
#[derive(MemoProps)]
pub(crate) struct BodyInputs {
    view: PresetView,
    zoom: f64,
    toggled: Vec<(bool, String)>,
    filter: String,
    selected: Vec<SwatchKey>,
    lead: Option<SwatchKey>,
    anchor: Option<SwatchKey>,
    rename: Option<SwatchKey>,
    #[memo_props(hash = "the Show Swatch Kinds filter")]
    kind: Kind,
    show_find: bool,
    /// Whether color groups open as folders (the panel menu's Open Swatch Color Groups as Folders).
    folders: bool,
    open_group: Option<String>,
    focus: (bool, Option<egui::Id>),
}

impl BodyInputs {
    pub(crate) fn of(app: &VectorcraftApp) -> Self {
        let model = &app.ui.swatches_panel;
        let state = &model.state;
        let browser = &state.browser;
        let mut toggled: Vec<_> = browser.toggled.iter().map(|key| (matches!(key, SwatchKey::Group(_)), name_of(key).to_owned())).collect();
        toggled.sort_unstable();
        Self {
            view: browser.view,
            zoom: browser.zoom,
            toggled,
            filter: browser.filter.clone(),
            selected: state.selection.items.clone(),
            lead: state.selection.lead.clone(),
            anchor: state.selection.anchor.clone(),
            rename: state.rename.clone(),
            kind: model.kind,
            show_find: model.show_find,
            folders: app.session.prefs.swatch_group_folders,
            open_group: model.navigation.open.as_ref().map(|folder| folder.name.clone()),
            focus: (model.navigation.open.as_ref().is_some_and(|folder| folder.take_focus), model.navigation.root_focus),
        }
    }
}

fn name_of(key: &SwatchKey) -> &str {
    match key {
        SwatchKey::Group(n) | SwatchKey::Swatch(n) => n,
        _ => "",
    }
}

/// The swatches and colour groups selected in the panel, in click order, without names that no longer exist
/// (deleted, renamed or undone).
pub(crate) fn selected(app: &VectorcraftApp) -> Vec<String> {
    if app.ui.swatches_panel.state.selection.items.is_empty() {
        return vec![];
    }
    selected_in(app, &app.ui.swatches_panel, &index_of(app))
}

/// Selects the swatches `names` of the active document ([`Model::set_swatches`]), also when the last pass of the panel saw
/// another document or other art, or the panel has not been shown.
pub(crate) fn select_swatches(app: &mut VectorcraftApp, names: Vec<String>) {
    let art = Model::art(app);
    let model = &mut app.ui.swatches_panel;
    let swatch = model.seen.take().and_then(|(_, swatch)| swatch);
    model.seen = Some((art, swatch));
    model.set_swatches(names);
}

/// The names of the active document ([`Model::index`]); an empty index without a document.
pub(crate) fn index_of(app: &VectorcraftApp) -> Arc<SwatchIndex> {
    app.session.active().map_or_else(Default::default, |st| app.ui.swatches_panel.index(&st.doc))
}

/// The swatches and color groups selected in `model`, as [`selected`] reads them from the app's panel, looked up in
/// `index`, the active document's names.
fn selected_in(app: &VectorcraftApp, model: &Model, index: &SwatchIndex) -> Vec<String> {
    let Some(st) = app.session.active() else { return vec![] };
    let mut names = model.names();
    names.retain(|n| n == REGISTRATION || index.name_taken(&st.doc, n));
    names
}

/// Keeps [`vectorcraft_engine::DocState::selected_swatches`] current before a command or a script runs: the selected
/// swatches and those of the selected color groups in the active document, and none in the others. A selection the
/// next pass clears ([`Model::selection_is_current`]) counts as none. A script drops an open dialog's preview before it
/// runs, so the groups' swatches are those of the document beneath the preview.
pub(crate) fn remember_selection(app: &mut VectorcraftApp) {
    let mut names = BTreeSet::new();
    let model = &app.ui.swatches_panel;
    if let Some(st) = app.session.active()
        && !model.state.selection.items.is_empty()
        && model.selection_is_current(app)
    {
        let mut groups = BTreeSet::new();
        for key in &model.state.selection.items {
            match key {
                SwatchKey::Swatch(name) => {
                    names.insert(name.clone());
                }
                SwatchKey::Group(name) => {
                    groups.insert(name.as_str());
                }
                _ => {}
            }
        }
        if !groups.is_empty() {
            let doc = st.interaction.as_ref().map_or(&st.doc, |it| &it.doc);
            names.extend(
                doc.swatch_groups.iter().filter(|g| groups.contains(g.name.as_str())).flat_map(|g| g.swatches.iter().map(|w| w.name.clone())),
            );
        }
    }
    let active = app.session.active().map(|st| st.uid);
    let stale: Vec<u64> = app.session.documents().iter().filter(|st| !st.selected_swatches.is_empty()).map(|st| st.uid).collect();
    for uid in stale {
        if let Some(st) = app.session.document_mut(uid) {
            st.selected_swatches.clear();
        }
    }
    if let Some(st) = active.and_then(|uid| app.session.document_mut(uid)) {
        st.selected_swatches = names;
    }
}

/// The names the panel highlights: `sel` plus the swatches of selected colour groups (clicking a folder selects the
/// whole group).
fn highlighted(d: &Document, index: &SwatchIndex, sel: &[String]) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = sel.iter().cloned().collect();
    let mut seen = BTreeSet::new();
    for name in sel {
        if !seen.insert(name.as_str()) {
            continue;
        }
        for g in index.groups(d, name) {
            out.extend(g.swatches.iter().map(|w| w.name.clone()));
        }
    }
    out
}

/// The `swatch`'s paint as the panel shows it, and whether it is global and spot. A tint swatch shows its base's kind;
/// a spot colour shows the colour its art shows (a Lab one's CMYK equivalent when the Spot Colors options use those).
/// `index` holds the names of `d`.
pub(crate) fn shown(d: &Document, index: &SwatchIndex, s: &Swatch) -> (Paint, bool, bool) {
    let (paint, global, spot) = shown_paint(d, index, s);
    (paint.into_owned(), global, spot)
}

/// Borrow the stored paint unless the displayed spot color needs conversion.
fn shown_paint<'a>(d: &Document, index: &SwatchIndex, s: &'a Swatch) -> (Cow<'a, Paint>, bool, bool) {
    let (global, spot) = s.tint_of().and_then(|(base, _)| index.swatch(d, base)).map_or((s.global, s.spot), |b| (b.global, b.spot));
    let paint = match s.paint {
        Paint::Solid { color, swatch: None, .. } if spot => Cow::Owned(Paint::solid(d.linked_color(color, true))),
        _ => Cow::Borrowed(&s.paint),
    };
    (paint, global, spot)
}

fn swatch_color(c: &Color) -> SwatchColor {
    match *c {
        Color::Rgb { r, g, b } => SwatchColor::Rgb([r, g, b]),
        Color::Cmyk { c, m, y, k } => SwatchColor::Cmyk([c, m, y, k]),
        Color::Gray { k } => SwatchColor::Gray(k),
        Color::Lab { l, a, b } => SwatchColor::Lab([l, a, b]),
    }
}

fn entry(d: &Document, index: &SwatchIndex, s: &Swatch) -> SwatchEntry {
    let (paint, global, spot) = shown_paint(d, index, s);
    let held = match paint.as_ref() {
        Paint::Solid { color, .. } => match s.tint_of() {
            Some((base, tint)) => SwatchPaint::Tint { base: base.to_string(), tint, color: swatch_color(color) },
            None => SwatchPaint::Color(swatch_color(color)),
        },
        Paint::Gradient(_) => SwatchPaint::Gradient,
        Paint::Pattern { .. } => SwatchPaint::Pattern,
        Paint::None => SwatchPaint::None,
    };
    let mut e = SwatchEntry::with_paint(s.name.clone(), held);
    e.kind = if spot {
        SwatchKind::Spot
    } else if global {
        SwatchKind::Global
    } else {
        SwatchKind::Process
    };
    e
}

fn registration_entry() -> SwatchEntry {
    let mut e = SwatchEntry::with_paint(REGISTRATION, SwatchPaint::Color(SwatchColor::Cmyk([1.0; 4])));
    e.kind = SwatchKind::Registration;
    e
}

/// The panel's groups for the kind filter and the find field's `query` (a case-insensitive name match; a colour
/// group whose name matches shows all its swatches). The first group holds the swatches outside any colour group:
/// None first, then Registration, then the rest (the reference app's order). `index` holds the active document's names.
fn groups(app: &VectorcraftApp, index: &SwatchIndex, kind: Kind, query: &str) -> Vec<SwatchGroup> {
    let Some(st) = app.session.active() else { return vec![] };
    let d = &st.doc;
    let q = query.trim().to_lowercase();
    let localized = crate::i18n::current() != crate::i18n::Lang::EN;
    let found =
        |n: &str, group: bool| q.is_empty() || n.to_lowercase().contains(&q) || (localized && localized_name(n, group).to_lowercase().contains(&q));
    let mut top = vec![];
    let (specials, rest): (Vec<_>, Vec<_>) = d.swatches.iter().partition(|s| s.paint.is_none());
    top.extend(specials.iter().filter(|s| kind.accepts(&s.paint, false) && found(&s.name, false)).map(|s| entry(d, index, s)));
    if matches!(kind, Kind::All | Kind::Color) && found(REGISTRATION, false) {
        top.push(registration_entry());
    }
    top.extend(rest.iter().filter(|s| kind.accepts(&s.paint, false) && found(&s.name, false)).map(|s| entry(d, index, s)));
    // PLAN: assumed the panel shows the first group, named "", without a folder header (the ungrouped swatches).
    let mut out = vec![SwatchGroup { name: String::new(), entries: top }];
    for g in &d.swatch_groups {
        let all = found(&g.name, true);
        let items: Vec<_> = g.swatches.iter().filter(|s| kind.accepts(&s.paint, true) && (all || found(&s.name, false))).collect();
        // Empty groups show only among all swatches or groups, and when the find field names them.
        if items.is_empty() && !(all && matches!(kind, Kind::Groups | Kind::All)) {
            continue;
        }
        out.push(SwatchGroup { name: g.name.clone(), entries: items.into_iter().map(|s| entry(d, index, s)).collect() });
    }
    out
}

/// Translate a name from the shipped default palette's catalog, as the Swatches panel did before the shared browser.
/// Groups and swatches store names without a separate built-in identity, so names of the same kind that match the
/// shipped names receive the same label. The two built-in group names are only translated for groups.
fn localized_name(name: &str, group: bool) -> &str {
    if group == matches!(name, "Grays" | "Brights") { crate::i18n::t_name("swatch", name) } else { name }
}

/// The translated presentation names of the built-in swatches and groups. All stored keys remain the document's names.
fn localized_labels(groups: &[SwatchGroup]) -> BTreeMap<SwatchKey, String> {
    if crate::i18n::current() == crate::i18n::Lang::EN {
        return BTreeMap::new();
    }
    let translated = |name: &str, group| {
        let label = localized_name(name, group);
        (label != name).then(|| label.to_owned())
    };
    let mut labels = BTreeMap::new();
    for group in groups {
        if let Some(label) = translated(&group.name, true) {
            labels.insert(SwatchKey::Group(group.name.clone()), label);
        }
        for entry in &group.entries {
            if let Some(label) = translated(&entry.name, false) {
                labels.insert(SwatchKey::Swatch(entry.name.clone()), label);
            }
        }
    }
    labels
}

/// The swatch the active paint comes from ([`swatch_of`]); nothing for selected images.
fn active_swatch(app: &VectorcraftApp) -> Option<String> {
    // Images and placed files have no fill or stroke: no swatch (not None).
    let st = app.session.active()?;
    let unpainted = |id: &vectorcraft_doc::NodeId| {
        st.doc.node(*id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_) | vectorcraft_doc::NodeKind::PlacedDocument(_)))
    };
    if !st.selection.objects.is_empty() && st.selection.objects.iter().all(unpainted) {
        return None;
    }
    swatch_of(&st.doc, &active_paint(app))
}

/// The swatch of `d` that `paint` comes from: a linked color's global swatch (a tint's tint swatch when there is one),
/// a process color's swatch of that color (a color no swatch has: none, so text in a color of its own highlights
/// nothing), a gradient's gradient swatch, the first swatch of a pattern's pattern, or `[None]` for no paint.
pub(crate) fn swatch_of(d: &Document, paint: &Paint) -> Option<String> {
    match paint {
        Paint::Solid { swatch: Some(n), tint, .. } => {
            // At 100% the color is the global swatch itself, whatever tint swatch also holds it.
            let tint_swatch = (*tint < 1.0).then(|| d.swatches_iter().find(|w| w.tint_of() == Some((n.as_str(), *tint)))).flatten();
            Some(tint_swatch.map_or(n.clone(), |w| w.name.clone()))
        }
        // A process colour isn't linked: the swatch of that very colour.
        Paint::Solid { color, swatch: None, .. } => {
            d.swatches_iter().find(|w| matches!(w.paint, Paint::Solid { color: c, swatch: None, .. } if c == *color)).map(|w| w.name.clone())
        }
        Paint::Gradient(g) => g.swatch.clone(),
        Paint::Pattern { pattern, .. } => {
            d.swatches_iter().find(|w| matches!(&w.paint, Paint::Pattern { pattern: p, .. } if p == pattern)).map(|w| w.name.clone())
        }
        Paint::None => Some("[None]".to_string()),
    }
}

/// The paint command params that apply swatch `name` (`paint.setFill`).
fn swatch_params(d: &Document, name: &str) -> Value {
    d.swatch(name).map_or_else(|| json!({"swatch": name}), |s| params_of(name, &s.paint))
}

/// [`swatch_params`] of swatch `name` with `paint`.
fn params_of(name: &str, paint: &Paint) -> Value {
    if paint.is_none() { json!({"none": true}) } else { json!({"swatch": name}) }
}

/// Apply a clicked swatch to the active proxy (`alt`: the inactive one). An Alt-click on a color swatch with a gradient
/// stop selected recolors the stop as dropping the swatch on it does, and with a freeform gradient point selected it
/// recolors the point. A color swatch that was applied also becomes the Color Guide's base color, linked to the spot
/// color it is or is a tint of. An error goes to the status line.
fn apply(app: &mut VectorcraftApp, name: &str, alt: bool) {
    let Some(d) = app.session.active().map(|st| &st.doc) else { return };
    let mut params = swatch_params(d, name);
    let color = if name == REGISTRATION { Paint::registration().color() } else { d.swatch(name).and_then(|s| s.paint.color()) };
    let link = d.swatch_link(name);
    let recolored = match color {
        Some(c) if alt => super::gradient::recolor_selected(app, c, &params),
        _ => Ok(false),
    };
    let applied = match recolored {
        Ok(false) => {
            params["focus"] = json!(!alt);
            app.run(proxy_cmd(app, alt), params).map(drop)
        }
        Ok(true) => Ok(()),
        Err(e) => Err(e),
    };
    super::color_guide::choose_applied_base(app, applied, color, link);
}

/// Apply Recent Colors color `c` to the active proxy (`alt`: the inactive one). Once applied it also becomes the Color
/// Guide's base color. An error goes to the status line.
fn apply_recent(app: &mut VectorcraftApp, c: Color, alt: bool) {
    let applied = app.run(proxy_cmd(app, alt), json!({"color": color_json(&c), "focus": !alt}));
    super::color_guide::choose_applied_base(app, applied.map(drop), Some(c), None);
}

/// The swatches a row of the grid holds in a Fill/Stroke chip popover, which takes its width from its content.
const POPOVER_COLUMNS: u16 = 8;

/// The panel's body: a row with the proxy at its start, the find field after it and the view buttons at its end, then
/// Recent Colors, the swatches and the footer. `columns` is the grid's width in swatches where the body takes its
/// width from its content (a popover); 0 where it is given its width (the panel).
fn body(app: &mut VectorcraftApp, ui: &mut Ui, columns: u16) {
    if app.session.active().is_none() {
        super::empty_state(ui, "dc-swatches-panel", tl!("No document"), tl!("Open a document to see its swatches."));
        return;
    }
    // A drag whose rows were all replaced or removed since it started (or that started in another
    // document) is not taken.
    let held = match craft::ui::runtime::drag::active::<PanelDrag>(ui.ctx()).as_deref() {
        Some(PanelDrag::Paint { rows: Some(r), .. }) => !dnd::follow(app, r).is_empty(),
        _ => true,
    };
    // The model leaves the app while the browser borrows the document, and comes back before the events run.
    let mut model = std::mem::take(&mut app.ui.swatches_panel);
    let Some(index) = app.session.active().map(|st| model.index(&st.doc)) else {
        app.ui.swatches_panel = model;
        return;
    };
    // A folder whose document or group went away closes, and so does one left open when the preference was turned
    // off, since every color group then shows inline. Neither restores the focus the folder came from: a deleted
    // group has no row, and the inline group row is not the folder tile that focus was saved on.
    let folders = app.session.prefs.swatch_group_folders;
    if model.navigation.open.as_ref().is_some_and(|folder| {
        !folders || app.session.active().is_none_or(|st| folder.document != (st.uid, st.reverts) || !index.is_group(&st.doc, &folder.name))
    }) {
        model.navigation.close(&mut model.state.browser.filter);
        model.navigation.root_focus = None;
    }
    // The settings parked while a popover shows (the panel's, or the popover's while the panel shows) close too, so
    // turning the preference on again does not bring back a folder from before.
    if !folders {
        let parked = &mut app.ui.popup_views.swatches;
        parked.navigation.close(&mut parked.browser.filter);
        parked.navigation.root_focus = None;
    }
    let view = app.ui.swatches_view;
    if model.view != Some(view) {
        (model.state.browser.view, model.state.browser.zoom) = view.preset();
        model.view = Some(view);
    }
    let active = active_swatch(app);
    let active = model.kept(app, active);
    // A measuring run scrolls nothing and leaves the change to the run that shows the swatches.
    let focus = if super::measuring(ui) { None } else { model.focus(app, active.as_deref()) };
    let query = if model.show_find { model.state.browser.filter.clone() } else { String::new() };
    let data = groups(app, &index, model.kind, &query);
    let labels = localized_labels(&data);
    // Without a selection the swatch of the active paint is highlighted.
    let picked = model.names();
    let base = if picked.is_empty() { active.into_iter().collect() } else { picked.clone() };
    let Some(st) = app.session.active() else {
        app.ui.swatches_panel = model;
        return;
    };
    let sel_names: Vec<String> = picked.into_iter().filter(|n| n == REGISTRATION || index.name_taken(&st.doc, n)).collect();
    let revision = (st.uid, st.revision);
    let lit = highlighted(&st.doc, &index, &base);
    let doc = Arc::clone(&st.doc);
    let start = dnd::DragStart::of(st, Arc::clone(&index));
    // The row menu, the drop rules and the drag payload read the document, its reverts, the drag start and (for
    // Make Gradient) the panel's selected swatches, so the browser's rows replay while this version holds.
    let mut host_hasher = DefaultHasher::new();
    (start.version(st.revision), &sel_names).hash(&mut host_hasher);
    let host = host_hasher.finish();
    let document = st.uid;
    let reverts = st.reverts;
    let folder = model.navigation.open.as_ref().map(|folder| folder.name.as_str());
    let foot = Footer::of(app, &model, &index, held);
    let shown_app: &VectorcraftApp = app;
    let search = model.show_find;
    let state = &mut model.state;
    // The browser fills the room the footer leaves, so the footer stays in view under the swatches. The body can run
    // more than once in a pass, so each run builds its own browser. A list drag is keyed by its browser ID. Each
    // document's contents have their own browser, so rows held across File › Revert are not this list's.
    let mut footed = None;
    // The proxy and Recent Colors are drawn while the browser borrows the app; what they report runs after it.
    let show_recent = app.ui.swatches_show_recent_colors;
    let mut paired = None;
    let mut recent = None;
    let mut back = false;
    let mut took_focus = false;
    let out = Stack::new()
        .label(tl!("Swatches"))
        .fill()
        .footer(|ui, _| footed = Some(foot.show(ui)))
        .show(ui, |ui, _| {
            let start = start.clone();
            let pictures = super::picture_key();
            let thumbs = Thumbs { revision, pictures, lit: lit.clone(), doc: Arc::clone(&doc), index: Arc::clone(&index) };
            let browser = SwatchesPanel::new(&data, Bind::bound(&mut *state), Srgba::rgb(0.0, 0.0, 0.0))
                .labels(&labels)
                .thumb_range(View::thumb_range())
                .drag_payload(move |drag: &ListDrag<SwatchKey>| Some(dnd::drag_of(&start, &drag.grabbed, dragged_rows(drag))))
                .thumb(thumbs, thumb)
                .row_icons(|key| match key {
                    SwatchKey::Swatch(name) => row_icons(shown_app, &index, name),
                    _ => vec![],
                })
                .row_items(|key| row_items(shown_app, &index, &sel_names, key))
                .takes_drop::<PanelDrag>(DropPlace::Between, |drag, _| dnd::accepts(drag, document, reverts))
                .takes_drop::<PanelDrag>(DropPlace::Onto, |drag, _| dnd::accepts(drag, document, reverts))
                .host_version(host)
                .select(SelectMode::Multi)
                .select_groups(true)
                .report_invalid_renames(true)
                .search(search)
                .reveal(focus.clone().map(SwatchKey::Swatch))
                .columns(columns)
                .tools(|ui| paired = Some(super::draw_proxy(shown_app, ui)))
                .tools_at_start(true)
                .footer(None);
            // By default each color group shows its folder row followed by its swatches, every group at once.
            let browser = if folders { browser.folder_navigation(folder) } else { browser };
            // The panel menu's Show Recent Colors hides the row, which wraps at the grid's width in a popover. The
            // row has the toolbar's padding at its ends, so it starts under the proxy and over the swatches.
            let per_row = (columns > 0).then_some(usize::from(columns));
            let browser = if show_recent || folder.is_some() {
                browser.band(|ui| {
                    let row = Stack::new().pad(Pad::Control).pad_edges(PadEdges::Inline);
                    row.show(ui, |ui, _| {
                        if let Some(folder) = &model.navigation.open {
                            Row::new().show(ui, |ui, _| {
                                let button = IconButton::new(IconId::new("chevron-left")).label(tl!("Back")).tooltip(tl!("Back")).show(ui);
                                back = button.clicked();
                                if folder.take_focus {
                                    took_focus = focus::request(ui.ctx(), FocusTarget::Id(button.response.id));
                                }
                                Text::new(localized_name(&folder.name, true).to_owned()).show(ui);
                            });
                        }
                        if show_recent {
                            recent = super::recent_colors(shown_app, ui, per_row);
                        }
                    });
                })
            } else {
                browser
            };
            // The rows are scoped to the document and its reverts; the toolbar keeps its ids, so a focused Fill or
            // Stroke well keeps the focus when another document shows.
            browser.document(("swatch-rows", document, reverts, folder)).show(ui)
        })
        .inner;
    let shown = if out.as_ref().is_some_and(|out| !out.events.is_empty()) {
        if folders { navigation_keys(&data, folder) } else { shown_keys(&data) }
    } else {
        Vec::new()
    };
    if took_focus && let Some(folder) = &mut model.navigation.open {
        folder.take_focus = false;
    }
    if let Some(id) = model.navigation.root_focus
        && focus::request(ui.ctx(), FocusTarget::Id(id))
    {
        model.navigation.root_focus = None;
    }
    if back {
        model.navigation.close(&mut model.state.browser.filter);
        ui.ctx().request_repaint();
    }
    app.ui.swatches_panel = model;
    if let Some(out) = paired {
        super::run_proxy(app, &out);
    }
    // The panel gives its swatches to the active color field of another panel; a Fill or Stroke popover paints.
    let to_field = columns == 0;
    if let Some(c) = recent
        && !(to_field && color_fields::take_color(app, c))
    {
        apply_recent(app, c, super::alt_held(ui));
    }
    // The rows being dragged from the list are checked on every pass, so the footer's drop finds
    // the ones replaced since the drag started.
    if let Some(PanelDrag::Paint { rows: Some(r), .. }) = craft::ui::runtime::drag::active::<PanelDrag>(ui.ctx()).as_deref() {
        dnd::follow(app, r);
    }
    if let Some(out) = out {
        if let Some((at, _, alt)) = out.used
            && let Some(entry) = data.get(at.group).and_then(|g| g.entries.get(at.index))
        {
            let params = app.session.active().map(|st| swatch_params(&st.doc, &entry.name));
            if !(to_field && params.is_some_and(|params| color_fields::take_swatch(app, &params))) {
                apply(app, &entry.name, alt);
            }
        }
        rename_edits(app, &out.edits);
        for event in out.events {
            match event {
                PresetEvent::Select { key: SwatchKey::Group(name), .. } | PresetEvent::Activate { key: SwatchKey::Group(name), .. } if folders => {
                    open_group(app, ui, name);
                }
                PresetEvent::Reorder(EditEvent::Commit { after, .. } | EditEvent::Set { after, .. }) => {
                    let rows = shown_keys(
                        data.iter().filter(|group| !after.keys.iter().any(|key| matches!(key, SwatchKey::Group(name) if *name == group.name))),
                    );
                    dnd::on_reorder(app, &rows, &after);
                }
                _ => on_event(app, &shown, event),
            }
        }
        let doomed = actions::deletable(app, &deleted_rows(&out.edits));
        if !doomed.is_empty() {
            actions::delete(app, doomed, false);
        }
    }
    if let Some(out) = footed {
        on_footer(app, ui, foot, out);
    }
}

/// Opens color group `name` as a folder, with Open Swatch Color Groups as Folders on and no folder open yet.
fn open_group(app: &mut VectorcraftApp, ui: &Ui, name: String) {
    if let Some(st) = app.session.active()
        && app.session.prefs.swatch_group_folders
        && app.ui.swatches_panel.navigation.open.is_none()
    {
        let model = &mut app.ui.swatches_panel;
        model.navigation.open = Some(OpenGroup {
            document: (st.uid, st.reverts),
            name,
            root_filter: std::mem::take(&mut model.state.browser.filter),
            root_focus: focus::focused_rec(ui.ctx()).map(|record| record.stop.id),
            take_focus: true,
        });
        ui.ctx().request_repaint();
    }
}

/// The color group open as a folder in the active document; none while color groups show inline.
fn open_group_name(app: &VectorcraftApp) -> Option<&str> {
    if !app.session.prefs.swatch_group_folders {
        return None;
    }
    let st = app.session.active()?;
    let folder = app.ui.swatches_panel.navigation.open.as_ref()?;
    (folder.document == (st.uid, st.reverts) && index_of(app).is_group(&st.doc, &folder.name)).then_some(folder.name.as_str())
}

/// The browser's order in a single folder, or on the root that holds the ungrouped swatches and folder tiles.
fn navigation_keys(groups: &[SwatchGroup], folder: Option<&str>) -> Vec<SwatchKey> {
    let mut shown = Vec::new();
    for group in groups {
        if group.name == folder.unwrap_or_default() {
            shown.extend(group.entries.iter().map(|entry| SwatchKey::Swatch(entry.name.clone())));
        } else if folder.is_none() {
            shown.push(SwatchKey::Group(group.name.clone()));
        }
    }
    shown
}

/// The names of the swatches and color groups in the browser's delete `edits` (Delete or Backspace on its selection),
/// in the order the browser reports them. The browser leaves out a swatch whose color group it also deletes.
fn deleted_rows(edits: &[SwatchEdit]) -> Vec<String> {
    edits
        .iter()
        .filter_map(|edit| match edit {
            SwatchEdit::Delete { swatch, .. } => Some(swatch.clone()),
            SwatchEdit::DeleteGroup { group, .. } => Some(group.clone()),
            _ => None,
        })
        .collect()
}

/// Commit accepted inline renames through the engine. The panel has already selected the proposed name.
fn rename_edits(app: &mut VectorcraftApp, edits: &[SwatchEdit]) {
    for edit in edits {
        match edit {
            SwatchEdit::Rename { swatch, name, .. } => rename_swatch_in_place(app, swatch, name, name),
            SwatchEdit::RenameGroup { group, name, .. } => {
                app.run("swatch.renameGroup", json!({"group": group, "name": name})).ok();
            }
            _ => {}
        }
    }
}

/// Keep the selection on the swatch under the name the engine actually gave it.
fn rename_swatch_in_place(app: &mut VectorcraftApp, swatch: &str, proposed: &str, selected: &str) {
    let proposed = proposed.trim();
    if proposed.is_empty() || proposed == swatch {
        return;
    }
    let reply = app.run("swatch.edit", json!({"name": swatch, "newName": proposed}));
    let kept = reply.as_ref().ok().and_then(|r| r["name"].as_str()).unwrap_or(swatch);
    let selection = &mut app.ui.swatches_panel.state.selection;
    for key in selection.items.iter_mut().chain(selection.lead.iter_mut()).chain(selection.anchor.iter_mut()) {
        if let SwatchKey::Swatch(name) = key
            && name == selected
        {
            *name = kept.to_string();
        }
    }
}

/// The rows `drag` moves: the dragged rows of the grabbed row's kind (colour groups or swatches), in panel order.
fn dragged_rows(drag: &ListDrag<SwatchKey>) -> Vec<String> {
    let groups = matches!(drag.grabbed, SwatchKey::Group(_));
    drag.keys.iter().filter(|k| matches!(k, SwatchKey::Group(_)) == groups).map(|k| name_of(k).to_string()).collect()
}

/// The rows the browser shows for `groups`, in its order: each group's row, then its swatches.
fn shown_keys<'a>(groups: impl IntoIterator<Item = &'a SwatchGroup>) -> Vec<SwatchKey> {
    groups
        .into_iter()
        .flat_map(|g| {
            (!g.name.is_empty())
                .then(|| SwatchKey::Group(g.name.clone()))
                .into_iter()
                .chain(g.entries.iter().map(|e| SwatchKey::Swatch(e.name.clone())))
        })
        .collect()
}

/// Runs a browser event over the `shown` rows (a click on a swatch comes as the panel's `used`): a double click opens
/// its editor, a row menu item runs on its row, and drops and reorders change the document.
fn on_event(app: &mut VectorcraftApp, shown: &[SwatchKey], event: PresetEvent<SwatchKey>) {
    match event {
        PresetEvent::Activate { key, .. } => activate(app, &key),
        // The browser keeps the original selection for duplicate names. The engine may give a swatch a unique name.
        PresetEvent::Rename { key: SwatchKey::Swatch(swatch), text, .. } => {
            rename_swatch_in_place(app, &swatch, &text, &swatch);
        }
        PresetEvent::Rename { key: SwatchKey::Group(group), text, .. } => {
            app.run("swatch.renameGroup", json!({"group": group, "name": text})).ok();
        }
        PresetEvent::Menu { target, command, .. } => menu_command(app, &target, &command),
        PresetEvent::Dropped { at, payload, mods, .. } => {
            if let Some(drag) = payload.get::<PanelDrag>() {
                let at = match at {
                    craft::ui::contract::DropAt::Gap { key: None, .. } => {
                        open_group_name(app).map(|name| craft::ui::contract::DropAt::Onto(SwatchKey::Group(name.to_owned()))).unwrap_or(at)
                    }
                    _ => at,
                };
                dnd::on_dropped(app, shown, &at, drag, mods);
            }
        }
        _ => {}
    }
}

/// A double click or Enter: Swatch Options for a swatch, Edit or Apply Color Group for a group.
fn activate(app: &mut VectorcraftApp, key: &SwatchKey) {
    match key {
        SwatchKey::Group(g) => actions::edit_group(app, g),
        // PLAN: the sheet sends a pattern swatch to `object.pattern.edit`; production opens Swatch Options for it.
        SwatchKey::Swatch(n) => {
            super::run_or_report(app, "ui.swatchOptions", json!({"name": n}));
        }
        _ => {}
    }
}

/// Solid non-reserved swatch names that `Make Gradient` will turn into evenly spaced stops for row `key`.
/// On a swatch row, uses the panel's selected swatches and color groups `sel` (in click order, groups expanded)
/// when `key` is part of the selection; on a color group row, uses the group's solid swatches in order.
fn gradient_targets(app: &VectorcraftApp, index: &SwatchIndex, sel: &[String], key: &SwatchKey) -> Vec<String> {
    match key {
        SwatchKey::Swatch(name) => {
            if !sel.iter().any(|n| n == name) {
                return vec![];
            }
            actions::gradient_swatches_in(app, index, sel)
        }
        SwatchKey::Group(group) => actions::gradient_swatches_in(app, index, std::slice::from_ref(group)),
        _ => vec![],
    }
}

/// The row menu's items for `key`: item actions target the clicked swatch or color group, independently of the paint
/// or other selected rows (except `Make Gradient`, which uses the selected solid swatches `sel` when the clicked row is
/// selected, or a color group's solid swatches). A swatch or group can be deleted while its menu is open, so the
/// document is asked each pass. `index` holds the active document's names.
fn row_items(app: &VectorcraftApp, index: &SwatchIndex, sel: &[String], key: &SwatchKey) -> Vec<Entry<String>> {
    let can_make_gradient = gradient_targets(app, index, sel, key).len() >= 2;
    let (items, enabled) = match key {
        SwatchKey::Swatch(name) => {
            let mut items = vec![("options", tl!("Swatch Options…")), ("duplicate", tl!("Duplicate Swatch"))];
            if can_make_gradient {
                items.push(("makeGradient", tl!("Make Gradient")));
            }
            items.push(("delete", tl!("Delete Swatch")));
            (items, app.session.active().and_then(|st| st.doc.swatch(name)).is_some_and(|s| !s.is_reserved()))
        }
        SwatchKey::Group(group) => {
            let mut items = vec![("editGroup", tl!("Edit or Apply Color Group…"))];
            if can_make_gradient {
                items.push(("makeGradient", tl!("Make Gradient")));
            }
            items.extend([
                ("groupOptions", tl!("Color Group Options…")),
                ("addToLibrary", tl!("Add to Library")),
                ("ungroup", tl!("Ungroup Color Group")),
                ("deleteGroup", tl!("Delete Swatch")),
            ]);
            (items, app.session.active().is_some_and(|st| index.is_group(&st.doc, group)))
        }
        _ => return vec![],
    };
    items.into_iter().map(|(id, label)| Entry::new(id.to_string(), label).enabled(enabled)).collect()
}

/// Runs row menu item `command` on the clicked row `key`.
fn menu_command(app: &mut VectorcraftApp, key: &SwatchKey, command: &str) {
    if command == "makeGradient" {
        let targets = gradient_targets(app, &index_of(app), &selected(app), key);
        let _ = actions::run_make_gradient(app, targets);
        return;
    }
    match (key, command) {
        (SwatchKey::Swatch(name), "options") => {
            super::run_or_report(app, "ui.swatchOptions", json!({"name": name}));
        }
        (SwatchKey::Swatch(name), "duplicate") => {
            app.run("swatch.duplicate", json!({"name": name})).ok();
        }
        (SwatchKey::Swatch(name), "delete") => actions::delete(app, vec![name.clone()], false),
        (SwatchKey::Group(group), "editGroup") => actions::edit_group(app, group),
        (SwatchKey::Group(group), "groupOptions") => {
            super::run_or_report(app, "ui.colorGroupOptions", json!({"group": group}));
        }
        (SwatchKey::Group(group), "addToLibrary") => actions::add_to_library(app, group),
        (SwatchKey::Group(group), "ungroup") => {
            app.run("swatch.ungroup", json!({"name": group})).ok();
        }
        (SwatchKey::Group(group), "deleteGroup") => actions::delete(app, vec![group.clone()], false),
        _ => {}
    }
}

/// What the swatch thumbnails read: the active document at its revision and the names drawn selected.
#[derive(MemoProps)]
struct Thumbs {
    /// The document's uid and revision.
    revision: (u64, u64),
    /// The color settings and plug-ins the pattern swatches are drawn with ([`super::picture_key`]).
    pictures: u64,
    /// The selected swatches, those of selected colour groups, or the active paint's swatch.
    lit: BTreeSet<String>,
    #[memo_props(
        covered_by = "revision",
        reason = "a document's uid and revision change with every edit of it and every change of the color settings"
    )]
    doc: Arc<Document>,
    /// The names of `doc`.
    #[memo_props(covered_by = "revision", reason = "the index is built from the document at this uid and revision")]
    index: Arc<SwatchIndex>,
}

/// The thumbnail of swatch cell `info` (a colour group is the browser's folder row, not a thumbnail).
fn thumb(t: &Thumbs, cx: &ContentPainterCx<'_>, rect: Rect, info: ThumbInfo<'_, SwatchKey>) {
    let SwatchKey::Swatch(name) = info.key else { return };
    let selected = info.selected || t.lit.contains(name);
    let cmyk = t.doc.color_mode == ColorMode::Cmyk;
    if name == REGISTRATION {
        paint_swatch(cx, rect, &Paint::registration(), cmyk, selected, (false, false), None);
        return;
    }
    let Some(s) = t.index.swatch(&t.doc, name) else { return };
    let (paint, global, spot) = shown(&t.doc, &t.index, s);
    paint_swatch(cx, rect, &paint, cmyk, selected, (global, spot), Some(&t.doc));
}

/// A swatch's tile: the framework's swatch face (its edge and selected ring) in the paint's colour, with a gradient
/// (two spot inks of `doc` side by side printed over each other), a pattern (its rendered tile from `doc`), None's
/// slash or Registration's mark inside, and the corner of a global colour (with the dot of a spot one). `cmyk` is whether the document the paint is for is in CMYK color
/// mode: the tile then shows out-of-gamut colors, those of Lab spot inks too, as [`printable_paint`] gives them, since
/// the canvas draws the art painted with them in CMYK.
/// `kind` is (global, spot).
pub(super) fn paint_swatch(
    cx: &ContentPainterCx<'_>,
    rect: Rect,
    paint: &Paint,
    cmyk: bool,
    selected: bool,
    kind: (bool, bool),
    doc: Option<&Arc<Document>>,
) {
    let shown = doc.map_or(Cow::Borrowed(paint), |doc| inks::shown_paint(doc, paint));
    let printable = printable_paint(cmyk, &shown);
    let face = printable.color().filter(|_| !paint.is_registration()).map_or(Srgba::rgb(1.0, 1.0, 1.0), |c| super::srgba(&c));
    SwatchFace::new(face).selected(selected).paint(cx, rect);
    let inner = rect.shrink(cx.stroke_width(StrokeWidth::Medium));
    match paint {
        _ if paint.is_registration() => registration_mark(cx, inner),
        Paint::Solid { .. } => {}
        Paint::None => none_slash(cx, inner),
        Paint::Pattern { .. } if doc.is_some_and(|doc| pattern_thumb_in(doc, cx, inner, paint)) => {}
        _ => crate::paint_preview::paint_rect(cx, inner, &printable),
    }
    if kind.0 || kind.1 {
        global_mark(cx, rect, kind.1);
    }
}

/// The number of pattern swatch images above which those no longer shown are dropped.
const PATTERN_IMAGES_KEPT: usize = 256;

/// The pattern swatch images. Each has which making of it this is: one made again takes the place of the one before.
type PatternImages = crate::graphics::ShownPictures<PatternKey, (u64, Option<egui::TextureHandle>, Arc<PatternUses>), PATTERN_IMAGES_KEPT>;

thread_local! {
    static PATTERN_IMAGES: crate::graphics::TexCache<PatternImages> = crate::graphics::TexCache::default();
}

/// Drops the swatch images of patterns whose art no document holds any more.
pub(crate) fn forget_dropped_patterns() {
    PATTERN_IMAGES.with(|c| c.borrow_mut().retain(|(_, _, uses)| uses.art.iter().any(|art| art.strong_count() > 0)));
}

/// Draws a pattern swatch from the pattern of its name in `doc` (cached by [`pattern_key`], and drawn again while it
/// lacks a CMYK image for want of memory, [`crate::ink_retry`]); `false` when the pattern renders nothing. A pattern
/// without art shows the tile's white face and has no image.
fn pattern_thumb_in(doc: &Arc<Document>, cx: &ContentPainterCx<'_>, r: Rect, paint: &Paint) -> bool {
    let Paint::Pattern { pattern, .. } = paint else { return false };
    if doc.pattern(pattern).is_some_and(|def| def.art.is_empty()) {
        return true;
    }
    let ctx = cx.painter.ctx();
    let px = (r.width() * ctx.pixels_per_point()).round().max(4.0) as u32;
    let cms = vectorcraft_color::cms::active();
    let Some((key, uses)) = pattern_key(doc, &cms, pattern, px) else { return false };
    let kept = crate::ink_retry::KeptPicture::new(ctx, "pattern-swatches", &key);
    let tries = kept.tries();
    let shown = PATTERN_IMAGES.with(|c| c.borrow_mut().get(ctx, &key, |(made, ..)| *made == tries).map(|(_, tex, _)| tex.clone()));
    let tex = shown.unwrap_or_else(|| {
        #[cfg(test)]
        PATTERN_RENDERS.with(|n| n.set(n.get() + 1));
        let tex = kept
            .draw(|| pattern_image(doc, pattern, px))
            .map(|color| ctx.load_texture(format!("pattern-swatch-{pattern}-{px}"), color, egui::TextureOptions::LINEAR));
        PATTERN_IMAGES.with(|c| c.borrow_mut().insert(ctx, key, (tries, tex.clone(), uses)));
        tex
    });
    let Some(tex) = tex else { return false };
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    cx.data_shapes([Shape::rect_filled(r, 0.0, Color32::WHITE), Shape::image(tex.id(), r, uv, Color32::WHITE)]);
    true
}

#[cfg(test)]
thread_local! {
    /// How many pattern swatch images [`pattern_thumb_in`] has rendered on this thread, for tests of its cache.
    static PATTERN_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a pattern swatch's cached image depends on: the pattern's name, art, the resources the art uses, tiling, the
/// document's color mode, the active color settings with the plug-ins installed, the stroke trimming generation and the
/// size in pixels.
type PatternKey = (String, Vec<usize>, u64, String, (bool, bool), (u64, u64), u64, u32);

/// The resources a pattern's art uses. It keeps the addresses a [`PatternKey`] counts from being reused: those of the art
/// and of what the art uses.
struct PatternUses {
    art: Vec<Weak<Node>>,
    deps: ArtResources,
}

/// The resources the art of pattern `def` of `doc` uses, worked out once while that version of the document is shown. The
/// patterns of the version share one lookup of its definitions.
fn pattern_uses(doc: &Arc<Document>, def: &PatternDef) -> Arc<PatternUses> {
    type ByName = RefCell<HashMap<String, Arc<PatternUses>>>;
    thread_local! {
        static MEMO: RefCell<Memo<Document, (ArtLookup, ByName)>> = RefCell::new(Memo::default());
    }
    // The memo's weak reference moves an edited document to another address, so the address alone names the version.
    let version = MEMO.with(|m| m.borrow_mut().get(doc, 0, Default::default));
    let (lookup, by_name) = &*version;
    let mut by_name = by_name.borrow_mut();
    if let Some(uses) = by_name.get(&def.name) {
        return Arc::clone(uses);
    }
    let deps = lookup.resources(doc, def.art.iter().map(|a| &**a));
    let uses = Arc::new(PatternUses { art: def.art.iter().map(Arc::downgrade).collect(), deps });
    by_name.insert(def.name.clone(), Arc::clone(&uses));
    uses
}

/// The cache key of pattern `name`'s swatch in `doc` at `px` pixels square, drawn with color settings `cms`, and what
/// keeps the key's addresses; `None` when `doc` has no such pattern.
fn pattern_key(doc: &Arc<Document>, cms: &vectorcraft_color::cms::Cms, name: &str, px: u32) -> Option<(PatternKey, Arc<PatternUses>)> {
    let def = doc.pattern(name)?;
    let uses = pattern_uses(doc, def);
    let key = (
        name.to_owned(),
        def.art.iter().map(|a| Arc::as_ptr(a) as usize).collect(),
        // The swatches the art links to (a gradient between two spot inks shows them printed over each other), and the
        // patterns, symbols, brushes and images it shows, can change while the art stays as it is.
        uses.deps.key,
        format!("{:?}{:?}{:?}", def.tile, def.tile_type, def.overlap),
        // A CMYK document draws its swatches through ink planes, and a Gray color keeps its value when the mode
        // changes, so the same art draws a different swatch in each mode. Don't Fill Open Paths takes fills of the art.
        (doc.color_mode == vectorcraft_doc::ColorMode::Cmyk, doc.setup.dont_fill_open_paths),
        // The color settings and profiles in use decide how colors show and separate into inks, and the art can hold
        // plug-in effects.
        (vectorcraft_render::color_settings_key(cms), vectorcraft_plugins::registry::revision()),
        // Stroke trimming changes how the tile's strokes draw.
        vectorcraft_render::effects::stroke::trim_generation(),
        px,
    );
    Some((key, uses))
}

/// The swatch image of pattern `name` in `doc`, `px` pixels square; `None` when `doc` has no such pattern.
fn pattern_image(doc: &Document, name: &str, px: u32) -> Option<egui::ColorImage> {
    vectorcraft_render::render_pattern_swatch_words(doc, name, px).map(crate::canvas::color_image_owned)
}

/// The red of None's slash on a swatch tile and of a disabled opacity mask's cross, drawn on the document's white or
/// black paper. It is the same in every theme.
pub(super) const OFF_MARK: Color32 = Color32::from_rgb(0xe0, 0x20, 0x20);

/// None's slash across `r`, from its lower left to its upper right, in [`OFF_MARK`] at the medium stroke width.
fn none_slash(cx: &ContentPainterCx<'_>, r: Rect) {
    cx.with_draw(|draw| draw.stroke(&PaintShape::Path(vec![r.left_bottom(), r.right_top()]), StrokeWidth::Medium, DataColor::new(OFF_MARK)));
}

/// Registration's mark: a black target on white.
fn registration_mark(cx: &ContentPainterCx<'_>, r: Rect) {
    let c = r.center();
    let s = Stroke::new(cx.stroke_width(StrokeWidth::Thin), Color32::BLACK);
    let inset = cx.stroke_width(StrokeWidth::Medium);
    cx.data_shapes([
        Shape::circle_stroke(c, r.width() * 0.28, s),
        Shape::line_segment([pos2(r.left() + inset, c.y), pos2(r.right() - inset, c.y)], s),
        Shape::line_segment([pos2(c.x, r.top() + inset), pos2(c.x, r.bottom() - inset)], s),
    ]);
}

/// The white corner of a global colour's tile; a spot colour has a dot in it.
fn global_mark(cx: &ContentPainterCx<'_>, cell: Rect, spot: bool) {
    let k = cell.shrink(cx.stroke_width(StrokeWidth::Thin)).right_bottom();
    let side = cell.width().min(cell.height()) * 0.3;
    let mut shapes = vec![Shape::convex_polygon(vec![k, k - vec2(side, 0.0), k - vec2(0.0, side)], Color32::WHITE, Stroke::NONE)];
    if spot {
        shapes.push(Shape::circle_filled(k - vec2(side, side) * 0.32, side * 0.2, Color32::BLACK));
    }
    cx.data_shapes(shapes);
}

/// The ink colours of the CMYK glyph (cyan, magenta, yellow, black) and the RGB glyph's bars.
pub(crate) const CMYK_INKS: [Color32; 4] =
    [Color32::from_rgb(0, 174, 239), Color32::from_rgb(236, 0, 140), Color32::from_rgb(255, 242, 0), Color32::BLACK];

const RGB_BARS: [Color32; 3] = [Color32::from_rgb(255, 0, 0), Color32::from_rgb(0, 200, 0), Color32::from_rgb(0, 0, 255)];

/// Lab's opponent axes: green | red (a) over blue | yellow (b).
const LAB_AXES: [Color32; 4] =
    [Color32::from_rgb(0, 166, 81), Color32::from_rgb(230, 30, 60), Color32::from_rgb(0, 90, 220), Color32::from_rgb(250, 205, 0)];

/// A colour model's glyph: its fixed data colours in a box, which a tinted SVG cannot carry. It ignores the tint
/// except for the outline.
#[derive(MemoProps)]
struct ModelGlyph {
    cells: &'static [Color32],
    /// Three vertical bars instead of a two-by-two grid of quarters.
    bars: bool,
}

impl Glyph for ModelGlyph {
    fn paint(&self, painter: &Painter, _tokens: &UiTokens, rect: Rect, color: Color32, _mirrored: bool) {
        let side = rect.width().min(rect.height());
        let r = Rect::from_center_size(rect.center(), vec2(side, side));
        if self.bars {
            let w = r.width() / self.cells.len().max(1) as f32;
            for (i, c) in self.cells.iter().enumerate() {
                painter.rect_filled(Rect::from_min_size(r.min + vec2(i as f32 * w, 0.0), vec2(w, r.height())), 0.0, *c);
            }
        } else {
            let q = r.size() / 2.0;
            for (i, c) in self.cells.iter().enumerate() {
                painter.rect_filled(Rect::from_min_size(r.min + vec2((i % 2) as f32 * q.x, (i / 2) as f32 * q.y), q), 0.0, *c);
            }
        }
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, color), StrokeKind::Outside);
    }
}

static CMYK_MODE: ModelGlyph = ModelGlyph { cells: &CMYK_INKS, bars: false };
static LAB_MODE: ModelGlyph = ModelGlyph { cells: &LAB_AXES, bars: false };
static RGB_MODE: ModelGlyph = ModelGlyph { cells: &RGB_BARS, bars: true };

/// The CMYK glyph: four ink quarters, the mark of a colour that prints as process inks.
pub(crate) fn cmyk_glyph() -> IconSpec<'static> {
    IconSpec::glyph(&CMYK_MODE)
}

/// A swatch's kind in words, for list tooltips ("Global Process Color, CMYK").
pub(crate) fn describe(paint: &Paint, global: bool, spot: bool) -> String {
    match paint {
        Paint::Solid { color, .. } => {
            let kind = if spot {
                tl!("Spot Color")
            } else if global {
                tl!("Global Process Color")
            } else {
                tl!("Process Color")
            };
            crate::i18n::fmt(tl!("{kind}, {model}"), &[("kind", kind), ("model", color.model_name())])
        }
        Paint::Gradient(g) => crate::i18n::fmt(
            tl!("{kind} Gradient"),
            &[("kind", crate::i18n::tr_ctx(crate::i18n::current(), "gradient-kind", g.gradient.kind.label()))],
        ),
        Paint::Pattern { .. } => tl!("Pattern").into(),
        Paint::None => tl!("None").into(),
    }
}

/// The icons at the end of a list row, each with its name: spot (a dot in a ring), global (a square with a filled
/// corner) or process colours (a square), gradients and patterns; then a colour's model (CMYK as four ink quarters, RGB
/// as three bars, Gray as a grey square, Lab as its two opponent axes).
pub(super) fn kind_icons(paint: &Paint, global: bool, spot: bool) -> Vec<(IconSpec<'static>, String)> {
    let svg = |id: &'static str| IconSpec::svg(IconId::new(id));
    match paint {
        Paint::Solid { color, .. } => {
            let (kind, name) = if spot {
                ("dc-swatch-spot", tl!("Spot Color"))
            } else if global {
                ("dc-swatch-global", tl!("Global Process Color"))
            } else {
                ("dc-swatch-process", tl!("Process Color"))
            };
            let model = match color {
                Color::Cmyk { .. } => cmyk_glyph(),
                Color::Lab { .. } => IconSpec::glyph(&LAB_MODE),
                Color::Rgb { .. } => IconSpec::glyph(&RGB_MODE),
                Color::Gray { .. } => IconSpec::swatch(Srgba::rgb(0.5, 0.5, 0.5)),
            };
            vec![(svg(kind), name.to_string()), (model, color.model_name().to_string())]
        }
        Paint::Gradient(g) => {
            let icon = match g.gradient.kind {
                GradientKind::Linear => "dc-grad-linear",
                GradientKind::Radial => "dc-grad-radial",
                GradientKind::Conic => "dc-grad-conic",
                GradientKind::Diamond => "dc-grad-diamond",
                GradientKind::Freeform => "dc-grad-freeform",
                GradientKind::Contour => "dc-contour",
            };
            vec![(svg(icon), describe(paint, global, spot))]
        }
        Paint::Pattern { .. } => vec![(svg("dc-pattern-panel"), tl!("Pattern").to_string())],
        Paint::None => vec![],
    }
}

/// The kind icons of swatch row `name`, looked up in `index`, the active document's names.
fn row_icons(app: &VectorcraftApp, index: &SwatchIndex, name: &str) -> Vec<(IconSpec<'static>, String)> {
    let Some(st) = app.session.active() else { return vec![] };
    let Some(s) = index.swatch(&st.doc, name) else { return vec![] };
    let (paint, global, spot) = shown(&st.doc, index, s);
    kind_icons(&paint, global, spot)
}

/// A row of a framework menu: whether it was picked. `checked` shows a radio mark.
pub(super) fn item(ui: &mut Ui, label: impl Into<Label>, enabled: bool, checked: Option<bool>) -> bool {
    let mut row = MenuItem::new(label).enabled(enabled);
    if let Some(on) = checked {
        row = row.radio_mark(on);
    }
    row.show(ui).ran
}

/// The menu named `label` that the footer button `opener` pops up, with the rows of `body`.
fn popup(ui: &mut Ui, label: &'static str, opener: Option<&Response>, mut body: impl FnMut(&mut Ui)) {
    if let Some(opener) = opener {
        Menu::new(label).opened_by(opener, Trigger::Press).show(ui, |ui, _| body(ui));
    }
}

// The footer's actions, in order.
const LIBRARIES: usize = 0;
const KINDS: usize = 1;
const EDIT: usize = 2;
const DELETE: usize = 3;
const NEW: usize = 4;
const NEW_GROUP: usize = 5;

/// The panel's footer: Swatch Libraries, Show Swatch Kinds, Edit Color Group or Swatch Options, New Color Group, New
/// Swatch and Delete. Alt-click on Delete deletes without asking; Cmd/Ctrl-click on New Swatch makes a spot color, and
/// Cmd/Ctrl+Shift-click a global process color. Swatches dragged from the list and dropped on New Swatch are
/// duplicated, and rows dropped on Delete are deleted, also with nothing selected.
struct Footer {
    sel: Vec<String>,
    kind: Kind,
    del: Vec<String>,
    opts: Option<String>,
    group: Option<String>,
    libraries_open: bool,
    /// The uid and revert count of the document the panel shows.
    document: Option<(u64, u64)>,
    /// Whether a drag from the list still has rows the document holds unchanged ([`dnd::follow`]).
    held: bool,
}

impl Footer {
    /// The footer's state for the panel `model`, which is out of the app while the swatch browser borrows it, with
    /// `held` from the drag check ([`Footer::held`]); `index` holds the active document's names.
    fn of(app: &VectorcraftApp, model: &Model, index: &SwatchIndex, held: bool) -> Self {
        let sel = selected_in(app, model, index);
        let del = actions::deletable_in(app, index, &sel);
        let opts = actions::editable(app, &sel);
        let group = actions::selected_group_in(app, index, &sel).filter(|_| opts.is_none());
        Footer {
            kind: model.kind,
            libraries_open: library_panel::any_open::<SwatchLibraries>(&app.ui),
            document: app.session.active().map(|state| (state.uid, state.reverts)),
            held,
            sel,
            del,
            opts,
            group,
        }
    }

    /// The footer bar, in the room the panel keeps for it under the swatches.
    fn show(&self, ui: &mut Ui) -> FooterOutput {
        let icon = |id: &'static str| IconSpec::svg(IconId::new(id));
        let document = self.document;
        let held = self.held;
        let rows_drag =
            move |d: &PanelDrag| held && matches!(d, PanelDrag::Paint { rows: Some(rows), .. } if Some((rows.document, rows.reverts)) == document);
        let edit = if self.group.is_some() {
            FooterAction::new(icon("palette"), tl!("Edit or Apply Color Group"))
        } else {
            FooterAction::new(icon("dc-options"), tl!("Swatch Options")).enabled(self.opts.is_some())
        };
        // Libraries, Show Swatch Kinds and the edit action sit at the start edge; Delete at the end edge, then New
        // Swatch and New Color Group before it.
        let actions = [
            FooterAction::new(icon("library"), tl!(SwatchLibraries::MENU)).popup(PopupKind::Menu).pressed(self.libraries_open),
            FooterAction::new(icon("dc-swatch-kinds"), tl!("Show Swatch Kinds")).popup(PopupKind::Menu).pressed(self.kind != Kind::All),
            edit,
            FooterAction::new(icon("trash-2"), tl!("Delete Swatch"))
                .enabled(!self.del.is_empty())
                .takes_drops_disabled(self.del.is_empty())
                .accepts_drops::<PanelDrag>(rows_drag),
            FooterAction::new(icon("dc-new-item"), tl!("New Swatch")).accepts_drops::<PanelDrag>(rows_drag),
            FooterAction::new(icon("dc-folder"), tl!("New Color Group")),
        ];
        FooterBar::actions(actions).at_start(EDIT + 1).show_footer(ui)
    }
}

/// Runs what the footer reported: a pressed action, a drop on New Swatch or Delete, or a menu it opened.
fn on_footer(app: &mut VectorcraftApp, ui: &mut Ui, footer: Footer, out: FooterOutput) {
    let Footer { sel, kind, del, opts, group, .. } = footer;
    match out.picked {
        Some(DELETE) if !del.is_empty() => actions::delete(app, del, out.mods.alt),
        Some(NEW) => actions::new_swatch(app, &sel, out.mods),
        Some(NEW_GROUP) => {
            super::run_or_report(app, "ui.newColorGroup", json!({"swatches": del}));
        }
        Some(EDIT) => match (group, opts) {
            (Some(g), _) => actions::edit_group(app, &g),
            (None, Some(n)) => {
                super::run_or_report(app, "ui.swatchOptions", json!({"name": n}));
            }
            _ => {}
        },
        _ => {}
    }
    if let Some(drop) = &out.dropped
        && let Some(drag) = drop.payload::<PanelDrag>()
    {
        match drop.index {
            DELETE => dnd::on_footer_drop(app, dnd::FooterTarget::Delete, drag),
            NEW => dnd::on_footer_drop(app, dnd::FooterTarget::New, drag),
            _ => {}
        }
    }
    popup(ui, tl!("Show Swatch Kinds"), out.responses.get(KINDS), |ui| {
        for (k, label) in Kind::ALL {
            if item(ui, label, true, Some(k == kind)) {
                app.ui.swatches_panel.kind = k;
            }
        }
    });
    popup(ui, tl!("Swatch Libraries"), out.responses.get(LIBRARIES), |ui| library_panel::library_menu::<SwatchLibraries>(app, ui));
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    body(app, ui, 0);
}

/// The color group selected alone in the panel (what Color Group Options opens on), if any.
pub(crate) fn sole_selected_group(app: &VectorcraftApp) -> Option<String> {
    if !app.ui.swatches_panel.selection_is_current(app) {
        return None;
    }
    actions::sole_group(app, &selected(app))
}

/// Command `id` ran with `params` and replied `reply`: a color group that `swatch.renameGroup` or `swatch.editGroup`
/// renamed stays selected in the panel under its new name, and Shift-click still extends the selection from it.
/// Ungroup Color Group and Delete Swatch take the groups they removed out of the selection, so a group that later takes
/// such a name is not selected in its place ([`follow_swatch_edit`] follows the swatches). The steps of a
/// `command.batch` are followed in order up to the first step that is not one of [`KEEPS_GROUPS`]: such a step may
/// switch documents or replace a group, and the selection stays as it is from there.
pub(crate) fn after_command(app: &mut VectorcraftApp, id: &str, params: &Value, reply: &Value) {
    match id {
        "swatch.renameGroup" | "swatch.editGroup" => {
            if let (Some(old), Some(new)) = (params["group"].as_str(), reply["name"].as_str()) {
                group_changed(app, old, Some(new));
            }
        }
        "swatch.ungroup" => {
            if let Some(name) = params["name"].as_str() {
                group_changed(app, name, None);
            }
        }
        "swatch.delete" => {
            let names = params["names"].as_array().map(Vec::as_slice).unwrap_or_default();
            for name in names.iter().chain(std::iter::once(&params["name"])).filter_map(Value::as_str) {
                group_changed(app, name, None);
            }
        }
        "command.batch" => {
            let steps = params["commands"].as_array().map(Vec::as_slice).unwrap_or_default();
            let results = reply["results"].as_array().map(Vec::as_slice).unwrap_or_default();
            for (step, r) in steps.iter().zip(results) {
                let id = step["command"].as_str().unwrap_or_default();
                if !KEEPS_GROUPS.contains(&id) {
                    break;
                }
                after_command(app, id, &step["params"], r);
            }
        }
        _ => {}
    }
}

fn group_changed(app: &mut VectorcraftApp, old: &str, new: Option<&str>) {
    let model = &mut app.ui.swatches_panel;
    model.replace(&SwatchKey::Group(old.into()), new.map(|new| SwatchKey::Group(new.into())).as_ref());
    if let Some(st) = app.session.active() {
        let document = (st.uid, st.reverts);
        model.navigation.group_changed(document, &mut model.state.browser.filter, old, new);
        let popup = &mut app.ui.popup_views.swatches;
        popup.navigation.group_changed(document, &mut popup.browser.filter, old, new);
    }
}

/// The panel's selection after `edit` in the document `uid`, whichever command, script, Undo or Redo made it: a renamed
/// swatch stays selected, and a removed one is not selected again when Undo brings it back or another swatch takes its
/// name. The selection is that of the document the last pass saw, or before any pass the active one's.
pub(crate) fn follow_swatch_edit(app: &mut VectorcraftApp, uid: u64, edit: &vectorcraft_engine::swatch_state::SwatchEdit) {
    use vectorcraft_engine::swatch_state::SwatchEdit;
    let model = &mut app.ui.swatches_panel;
    let document = match &model.seen {
        Some((art, _)) => art.as_ref().map(|((uid, _), _)| *uid),
        None => app.session.active().map(|st| st.uid),
    };
    if document != Some(uid) {
        return;
    }
    match edit {
        SwatchEdit::Rename { from, to } => model.replace(&SwatchKey::Swatch(from.clone()), Some(&SwatchKey::Swatch(to.clone()))),
        SwatchEdit::Presence { name, present: false, .. } => model.replace(&SwatchKey::Swatch(name.clone()), None),
        SwatchEdit::Presence { .. } => {}
    }
}

/// Clears the selected swatches after more swatch edits than the session keeps notices of: a rename among the lost ones
/// may have left a selected name to another swatch. Selected color groups stay selected.
pub(crate) fn forget_selected_swatches(app: &mut VectorcraftApp) {
    let s = &mut app.ui.swatches_panel.state.selection;
    let kept = |k: &SwatchKey| !matches!(k, SwatchKey::Swatch(_));
    s.items.retain(kept);
    s.lead = s.lead.take().filter(kept);
    s.anchor = s.anchor.take().filter(kept);
}

/// The batch steps the panel's selection follows: they act on the active document only, and
/// remove no color group except the ones they name.
const KEEPS_GROUPS: &[&str] = &[
    "swatch.renameGroup",
    "swatch.ungroup",
    "swatch.delete",
    "swatch.new",
    "swatch.newGroup",
    "swatch.edit",
    "swatch.move",
    "swatch.merge",
    "swatch.makeGradient",
    "swatch.duplicate",
    "swatch.addUsedColors",
    "swatch.sortByKind",
    "swatch.sortByName",
    "swatch.editGroup",
    "swatch.spotOptions",
    "swatch.setSpot",
    "swatch.list",
    "swatch.unused",
];

/// The panel in a Fill/Stroke chip popover (the Control bar's and Properties'): the same body, under the popover's own
/// scope so it can be open beside the panel. The grid is [`POPOVER_COLUMNS`] swatches wide, so the popover is as tall
/// as its swatches at that width and scrolls only when they need more room than the window has. The caller puts the
/// pop-ups' settings in place ([`super::popup_view::show`]).
pub(crate) fn popover(app: &mut VectorcraftApp, ui: &mut Ui) {
    body(app, ui, POPOVER_COLUMNS);
}

#[cfg(test)]
mod tests;
