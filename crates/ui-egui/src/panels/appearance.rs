//! Appearance panel: the full stack as in the reference app, as one list. The object row (its
//! thumbnail drags the appearance onto art), each stroke/fill row (eye, disclosure, link label,
//! swatch, weight, brush/dash/profile notes) with its Opacity and effect rows, fx rows (the name
//! opens the effect's dialog; the disclosure an inline editor, whose color swatches open the Color
//! Picker), the object's Opacity row and the footer. Groups and layers show a Contents row and type
//! a Characters row where their members (characters) paint among the object's own fills and strokes:
//! double-clicking Contents targets the members, double-clicking Characters edits the characters'
//! paint and its name opens the Character panel. The panels a row's link opens (Color, Stroke,
//! Transparency, Character) are popovers beside the panel, level with the row.
//!
//! Rows drag: a fill/stroke row reorders the stack (across the Contents row too), the Contents row
//! moves between the fills and strokes, an effect row reorders its list or moves into another item
//! (dropped into its row) or onto the object; Alt copies instead. Dropped on Duplicate Selected
//! Item or Delete Selected Item, the dragged rows are copied or removed. The list's selection rules
//! pick several fills/strokes or effects of one list for Duplicate and Delete. Delete on a selected
//! Opacity row sets it back to Default (100%, Normal).

use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::Hash;
use std::sync::{Arc, OnceLock};

use craft::behavior::overlay::{Align, Side};
use craft::behavior::{ColumnKey, ColumnWidth, CopyKeys, DisplayOrder, EditEvent, IconId, ItemSource, Selection};
use craft::theme::{ControlSize, Srgba};
use craft::ui::buttons::{Button, ButtonOutput};
use craft::ui::choice::{Swatch, SwatchOutput};
use craft::ui::contract::overlay::{Anchor, Place};
use craft::ui::contract::{
    Bind, CollectionEvent, CollectionResponse, ColumnSpec, FieldLabelRole, ItemCx, LeastWidth, ListDrag, MemoProps, PopupKind, Props as _,
    ReorderMove, ReorderRule, Show as _, ShowCollection as _, ShowContainer as _, SideLabel, ToggleColumn, Trigger, clicked,
};
use craft::ui::display::{Elide, Picture, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow, RowDragSpot, RowEvent, RowInk, ThumbAspect, ThumbSize, ThumbTarget, ToggleCell, TreeLeaves};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamRows};
use craft::ui::patterns::presets::{
    PresetBrowser, PresetEvent, PresetFns, PresetRow, PresetRowMenu, PresetSource, PresetState, PresetTiles, PresetView,
};
use craft::ui::popover::Popover;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::text::{NumberField, NumberOutput};
use egui::{Rect, Ui};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::appearance::ON_ART;
use vectorcraft_doc::inks::shown_paint;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, Node, NodeId};

use super::color::{indicator_paint, printable_paint};
use super::stroke::{self, WeightTarget};
use super::three_d::ColorRow;
// PLAN: hub-w2 declares `mod effect_params` private to `dialogs`; Appearance's inline editor (ef.C3: "built one way for the dialog, the gallery catalog and Appearance A3") needs `pub(crate) mod effect_params`.
use crate::dialogs::effect::{AppliedEffect, fields_of_params, keep_chosen_stack_order, params_of_rows, stored_stack_order, take_warp_style};
use crate::dialogs::effect_params::{EffectCx, effect_params, on_art_row, stored_params};
use crate::dialogs::raster_effects;
use crate::dialogs::row_color::same_color;
use crate::panel_drag::PanelDrag;
use crate::{VectorcraftApp, paint_preview};

/// What is selected in the stack (for Duplicate / Delete). A fill/stroke row (also the owner of a
/// selected item effect) is the engine's active appearance item (`appearance.setActiveItem`), so
/// paint edits, the fx button and the Effect menu target it; effect rows are panel state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sel {
    #[default]
    None,
    Item(usize),
    /// An object-level effect.
    Effect(usize),
    /// Effect `k` of fill/stroke item `i`.
    ItemEffect(usize, usize),
    /// The Contents (type: Characters) row: paint edits go to the members (characters).
    Contents,
    /// The Opacity row of fill/stroke item `i` (the Transparency panel edits that item).
    ItemOpacity(usize),
    /// The object's own Opacity row.
    Opacity,
}

impl Sel {
    /// The fill/stroke row this selection makes the active item.
    fn item(self) -> Option<usize> {
        match self {
            Sel::Item(i) | Sel::ItemEffect(i, _) | Sel::ItemOpacity(i) => Some(i),
            Sel::None | Sel::Effect(_) | Sel::Contents | Sel::Opacity => None,
        }
    }
    /// Is a fill/stroke or effect row selected (what Duplicate acts on)? An Opacity row is not an
    /// item: it can't be copied.
    fn editable(self) -> bool {
        matches!(self, Sel::Item(_) | Sel::Effect(_) | Sel::ItemEffect(..))
    }
    /// Does Delete act on the selected row? A fill/stroke or effect row is removed; deleting an
    /// Opacity row sets it back to Default (100%, Normal) (#5742).
    fn deletable(self) -> bool {
        self.editable() || matches!(self, Sel::Opacity | Sel::ItemOpacity(_))
    }
}

/// A row of the panel's list: the rows of the selected object's stack (named as [`Sel`] names
/// them), the object row and the note of a mixed selection, and the rows of what new art gets
/// with nothing selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RowKey {
    /// The object row, or "No Selection": picking it targets the whole object again.
    Object,
    /// The "Mixed Appearances" note of objects whose stacks differ.
    Mixed,
    /// Fill/stroke `i`.
    Item(usize),
    /// Object-level effect `k`.
    Effect(usize),
    /// Effect `k` of fill/stroke `i`.
    ItemEffect(usize, usize),
    /// The Contents (type: Characters) row.
    Contents,
    /// The Opacity row of fill/stroke `i`.
    ItemOpacity(usize),
    /// The object's own Opacity row.
    Opacity,
    /// New art's fill/stroke `i`.
    NewArtItem(usize),
    /// Effect `k` of new art's fill/stroke `item` (`None`: of new art itself).
    NewArtEffect(Option<usize>, usize),
    /// New art's opacity.
    NewArtOpacity,
}

impl RowKey {
    /// The stack row `sel` stands for.
    fn of(sel: Sel) -> Option<RowKey> {
        Some(match sel {
            Sel::None => return None,
            Sel::Item(i) => RowKey::Item(i),
            Sel::Effect(k) => RowKey::Effect(k),
            Sel::ItemEffect(i, k) => RowKey::ItemEffect(i, k),
            Sel::Contents => RowKey::Contents,
            Sel::ItemOpacity(i) => RowKey::ItemOpacity(i),
            Sel::Opacity => RowKey::Opacity,
        })
    }

    /// The row as the active row: none for the object row, the note and new art's rows.
    fn sel(self) -> Sel {
        match self {
            RowKey::Item(i) => Sel::Item(i),
            RowKey::Effect(k) => Sel::Effect(k),
            RowKey::ItemEffect(i, k) => Sel::ItemEffect(i, k),
            RowKey::Contents => Sel::Contents,
            RowKey::ItemOpacity(i) => Sel::ItemOpacity(i),
            RowKey::Opacity => Sel::Opacity,
            RowKey::Object | RowKey::Mixed | RowKey::NewArtItem(_) | RowKey::NewArtEffect(..) | RowKey::NewArtOpacity => Sel::None,
        }
    }

    /// The list (`None`: the object's) and position of an effect row of the stack.
    fn effect(self) -> Option<(Option<usize>, usize)> {
        match self {
            RowKey::Effect(k) => Some((None, k)),
            RowKey::ItemEffect(i, k) => Some((Some(i), k)),
            _ => None,
        }
    }

    /// A fill/stroke row holds its Opacity and effect rows; an effect row its inline editor.
    fn has_children(self) -> bool {
        matches!(self, RowKey::Item(_) | RowKey::Effect(_) | RowKey::ItemEffect(..))
    }

    /// Fill/stroke, effect and Contents rows drag; the others stay where the stack puts them.
    fn drags(self) -> bool {
        matches!(self, RowKey::Item(_) | RowKey::Effect(_) | RowKey::ItemEffect(..) | RowKey::Contents)
    }

    /// A row of the object as a whole: an effect dropped beside it goes to the object's list.
    fn object_level(self) -> bool {
        matches!(self, RowKey::Object | RowKey::Contents | RowKey::Opacity)
    }
}

/// The Appearance panel's state for the session: the rows picked in the list and their object,
/// the open rows, the object row's thumbnail and the popovers rows open.
#[derive(Clone, Debug, Default)]
pub(crate) struct AppearancePanel {
    /// The object the selection's rows belong to.
    pub(crate) owner: Option<NodeId>,
    /// The picked rows: fills/strokes or the effects of one list, else one row; the lead is the
    /// active row.
    pub(crate) selection: Selection<RowKey>,
    /// The fill/stroke rows that show their Opacity and effect rows, and the effect rows that show
    /// their inline editor.
    pub(crate) open: HashSet<RowKey>,
    /// Hide Thumbnail: the object row shows no thumbnail.
    pub(crate) hide_thumb: bool,
    /// The row whose link opened the popover `UiState::transient_panel` names.
    pub(crate) popup_row: Option<RowKey>,
    /// The fill/stroke row whose swatch shows the document's swatches.
    pub(crate) swatches_for: Option<RowKey>,
    /// The frame the panel was last shown in: a gap means it was hidden since.
    shown_in: Option<u64>,
    /// Reveal the current swatch on the next opening, without pinning subsequent scrolling.
    reveal_swatch: bool,
    /// The row whose context menu the list last asked for.
    pub(crate) menu: Option<RowKey>,
    /// The Rasterize effect whose inline editor has Other picked as its Resolution.
    pub(crate) other_resolution: Option<OtherResolution>,
    /// The text and document that opened the Characters row's swatches.
    characters_swatch_target: Option<Painted>,
}

impl AppearancePanel {
    /// The browser and the specific paint target its swatch popover edits.
    pub(crate) fn memo_inputs(&self) -> impl PartialEq + Send + Sync + use<> {
        (
            self.owner,
            (self.selection.items.clone(), self.selection.lead, self.selection.anchor),
            self.open.clone(),
            self.hide_thumb,
            self.popup_row,
            self.swatches_for,
            self.menu,
            self.other_resolution.clone(),
            self.characters_swatch_target,
        )
    }

    /// A targeted Swatches popover must process reveal, input and close.
    pub(crate) fn memo_pending(&self, ctx: &egui::Context) -> bool {
        self.swatches_for.is_some() || self.popup_row.is_some() || craft::ui::runtime::drag::active::<ListDrag<RowKey>>(ctx).is_some()
    }
}

/// A Rasterize effect whose inline editor has Other picked as its Resolution. The effect stores a
/// resolution, not that choice, and a resolution a preset names would show as the preset again. This
/// is panel state, not saved, and one slot. Other lasts while each list the panel builds includes
/// that row's editor for the same document, selected objects and effect id and values; an edit made
/// in the editor renews it. A list built without it (the editor closed, other objects selected,
/// another effect or other values in the row) ends it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OtherResolution {
    /// The document's `uid`.
    doc: u64,
    /// The selected objects whose rows the panel lists.
    subjects: Vec<NodeId>,
    /// The effect's row.
    row: RowKey,
    /// The effect's id and values when Other was picked or the editor last edited it.
    effect: (String, Value),
}

/// The selected row of `node` (the first selected object): a selected effect row while that
/// effect still exists and agrees with the engine's active item, else the active item's row.
fn current_sel(app: &VectorcraftApp, node: Option<&Node>) -> Sel {
    let Some(n) = node else { return Sel::None };
    let panel = &app.ui.appearance_panel;
    let sel = panel.selection.lead.filter(|_| panel.owner == Some(n.id)).map_or(Sel::None, RowKey::sel);
    let exists = |item: Option<usize>, k: usize| n.appearance.effects_at(item).is_some_and(|fx| k < fx.len());
    match (app.session.appearance_item(), sel) {
        (Some(i), Sel::ItemEffect(j, k)) if i == j && exists(Some(i), k) => sel,
        (Some(i), Sel::ItemOpacity(j)) if i == j => sel,
        (Some(i), _) => Sel::Item(i),
        (None, Sel::Effect(k)) if exists(None, k) => sel,
        (None, Sel::Contents) if n.contents_label().is_some() => sel,
        (None, Sel::Opacity) => sel,
        (None, _) => Sel::None,
    }
}

/// Which rows a selection is made of: fills/strokes, or the effects of one list (`None`: the
/// object's own). Rows of different kinds or lists are never selected together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Rows {
    #[default]
    Items,
    Effects(Option<usize>),
}

impl Rows {
    /// The row `index` of this kind.
    fn key(self, index: usize) -> RowKey {
        match self {
            Rows::Items => RowKey::Item(index),
            Rows::Effects(None) => RowKey::Effect(index),
            Rows::Effects(Some(i)) => RowKey::ItemEffect(i, index),
        }
    }
    /// How many rows of this kind `n` has.
    fn len(self, n: &Node) -> usize {
        match self {
            Rows::Items => n.appearance.items.len(),
            Rows::Effects(item) => n.appearance.effects_at(item).map_or(0, |fx| fx.len()),
        }
    }
}

impl Sel {
    /// The kind of row selected and its index.
    fn rows(self) -> Option<(Rows, usize)> {
        match self {
            Sel::Item(i) => Some((Rows::Items, i)),
            Sel::Effect(k) => Some((Rows::Effects(None), k)),
            Sel::ItemEffect(i, k) => Some((Rows::Effects(Some(i)), k)),
            Sel::None | Sel::Contents | Sel::ItemOpacity(_) | Sel::Opacity => None,
        }
    }
}

/// The object whose rows the panel lists, which the panel's selection belongs to.
fn subject(app: &VectorcraftApp) -> Option<NodeId> {
    first_subject(app).map(|node| node.id)
}

/// Make `sel` the active row; its fill/stroke becomes the active item that paint and effect edits
/// target. The picked rows stay as they are.
fn set_active(app: &mut VectorcraftApp, sel: Sel) {
    if app.session.appearance_item() != sel.item() {
        app.run("appearance.setActiveItem", json!({ "index": sel.item() })).ok();
    }
    app.ui.appearance_panel.owner = subject(app);
}

/// Select a row; its fill/stroke becomes the active item that paint and effect edits target.
/// It is the only picked row and the anchor.
pub(crate) fn select_row(app: &mut VectorcraftApp, sel: Sel) {
    set_active(app, sel);
    app.ui.appearance_panel.selection = RowKey::of(sel).map_or_else(Selection::default, Selection::single);
}

/// The list's selection of `n` with `sel` active: the panel's while it belongs to `n`, its lead is
/// the active row and its rows are of that row's list (rows that no longer exist dropped), else
/// the active row alone. When the active row has changed outside the panel since (Add New Fill
/// makes the new fill active), also the active row alone.
fn list_selection(app: &VectorcraftApp, n: &Node, sel: Sel) -> Selection<RowKey> {
    let Some(active) = RowKey::of(sel) else { return Selection::default() };
    let panel = &app.ui.appearance_panel;
    let held = &panel.selection;
    let Some((rows, _)) = sel.rows().filter(|_| panel.owner == Some(n.id) && held.lead == Some(active)) else {
        return Selection::single(active);
    };
    let fits = |key: &RowKey| key.sel().rows().is_some_and(|(r, k)| r == rows && k < rows.len(n));
    let mut items: Vec<RowKey> = held.items.iter().copied().filter(fits).collect();
    if !items.contains(&active) {
        items.push(active);
    }
    Selection::new(items, Some(active), held.anchor.filter(fits).or(Some(active)))
}

/// A selection change keeps the rows of the lead's list only (fills/strokes, or the effects of
/// one list; another row alone), so a pick in another list starts a new selection.
fn one_list(mut selection: Selection<RowKey>) -> Selection<RowKey> {
    let Some(lead) = selection.lead else { return selection };
    let list = lead.sel().rows().map(|(rows, _)| rows);
    selection.items.retain(|key| match list {
        Some(rows) => key.sel().rows().is_some_and(|(r, _)| r == rows),
        None => *key == lead,
    });
    if selection.anchor.is_none_or(|anchor| !selection.items.contains(&anchor)) {
        selection.anchor = Some(lead);
    }
    selection
}

/// The picked fill/stroke rows of `n` (paint order, ascending): the active row plus those picked
/// with it.
fn selected_items(app: &VectorcraftApp, n: &Node, sel: Sel) -> Vec<usize> {
    if !matches!(sel, Sel::Item(_)) {
        return vec![];
    }
    let mut set: Vec<usize> = list_selection(app, n, sel).items.iter().filter_map(|key| key.sel().rows().map(|(_, k)| k)).collect();
    set.sort_unstable();
    set
}

/// The picked effect rows of `n`: their list (`None`: the object's) and positions, ascending.
fn selected_effects(app: &VectorcraftApp, n: &Node, sel: Sel) -> Option<(Option<usize>, Vec<usize>)> {
    let (Rows::Effects(list), _) = sel.rows()? else { return None };
    let mut set: Vec<usize> = list_selection(app, n, sel).items.iter().filter_map(|key| key.effect().map(|(_, k)| k)).collect();
    set.sort_unstable();
    Some((list, set))
}

/// An effect as the fx menu lists it: (id, label without the ellipsis, Effect-menu path).
fn catalog_entry(e: vectorcraft_effects::EffectInfo) -> (String, String, Vec<String>) {
    (e.id.to_string(), e.label.trim_end_matches('…').to_string(), e.menu.iter().map(|s| s.to_string()).collect())
}

fn catalog() -> &'static [(String, String, Vec<String>)] {
    static C: OnceLock<Vec<(String, String, Vec<String>)>> = OnceLock::new();
    C.get_or_init(|| vectorcraft_effects::effect_catalog().into_iter().map(catalog_entry).collect())
}

/// Display label of an effect id ("stylize.dropShadow" → "Drop Shadow"; plug-in effects by their
/// plug-in's name).
pub fn effect_label(id: &str) -> String {
    catalog()
        .iter()
        .find(|c| c.0 == id)
        .map(|c| c.1.clone())
        .or_else(|| vectorcraft_effects::effect_info(id).map(|e| e.label.trim_end_matches('…').to_string()))
        .unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string())
}

/// Is `id` one of our own effects? A plug-in's effect name comes from the plug-in and is shown as
/// it is.
fn built_in_effect(id: &str) -> bool {
    catalog().iter().any(|c| c.0 == id)
}

/// [`effect_label`] as shown: a built-in effect's name in the UI language as the Effect menu
/// shows it ([`crate::i18n::effect_name`]), a plug-in's by the name the plug-in
/// gives in the UI language ([`crate::dialogs::plugin::effect_name`]).
pub(crate) fn shown_effect_label(id: &str) -> String {
    match built_in_effect(id).then(|| crate::i18n::effect_name(crate::i18n::current(), id)).flatten() {
        Some(name) => name,
        None => crate::dialogs::plugin::effect_name(id).unwrap_or_else(|| effect_label(id)),
    }
}

/// An effect row's name: [`shown_effect_label`], followed by "(Safe Mode)" for a plug-in effect
/// Safe Mode skips (the object keeps it and draws without it).
pub fn effect_row_label(id: &str) -> String {
    let label = shown_effect_label(id);
    if vectorcraft_plugins::effect::skipped(id) { format!("{label} ({})", tl!("Safe Mode")) } else { label }
}

/// The tooltip of an effect row Safe Mode skips: why it draws nothing, and its plug-in's id;
/// `None` for an effect that draws.
pub fn skipped_effect_tip(id: &str) -> Option<String> {
    let plugin = vectorcraft_plugins::effect::plugin_id(id).filter(|_| vectorcraft_plugins::effect::skipped(id))?;
    let why = crate::i18n::msg(&vectorcraft_plugins::Error::SafeMode.to_string());
    Some(format!("{why}\n{}", vectorcraft_plugins::safe_mode::display_name(plugin)))
}

/// "Opacity: Default" or "Opacity: 50% Multiply".
pub fn opacity_text(opacity: f32, blend: BlendMode) -> String {
    if (opacity - 1.0).abs() < 1e-4 && blend == BlendMode::Normal {
        tl!("Default").into()
    } else if blend == BlendMode::Normal {
        format!("{:.0}%", opacity * 100.0)
    } else {
        format!("{:.0}% {}", opacity * 100.0, tl!(blend.label()))
    }
}

/// The columns of the swatch popover's chips.
const SWATCH_COLUMNS: u16 = 12;
/// The rows of chips the swatch popover shows before its grid scrolls inside the popover's own scroll.
const SWATCH_ROWS: u16 = 12;
/// The width and height of a stroke row's profile picture, as its aspect.
const PROFILE_ASPECT: (u16, u16) = (14, 5);
/// The most characters of a stroke's notes that set the notes' column width on every fill and stroke row; longer notes
/// are cut at the end and show whole in a tooltip.
const NOTES_SAMPLE_CHARS: usize = 16;

/// The eye column.
const EYE: ColumnKey = ColumnKey::new("eye");
/// The rest of a row after the eye: the link that stands for its label, and its trailing parts.
const NAME: ColumnKey = ColumnKey::new("name");

/// The footer's actions, in the order given: Add New Stroke, Add New Fill and Add New Effect sit
/// at the start edge, Delete, Duplicate and Clear from the end edge.
const ADD_STROKE: usize = 0;
const ADD_FILL: usize = 1;
const ADD_EFFECT: usize = 2;
const DELETE: usize = 3;
const DUPLICATE: usize = 4;
const CLEAR: usize = 5;

/// The panel menu's rows of the panel's own (not engine) commands.
const DUPLICATE_ITEM: &str = "ui.appearance.duplicateItem";
const REMOVE_ITEM: &str = "ui.appearance.removeItem";
const THUMBNAIL: &str = "ui.appearance.thumbnail";

/// Whether the selection supports adding, duplicating, deleting and reordering appearance rows.
/// Type paths allow row edits but do not support changing the stack's structure.
fn can_edit_stack(app: &VectorcraftApp) -> bool {
    !type_paths_selected(app)
}

fn can_edit_rows(app: &VectorcraftApp) -> bool {
    type_paths_selected(app) || !stacks_differ(app) || app.session.can_edit_aligned_appearance_rows()
}

/// The Appearance panel: the object row, the stack of the selected object (or of new art with
/// nothing selected) and the footer; Delete removes picked rows when the selection supports stack edits.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let node = first_subject(app);
    let summary = summary(app);
    let mix = summary.as_ref().and_then(|s| s.mixed(app));
    let new_art = app.session.new_art();
    let label = object_row_label(app, summary.as_deref(), mix.is_some(), node.as_deref());
    let edit_rows = mix.is_none_or(|m| m.edit_rows);
    let rows = panel_rows(app, node.as_deref(), &new_art, mix, edit_rows);
    let order = rows.keys();
    let sel = current_sel(app, node.as_deref());
    let mut selection = node.as_deref().map_or_else(Selection::default, |n| list_selection(app, n, sel));
    // The list is keyed by the document's contents: rows held across File › Revert name items of contents that are gone.
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    let list_id = ui.scope_id().with(("appearance-rows", document));
    // A selected type path takes only a fill and a stroke: the rows edit them, and the footer's
    // buttons, which add, remove and reorder rows, stay off.
    let has = node.is_some() && can_edit_stack(app);
    // A dragged fill/stroke or effect row lights Duplicate and Delete up, also with nothing picked.
    let dragged = craft::ui::runtime::drag::active::<ListDrag<RowKey>>(ui.ctx())
        .is_some_and(|drag| drag.list == list_id && button_drop_command(&drag.keys, true).is_some());
    let can = has && edit_rows && (sel.editable() || dragged);
    let can_delete = can || (has && (edit_rows || sel == Sel::Opacity) && sel.deletable());
    let body = ui.max_rect();
    let copy = craft::ui::runtime::pointer::mods(ui.ctx()).alt;
    let pass = RefCell::new(Pass::default());
    let footer = RefCell::new(None);
    let shown_target = stroke::target_key(&stroke::edit_target(app, ui.ctx()));
    let shared: &VectorcraftApp = app;
    let cx = RowCx {
        app: shared,
        shown_target,
        node: node.as_deref(),
        new_art: &new_art,
        mix,
        edit_rows,
        label: &label,
        hide_thumb: shared.ui.appearance_panel.hide_thumb,
        open: &shared.ui.appearance_panel.open,
        pass: &pass,
    };
    let shown = Stack::new()
        .fill()
        .footer(|ui, _| *footer.borrow_mut() = Some(footer_bar(has, edit_rows, can, can_delete, list_id).show_footer(ui)))
        .show(ui, |ui, _| {
            // A pass's own rows report its parts.
            *pass.borrow_mut() = Pass::default();
            show_list(ui, &cx, &rows, &order, &mut selection, list_id, copy)
        });
    let pass = pass.into_inner();
    if let Some(list) = shown.inner {
        // Other lasts only while the list includes its editor: this list was built without it. (A pass
        // that only sizes the panel builds no list.)
        if !pass.other_shown {
            app.ui.appearance_panel.other_resolution = None;
        }
        let opener = list.response.clone();
        apply_list(app, node.as_deref(), &order, mix, selection, list);
        if let (Some(key), Some(n)) = (app.ui.appearance_panel.menu, node.as_deref()) {
            row_menu(app, ui, &opener, n, key);
        }
    }
    apply_parts(app, node.as_deref(), pass.acts);
    if let Some(out) = footer.into_inner() {
        let sel = current_sel(app, node.as_deref());
        match out.picked {
            Some(ADD_STROKE) => {
                app.run("appearance.addStroke", json!({})).ok();
            }
            Some(ADD_FILL) => {
                app.run("appearance.addFill", json!({})).ok();
            }
            Some(DELETE) => {
                delete_selected(app, node.as_deref(), sel).ok();
            }
            Some(DUPLICATE) => {
                duplicate_selected(app, node.as_deref(), sel).ok();
            }
            Some(CLEAR) => {
                app.run("appearance.clear", json!({})).ok();
            }
            _ => {}
        }
        if let (Some(dropped), Some(n)) = (&out.dropped, node.as_deref())
            && let Some(drag) = dropped.payload::<ListDrag<RowKey>>()
            && drag.list == list_id
        {
            drop_on_footer(app, n, sel, &drag.keys, dropped.index == DUPLICATE);
        }
        if let Some(opener) = out.responses.get(ADD_EFFECT) {
            Menu::new(tl!("Add New Effect")).opened_by(opener, Trigger::Click).show(ui, |ui, _| fx_menu(app, ui));
        }
    }
    // A floating window or a flyout measures its body in a pass that draws no rows. With no swatch or link to hang
    // from there, the popovers would close, so they run only in the pass that draws the rows.
    if !ui.is_sizing_pass() {
        show_swatch_popup(app, ui, &pass.swatches);
        show_row_popup(app, ui, &pass.links, body);
    }
}

/// The object row's name: the selection's kind ("Path", "Layer"…), or "No Selection"; a linked
/// object names its graphic style ("Rectangle: Sunshine"), and so does new art with nothing
/// selected.
fn object_row_label(app: &VectorcraftApp, summary: Option<&Summary>, mixed: bool, node: Option<&Node>) -> String {
    let shown = summary.map_or("No Selection", |s| s.label);
    let label = tl!(shown);
    let style = match app.session.selection_graphic_style() {
        Some((g, true)) if !mixed => Some(g.name.as_str()),
        _ if node.is_none() => app.session.new_art_transparency().2,
        _ => None,
    };
    match style {
        Some(name) => format!("{} {name}", crate::i18n::colon(label)),
        None => label.to_string(),
    }
}

/// The list over `rows` (`order` their keys), bound to `selection`, with dragging and reordering
/// off when the selection does not support stack edits.
fn show_list(
    ui: &mut Ui,
    cx: &RowCx<'_>,
    rows: &StackRows,
    order: &[RowKey],
    selection: &mut Selection<RowKey>,
    list_id: egui::Id,
    copy: bool,
) -> CollectionResponse<RowKey, RowEvent> {
    let can_edit = can_edit_stack(cx.app) && !rows.read_only_items;
    let columns = vec![
        ColumnSpec::toggle(EYE, Label::Empty, ToggleColumn::default()).icon(IconId::new("eye")),
        ColumnSpec::new(NAME, Label::Empty, ColumnWidth::fill(1.0)),
    ];
    let mut list = List::new(tl!("Appearance"))
        .id(list_id)
        .tree(true)
        // The top-level rows without a disclosure (Opacity, an object's effects) keep its column, so their labels
        // start where the Stroke and Fill labels do.
        .tree_leaves(TreeLeaves::Aligned)
        .columns(columns)
        // The list takes Delete even for rows it can't delete, so the key doesn't reach the
        // canvas and delete the selected objects; [`apply_list`] ignores it then.
        .deletable(true)
        .selection(Bind::bound(selection))
        .can_drag(move |key: &RowKey| can_edit && key.drags());
    if let Some(n) = cx.node
        && can_edit
    {
        let mix = cx.mix;
        list = list
            .reorder(ReorderRule::new().copy_with(CopyKeys::Alt).into_groups())
            .accepts(move |drag: &ListDrag<RowKey>, over: Option<&RowKey>, insert: usize| accepts(n, order, mix, drag, over, insert, copy));
    }
    list.show_items(ui, rows, &mut |key, item| build_row(cx, *key, item))
}

/// Applies what the list reported: the picks (the one-list rule, then the active row), opened
/// rows, eyes and activations; deletion and reordering run only for selections that support stack edits.
fn apply_list(
    app: &mut VectorcraftApp,
    node: Option<&Node>,
    order: &[RowKey],
    mix: Option<&Mixed>,
    selection: Selection<RowKey>,
    list: CollectionResponse<RowKey, RowEvent>,
) {
    let can_edit = can_edit_stack(app) && mix.is_none_or(|m| m.edit_rows);
    let can_delete = can_edit || (can_edit_stack(app) && current_sel(app, node) == Sel::Opacity);
    let (mut picked, mut deleted) = (false, false);
    let (mut eyes, mut activated, mut moved) = (vec![], vec![], None);
    for event in list.events {
        match event {
            CollectionEvent::Selection { .. } => picked = true,
            CollectionEvent::Toggle(EditEvent::Set { after, .. }) => eyes.push((after.key, after.on)),
            CollectionEvent::Open(change) => {
                let open = &mut app.ui.appearance_panel.open;
                if change.open {
                    open.insert(change.key);
                } else {
                    open.remove(&change.key);
                }
            }
            CollectionEvent::Activate(key) => activated.push(key),
            CollectionEvent::ContextMenu(request) => app.ui.appearance_panel.menu = Some(request.key),
            CollectionEvent::Delete(_) if can_delete => deleted = true,
            CollectionEvent::Reorder(EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) if can_edit => moved = Some(after),
            _ => {}
        }
    }
    if picked {
        let chosen = one_list(selection);
        set_active(app, chosen.lead.map_or(Sel::None, RowKey::sel));
        app.ui.appearance_panel.selection = chosen;
    }
    for (key, on) in eyes {
        toggle_eye(app, key, on);
    }
    let Some(n) = node else { return };
    for key in activated {
        activate(app, n, key);
    }
    if deleted {
        let sel = current_sel(app, node);
        delete_selected(app, node, sel).ok();
    }
    if let Some(mv) = moved {
        reorder(app, n, order, mix, &mv);
    }
}

/// What a row's context menu runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAct {
    Clear,
    Reduce,
    EditEffect,
    Duplicate,
    Delete,
    /// Hide or show the row's fill/stroke or effect.
    Eye(bool),
}

/// Whether the selection edits frame paint independently of characters.
fn type_paths_selected(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.selection.is_type_paths())
}

/// The context menu of row `key` of `n`, hanging from the list, which picked the row unless it was picked already:
/// Clear Appearance and Reduce to Basic Appearance on the object row; Duplicate, Delete and Hide or Show on a
/// fill/stroke row, and Edit Effect…, Duplicate, Delete and Hide or Show on an effect row, Duplicate and Delete for
/// every picked row of its kind. Duplicate and Delete are disabled when the selection does not support
/// stack edits. Type paths also disable object actions and effect controls. The other rows have none.
fn row_menu(app: &mut VectorcraftApp, ui: &mut Ui, opener: &egui::Response, n: &Node, key: RowKey) {
    let sel = current_sel(app, Some(n));
    let edit_rows = can_edit_rows(app);
    let can_edit = can_edit_stack(app) && edit_rows;
    let rows: Vec<(RowAct, &str, bool)> = match key {
        RowKey::Object => vec![
            (RowAct::Clear, tl!("Clear Appearance"), !type_paths_selected(app)),
            (RowAct::Reduce, tl!("Reduce to Basic Appearance"), !type_paths_selected(app) && any_subject_needs_reduction(app)),
        ],
        RowKey::Item(i) => {
            let Some(it) = n.appearance.items.get(i) else { return };
            let stroke = matches!(it, AppearanceItem::Stroke(_));
            let (duplicate, delete) = match (selected_items(app, n, sel).len() > 1, stroke) {
                (true, _) => (tl!("Duplicate Items"), tl!("Delete Items")),
                (false, true) => (tl!("Duplicate Stroke"), tl!("Delete Stroke")),
                (false, false) => (tl!("Duplicate Fill"), tl!("Delete Fill")),
            };
            let eye = match (it.visible(), stroke) {
                (true, true) => tl!("Hide Stroke"),
                (false, true) => tl!("Show Stroke"),
                (true, false) => tl!("Hide Fill"),
                (false, false) => tl!("Show Fill"),
            };
            vec![(RowAct::Duplicate, duplicate, can_edit), (RowAct::Delete, delete, can_edit), (RowAct::Eye(!it.visible()), eye, edit_rows)]
        }
        RowKey::Effect(_) | RowKey::ItemEffect(..) => {
            let Some((item, k)) = key.effect() else { return };
            let Some(e) = n.appearance.effects_at(item).and_then(|fx| fx.get(k)) else { return };
            let many = selected_effects(app, n, sel).is_some_and(|(list, ks)| list == item && ks.len() > 1);
            let (duplicate, delete) =
                if many { (tl!("Duplicate Effects"), tl!("Delete Effects")) } else { (tl!("Duplicate Effect"), tl!("Delete Effect")) };
            let eye = if e.visible { tl!("Hide Effect") } else { tl!("Show Effect") };
            vec![
                (RowAct::EditEffect, tl!("Edit Effect…"), can_edit),
                (RowAct::Duplicate, duplicate, can_edit),
                (RowAct::Delete, delete, can_edit),
                (RowAct::Eye(!e.visible), eye, can_edit),
            ]
        }
        _ => return,
    };
    let shown = Menu::context(tl!("Appearance"), opener).show(ui, |ui, _| {
        let mut ran = None;
        for (act, label, enabled) in &rows {
            if MenuItem::new(*label).enabled(*enabled).show(ui).ran {
                ran = Some(*act);
            }
        }
        ran
    });
    match shown.inner.flatten() {
        Some(RowAct::Clear) => {
            app.run("appearance.clear", json!({})).ok();
        }
        Some(RowAct::Reduce) => {
            app.run("appearance.reduceToBasic", json!({})).ok();
        }
        Some(RowAct::EditEffect) => edit_effect(app, n, key),
        Some(RowAct::Duplicate) => {
            duplicate_selected(app, Some(n), sel).ok();
        }
        Some(RowAct::Delete) => {
            delete_selected(app, Some(n), sel).ok();
        }
        Some(RowAct::Eye(on)) => toggle_eye(app, key, on),
        None => {}
    }
}

/// Whether a selected object, or the compound path holding it, has more than a basic appearance to reduce.
fn any_subject_needs_reduction(app: &VectorcraftApp) -> bool {
    let all_basic = app.session.active().is_some_and(|st| st.draws_own_stacks() && st.selects_none(vectorcraft_engine::cmd::ObjectKinds::NOT_BASIC));
    !all_basic && app.session.appearance_selection().any(|n| !n.appearance.is_basic())
}

/// Applies what the rows' parts did: links, swatches, weights and inline editor edits.
fn apply_parts(app: &mut VectorcraftApp, node: Option<&Node>, acts: Vec<Act>) {
    for act in acts {
        match act {
            Act::Link(key) => follow_link(app, node, key),
            Act::Swatch(key, painted, shift) => swatch_pressed(app, key, painted, shift),
            Act::Weight(target, out) => stroke::apply_weight(app, &out, target),
            Act::Params(item, k, params, style) => {
                let mut p = json!({"item": item, "index": k, "params": params});
                if let Some(style) = style {
                    p["warpStyle"] = json!(style);
                }
                app.run("effect.setParams", aligned(app, p)).ok();
            }
            Act::OtherResolution(row, other) => {
                // The effect as the edit of this pass left it; another choice ends only this row's Other.
                if other {
                    app.ui.appearance_panel.other_resolution = other_resolution(app, row);
                } else if app.ui.appearance_panel.other_resolution.as_ref().is_some_and(|held| held.row == row) {
                    app.ui.appearance_panel.other_resolution = None;
                }
            }
            Act::Dialog(item, k, effect) => {
                super::run_or_report(app, "effect.dialog", aligned(app, json!({"effect": effect, "index": k, "item": item})));
            }
            Act::PickColor(item, k, request) => pick_color(app, item, k, request),
        }
    }
}

/// Opens the Color Picker for the color row that filed `request` in the inline editor of effect `k` of list `item`, as
/// the edits of this pass left the effect.
fn pick_color(app: &mut VectorcraftApp, item: Option<usize>, k: usize, request: ColorRequest) {
    let target = aligned(app, json!({"item": item}));
    let Some(effect) = AppliedEffect::of(app, &target, k) else { return };
    let row = ColorRow::Effect(Box::new(EffectColor { effect, key: request.key.clone(), opened: request.color }));
    crate::dialogs::color_picker::open_for_panel(app, request, row);
}

/// A color row in the inline editor of an effect, as it was when a Color Picker opened for it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EffectColor {
    effect: AppliedEffect,
    /// The row's parameter.
    key: String,
    /// The color that the row showed; `None` when the effect's value is not a color.
    opened: Option<Srgba>,
}

impl EffectColor {
    /// Why the picker's OK would not change the effect it opened for.
    pub(crate) fn problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        self.effect.problem(app)
    }

    /// Gives the effect `color`, the picker's answer, as the editor sends an edit of the row ([`editor_edit`]), in one
    /// undo step. The color that the picker opened with changes nothing, also when the document has another RGB profile
    /// by now and the row shows another color, and neither does the color that the row shows.
    pub(crate) fn answer(&self, app: &mut VectorcraftApp, color: Srgba) -> Result<(), String> {
        if self.opened.is_some_and(|opened| same_color(opened.to_rgb_array(), color.to_rgb_array())) {
            return Ok(());
        }
        let Some(e) = self.effect.effect() else { return Ok(()) };
        let values = editor_params(e);
        let rows = editor_rows(app, e, &values);
        let shown = fields_of_params(&e.id, &rows, &values);
        let mut picked = shown.clone();
        picked.set(self.key.as_str(), FieldValue::Color(color.to_rgb_array()));
        let (changed, _) = editor_edit(&e.id, &rows, &shown, &picked, None);
        if changed.is_empty() { Ok(()) } else { self.effect.set(app, changed) }
    }
}

/// A part of a row that acted in a pass, applied once the list is shown.
enum Act {
    /// The row's name link was clicked.
    Link(RowKey),
    /// The row's swatch was clicked, with Shift (the mixer) or without (the swatches).
    Swatch(RowKey, Painted, bool),
    /// The stroke weight field's output.
    Weight(WeightTarget, Box<NumberOutput>),
    /// The inline editor of effect `k` of list `item` changed these parameters, and chose this Warp
    /// style.
    Params(Option<usize>, usize, serde_json::Map<String, Value>, Option<String>),
    /// An edit in the inline editor of this row's Rasterize effect left Other as its Resolution, or
    /// another choice.
    OtherResolution(RowKey, bool),
    /// The inline editor of effect `k` of list `item` asks for the effect's dialog.
    Dialog(Option<usize>, usize, String),
    /// The swatch of a color row was clicked in the inline editor of effect `k` of list `item`.
    PickColor(Option<usize>, usize, ColorRequest),
}

/// What the rows' parts did in one pass.
#[derive(Default)]
struct Pass {
    acts: Vec<Act>,
    /// The name links shown, by row: a row's popover hangs from its link.
    links: Vec<(RowKey, egui::Response)>,
    /// The swatches shown, by row, with what they paint and the swatch their paint comes from: the swatch popover
    /// hangs from its swatch and shows that swatch chosen.
    swatches: Vec<(RowKey, Painted, Option<String>, egui::Response)>,
    /// The list built the editor [`AppearancePanel::other_resolution`] names, with Other.
    other_shown: bool,
}

/// What a row reads to build itself.
struct RowCx<'a> {
    app: &'a VectorcraftApp,
    shown_target: u64,
    node: Option<&'a Node>,
    new_art: &'a Appearance,
    mix: Option<&'a Mixed>,
    edit_rows: bool,
    label: &'a str,
    hide_thumb: bool,
    open: &'a HashSet<RowKey>,
    pass: &'a RefCell<Pass>,
}

/// One row of the list.
fn build_row<'r>(cx: &'r RowCx<'_>, key: RowKey, item: &mut ItemCx<'_, 'r, RowKey>) -> ListRow<'r> {
    let row = match key {
        RowKey::Object => object_row(cx),
        RowKey::Mixed => ListRow::new(tl!("Mixed Appearances")).italic(true).ink(RowInk::Muted),
        RowKey::Item(i) | RowKey::NewArtItem(i) => item_row(cx, key, i),
        RowKey::Effect(_) | RowKey::ItemEffect(..) => effect_row(cx, key, item),
        RowKey::NewArtEffect(list, k) => {
            let e = cx.new_art.effects_at(list).and_then(|fx| fx.get(k));
            let label = e.map_or_else(String::new, |e| effect_row_label(&e.id));
            ListRow::new(label).toggle(ToggleCell::eye(EYE, e.is_some_and(|e| e.visible))).trailing_icon(fx_icon(), Label::Empty)
        }
        RowKey::ItemOpacity(_) | RowKey::Opacity => opacity_row(cx, key),
        RowKey::NewArtOpacity => {
            let (opacity, blend, _) = cx.app.session.new_art_transparency();
            let label = crate::i18n::fmt(tl!("Opacity: {value}"), &[("value", &opacity_text(opacity, blend))]);
            ListRow::new(label).toggle(ToggleCell::eye(EYE, true))
        }
        RowKey::Contents => contents_row(cx),
    };
    let row = row.cells(item.cells()).state(item.row.clone()).depth(item.depth);
    if key.has_children() { row.group(cx.open.contains(&key)) } else { row }
}

/// The fx mark at the end of an effect row.
fn fx_icon() -> IconSpec<'static> {
    IconSpec::svg(IconId::new("dc-fx"))
}

/// The output of a row's name link: a click follows it, and the link is where the row's popover
/// hangs.
// PLAN: decisions.md's `ItemCx::part_opener(part)` names a part of the row's own item; the name link is a hosted `Link` (`ListRow::cell_field`), a component with no `PartRef` in the row, so the popover hangs from the link's own `ButtonOutput::response`.
fn link_output(pass: &RefCell<Pass>, key: RowKey) -> impl FnOnce(ButtonOutput) + '_ {
    move |out| {
        let mut pass = pass.borrow_mut();
        if out.clicked() {
            pass.acts.push(Act::Link(key));
        }
        pass.links.push((key, out.response));
    }
}

/// The object row: the selection's name and, unless Hide Thumbnail is on or the objects' fills
/// differ, a thumbnail of the fill. Ordinary object thumbnails drag their appearance onto art;
/// a type path thumbnail has no appearance drag. The thumbnail shows the fill as [`indicator_paint`]
/// gives it: in a CMYK document, out-of-gamut colors as their nearest CMYK reproduction.
fn object_row<'r>(cx: &'r RowCx<'_>) -> ListRow<'r> {
    let row = ListRow::new(cx.label.to_string()).strong(true);
    if cx.hide_thumb || cx.mix.is_some_and(|m| m.fills_differ) {
        return row;
    }
    let fill = match cx.node {
        Some(n) => indicator_paint(cx.app, &n.appearance.fill_paint()),
        None => indicator_paint(cx.app, &cx.app.session.paint.shown(true)),
    };
    let row = row.thumb(ThumbSize::Small, move |painter, rect| paint_preview::paint_rect(painter, rect, &fill));
    match cx.node.filter(|_| cx.mix.is_none()).zip(cx.app.session.active()) {
        Some((n, st)) if !type_paths_selected(cx.app) => {
            row.part_drag(RowDragSpot::Thumb(ThumbTarget::First), PanelDrag::Appearance { document: st.uid, reverts: st.reverts, source: n.id })
        }
        _ => row,
    }
}

/// A fill/stroke row of the object (`Item`) or of new art (`NewArtItem`): its eye, the link that
/// edits it, its swatch and, for a stroke, its weight and notes.
fn item_row<'r>(cx: &'r RowCx<'_>, key: RowKey, i: usize) -> ListRow<'r> {
    let new_art = matches!(key, RowKey::NewArtItem(_));
    let stack: Option<&Appearance> = if new_art { Some(cx.new_art) } else { cx.node.map(|n| &*n.appearance) };
    let Some(it) = stack.and_then(|ap| ap.items.get(i)) else { return ListRow::new(Label::Empty) };
    let fill = it.is_fill();
    let (name, link) = if fill { (tl!("Fill"), tl!("Fill:")) } else { (tl!("Stroke"), tl!("Stroke:")) };
    let editable = new_art || cx.edit_rows;
    let mut row = ListRow::new(name).toggle(ToggleCell::eye(EYE, it.visible()));
    if editable {
        row = row.cell_field(NAME, crate::panels::option_link(link).tooltip(tl!("Click to edit")), link_output(cx.pass, key));
    }
    // The first trailing part added is the outermost: the profile closes the row, the swatch sits
    // nearest the label. Every fill and stroke row of the stack takes the same room for the profile, the notes and the
    // weight, kept empty where the row has none, so all their swatches stand in one column.
    let (any_profile, widest_notes) = trailing_room(stack.map_or(&[], |ap| ap.items.as_slice()));
    let stroke_layer = match it {
        AppearanceItem::Stroke(st) => Some(st),
        _ => None,
    };
    match stroke_layer.and_then(shown_profile) {
        Some(points) => {
            let profile =
                Picture::painter(Label::Empty, profile_aspect(), move |painter, rect| stroke::paint_profile(painter, rect, Some(points.as_slice())));
            row = row.trailing_field(profile, |_| {});
        }
        None if any_profile => row = row.trailing_space(Picture::painter(Label::Empty, profile_aspect(), |_, _| {})),
        None => {}
    }
    if let Some(widest) = widest_notes {
        row = match stroke_layer.and_then(stroke_notes) {
            Some(notes) => row.trailing_field(Text::new(notes).shade(Shade::Muted).sample(widest).elide(Elide::End), |_| {}),
            None => row.trailing_space(Text::new(Label::Empty).shade(Shade::Muted).sample(widest)),
        };
    }
    if let Some(st) = stroke_layer {
        let target = if new_art { WeightTarget::Shown } else { WeightTarget::Item(i) };
        let field =
            if new_art { row_weight(cx.app, Some(st.width), &cx.shown_target) } else { row_weight(cx.app, Some(st.width), &(cx.shown_target, i)) };
        let pass = cx.pass;
        row = row.trailing_field(field.enabled(editable), move |out| pass.borrow_mut().acts.push(Act::Weight(target, Box::new(out))));
    } else {
        row = row.trailing_space(row_weight(cx.app, None, &()));
    }
    let painted = if new_art { Painted::NewArt { fill } } else { Painted::Item(i) };
    let well = paint_swatch(cx.app, crate::i18n::fmt(tl!("{row} swatch"), &[("row", name)]), it.paint())
        .enabled(editable)
        .tooltip(tl!("Click to choose a swatch, Shift-click to mix a colour"));
    let current = current_swatch(cx.app, it.paint());
    row.trailing_field(well, swatch_output(cx.pass, key, painted, current))
}

/// The swatch of the active document that `paint` comes from. Every row looks it up, since a click opens the row's
/// swatches only after the rows of that pass are built.
fn current_swatch(app: &VectorcraftApp, paint: &Paint) -> Option<String> {
    super::swatches::swatch_of(&app.session.active()?.doc, paint)
}

fn swatch_output(pass: &RefCell<Pass>, key: RowKey, painted: Painted, current: Option<String>) -> impl FnOnce(SwatchOutput) + '_ {
    move |out| {
        let mut pass = pass.borrow_mut();
        if let Some(activation) = out.activation {
            pass.acts.push(Act::Swatch(key, painted, activation.mods.shift));
        }
        pass.swatches.push((key, painted, current, out.response));
    }
}

/// The well shows the paint as its face and the solid color as its accessible value, both as [`indicator_paint`] gives
/// them: in a CMYK document, out-of-gamut colors as their nearest CMYK reproduction. `paint` keeps its own colors.
fn paint_swatch(app: &VectorcraftApp, label: impl Into<Label>, paint: &Paint) -> Swatch {
    let shown = indicator_paint(app, paint);
    let color = shown.color().map_or(Srgba::BLACK, |c| {
        let [r, g, b] = c.to_rgb();
        Srgba::rgb(r, g, b)
    });
    Swatch::new(label, color).face(paint_preview::rect_face(&shown)).size(ControlSize::Sm)
}

/// The small weight field of a stroke row, or the room it takes in a fill row. It uses the Stroke panel's step arrows
/// without the presets list so the row's label fits in the narrowest group. [`row_weight_decimals`] limits the displayed
/// decimals to leave room for the whole unit, as in "0.35 mm".
fn row_weight(app: &VectorcraftApp, weight: Option<f64>, target: &impl egui::AsIdSalt) -> NumberField<'static> {
    let field = stroke::steps_weight(app, weight, target, Some(row_weight_decimals)).size(ControlSize::Sm);
    if app.session.stroke_unit() == vectorcraft_doc::Unit::Picas { field.sizing(craft::ui::contract::Sizing::Content) } else { field }
}

/// The most decimals a stroke row's weight field shows for `shown`, the weight in the unit the field shows, where
/// `one_point` is 1 pt in that unit: one from 10 on, so the widest weight ("352.8 mm") fits the field with its unit,
/// and two below 10. It shows more where fewer would hide a change or a stroke: enough that a 1 pt step changes the
/// shown value ("10.01 in" after "10 in"), and enough that a thin stroke does not read as zero ("0.0003 in" for
/// 0.02 pt), up to [`ROW_WEIGHT_MOST_DECIMALS`]. Fine steps follow the tenth-point grid even when the text stays the same.
fn row_weight_decimals(shown: f64, one_point: f64) -> usize {
    let base = if shown.abs() >= 10.0 { 1 } else { 2 };
    base.max(decimals_to_show(one_point)).max(decimals_to_show(shown)).min(ROW_WEIGHT_MOST_DECIMALS)
}

/// The decimals a stroke row's weight field shows at most: those of the Stroke panel's field in inches.
const ROW_WEIGHT_MOST_DECIMALS: usize = 4;

/// The decimals that show `value`'s first significant digit: none from 1 on, 1 for 0.35, 4 for 0.0003; none for 0.
fn decimals_to_show(value: f64) -> usize {
    let value = value.abs();
    if value == 0.0 || value >= 1.0 || !value.is_finite() {
        return 0;
    }
    // `value` is in (0, 1), so the logarithm is negative and its ceiling is at least 1.
    let places = (-value.log10()).ceil();
    if places >= ROW_WEIGHT_MOST_DECIMALS as f64 { ROW_WEIGHT_MOST_DECIMALS } else { places as usize }
}

/// A stroke row's notes after the weight: its brush and "Dashed".
fn stroke_notes(st: &vectorcraft_doc::StrokeLayer) -> Option<String> {
    let dashed = st.dash.as_ref().is_some_and(|d| d.is_dashed()).then_some(tl!("Dashed"));
    let notes: Vec<&str> = st.brush.as_deref().into_iter().chain(dashed).collect();
    (!notes.is_empty()).then(|| notes.join(", "))
}

/// The points of a stroke's width profile, when it has one other than Uniform, which its row draws.
fn shown_profile(st: &vectorcraft_doc::StrokeLayer) -> Option<Vec<(f64, f64, f64)>> {
    st.profile.as_ref().filter(|p| p.preset_id() != Some("uniform")).map(|p| p.points.clone())
}

/// The shape of a stroke row's profile picture.
fn profile_aspect() -> ThumbAspect {
    ThumbAspect::new(PROFILE_ASPECT.0, PROFILE_ASPECT.1)
}

/// The trailing room every fill and stroke row of `items` keeps before its weight: whether a stroke there shows a
/// profile, and the longest of the strokes' notes, up to [`NOTES_SAMPLE_CHARS`] characters, which sets the notes' width
/// on every row.
fn trailing_room(items: &[AppearanceItem]) -> (bool, Option<String>) {
    let strokes = || {
        items.iter().filter_map(|it| match it {
            AppearanceItem::Stroke(st) => Some(st),
            _ => None,
        })
    };
    let any_profile = strokes().any(|st| shown_profile(st).is_some());
    let widest = strokes().filter_map(stroke_notes).max_by_key(|notes| notes.chars().count());
    (any_profile, widest.map(|notes| notes.chars().take(NOTES_SAMPLE_CHARS).collect()))
}

/// An Opacity row: of the object or, under it, of a fill/stroke. "Opacity:" opens the
/// Transparency panel on it. A mixed selection whose objects' opacity or blend mode differ
/// reads "Mixed".
fn opacity_row<'r>(cx: &'r RowCx<'_>, key: RowKey) -> ListRow<'r> {
    let shown = match (key, cx.node) {
        (RowKey::ItemOpacity(i), Some(n)) => n.appearance.items.get(i).map_or_else(String::new, |it| opacity_text(it.opacity(), it.blend())),
        _ if cx.mix.is_some_and(|m| m.transparency) => tl!("Mixed").to_string(),
        (_, Some(n)) => opacity_text(n.opacity, n.blend),
        (_, None) => String::new(),
    };
    let row = ListRow::new(tl!("Opacity")).toggle(ToggleCell::eye(EYE, true)).description(shown.clone()).trailing(shown);
    if key == RowKey::Opacity || cx.edit_rows {
        row.cell_field(NAME, crate::panels::option_link(tl!("Opacity:")).tooltip(tl!("Click to edit")), link_output(cx.pass, key))
    } else {
        row
    }
}

/// The Contents (type: Characters) row: picking it sends paint edits to the members
/// (characters); double-clicking Contents targets the members, Characters opens the Color panel
/// on the characters' paint (whose chips it shows), and its name the Character panel.
fn contents_row<'r>(cx: &'r RowCx<'_>) -> ListRow<'r> {
    let Some((n, label)) = cx.node.and_then(|n| n.contents_label().map(|label| (n, tl!(label).to_string()))) else {
        return ListRow::new(Label::Empty);
    };
    let characters = matches!(n.kind, vectorcraft_doc::NodeKind::Text(_));
    let mut row = ListRow::new(label.clone()).toggle(ToggleCell::eye(EYE, true));
    if characters {
        row = row.cell_field(NAME, crate::panels::option_link(label).tooltip(tl!("Click to edit")), link_output(cx.pass, RowKey::Contents));
        // The characters' stroke stays a preview. The fill opens the document's swatches.
        let stroke = indicator_paint(cx.app, n.proxy_paint_only(true, None).unwrap_or(&Paint::None));
        let preview = Picture::painter(Label::Empty, ThumbAspect::SQUARE, move |painter, rect| paint_preview::paint_rect(painter, rect, &stroke));
        row = row.trailing_field(preview, |_| {});
        if let Some(st) = cx.app.session.active() {
            let fill = n.proxy_paint_only(false, None).unwrap_or(&Paint::None);
            let target = Painted::CharactersFill { document: (st.uid, st.reverts), node: n.id };
            let well = paint_swatch(cx.app, tl!("Characters fill swatch"), fill).tooltip(tl!("Click to choose a swatch"));
            let current = current_swatch(cx.app, fill);
            row = row.trailing_field(well, swatch_output(cx.pass, RowKey::Contents, target, current));
        }
    }
    match n.kind {
        // An image's row has no members to target.
        vectorcraft_doc::NodeKind::Image(_) => row,
        _ if characters => row.tooltip(tl!("Double-click to edit the characters' paint")),
        _ => row.tooltip(tl!("Double-click to target the contents")),
    }
}

/// An effect row: of the object or, under it, of a fill/stroke. Its name edits the effect on a
/// click: its settings dialog, or the inline editor of an effect without settings; its disclosure
/// shows the inline editor.
fn effect_row<'r>(cx: &'r RowCx<'_>, key: RowKey, item: &mut ItemCx<'_, 'r, RowKey>) -> ListRow<'r> {
    let Some((list, k)) = key.effect() else { return ListRow::new(Label::Empty) };
    let Some(e) = cx.node.and_then(|n| n.appearance.effects_at(list)).and_then(|fx| fx.get(k)) else { return ListRow::new(Label::Empty) };
    let label = effect_row_label(&e.id);
    if type_paths_selected(cx.app) {
        return ListRow::new(label);
    }
    if !cx.edit_rows {
        return ListRow::new(label).toggle(ToggleCell::eye(EYE, e.visible)).trailing_icon(fx_icon(), Label::Empty);
    }
    let tip = skipped_effect_tip(&e.id).unwrap_or_else(|| tl!("Click to edit").to_string());
    let row = ListRow::new(label.clone())
        .toggle(ToggleCell::eye(EYE, e.visible))
        .cell_field(NAME, crate::panels::option_link(label).tooltip(tip), link_output(cx.pass, key))
        .trailing_icon(fx_icon(), Label::Empty)
        .tooltip(tl!("Double-click to edit"));
    if cx.open.contains(&key) {
        item.detail(effect_editor(cx.app, cx.pass, key, list, k, e, row_values(cx.app, cx.mix, list, k, e)));
    }
    row
}

/// The values the row of effect `e`, number `k` of list `item`, edits ([`editor_params`]). An effect
/// that takes `onArt` lists it, off when it stores none, except when a selected object doesn't take it
/// there or when the objects that share the row in selection `mix` differ in it.
fn row_values(app: &VectorcraftApp, mix: Option<&Mixed>, item: Option<usize>, k: usize, e: &Effect) -> serde_json::Map<String, Value> {
    let mut values = editor_params(e);
    if vectorcraft_effects::takes_on_art(&e.id) {
        let on_art = |e: &Effect| vectorcraft_effects::flag(&e.params, ON_ART, false);
        let same = |i: usize, n: &Node| {
            mix.is_none_or(|mix| {
                let other = mix.shared.effect_in(k, i).and_then(|at| n.appearance.effects.get(at));
                other.is_some_and(|other| on_art(other) == on_art(e))
            })
        };
        if app.session.appearance_selection().enumerate().all(|(i, n)| app.session.accepts_on_art(n, item) && same(i, n)) {
            values.insert(ON_ART.into(), on_art(e).into());
        } else {
            values.remove(ON_ART);
        }
    }
    values
}

/// The inline editor of effect `k` of list `item`, in row `key`: the rows of the effect's dialog
/// over its current `values` ([`row_values`]), or "No options". Each edit sends the parameters it
/// changed ([`editor_edit`]) through `effect.setParams`; a color's swatch opens the Color Picker, and
/// Free Distort's Edit… its dialog, where its corners are dragged.
fn effect_editor<'r>(
    app: &VectorcraftApp,
    pass: &'r RefCell<Pass>,
    key: RowKey,
    item: Option<usize>,
    k: usize,
    e: &Effect,
    mut values: serde_json::Map<String, Value>,
) -> impl FnOnce(&mut Ui) + 'r {
    let rasterize = e.id == vectorcraft_effects::RASTERIZE;
    // Other stays picked for the effect it was picked for.
    if rasterize && app.ui.appearance_panel.other_resolution.as_ref().is_some_and(|other| other_resolution(app, key).as_ref() == Some(other)) {
        pass.borrow_mut().other_shown = raster_effects::keep_other(&mut values);
    }
    let free_distort = e.id == crate::dialogs::free_distort::FREE_DISTORT;
    let params = editor_rows(app, e, &values);
    let fields = fields_of_params(&e.id, &params, &values);
    // An effect's colors print: over a CMYK document its color rows draw the nearest printable color.
    let cmyk = crate::panels::color::cmyk_document(app);
    // A plug-in effect's editor is named as its row is, by the plug-in's name in the UI language.
    let name = crate::dialogs::plugin::effect_name(&e.id).unwrap_or_else(|| effect_label(&e.id));
    let id = e.id.clone();
    let stored_stack_order =
        if id == "distort.transform" { stored_stack_order(app, &aligned(app, json!({"item": item, "index": k})), k) } else { None };
    move |ui| {
        if free_distort {
            // The button keeps its own name: the label says what it edits.
            let edit = Field::new(tl!("Corners"))
                .side(SideLabel::new().role(FieldLabelRole::Describes))
                .show(ui, |ui, _| clicked(&Button::new(tl!("Edit…")).show(ui)))
                .inner;
            if edit == Some(true) {
                pass.borrow_mut().acts.push(Act::Dialog(item, k, id));
            }
            return;
        }
        if params.is_empty() {
            Text::new(tl!("No options")).shade(Shade::Muted).show(ui);
            return;
        }
        let out = crate::panels::color::printed_rows(ParamRows::new(name, &params, Bind::given(fields.clone())), cmyk).show(ui);
        for event in out.events.iter() {
            let (EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) = event else { continue };
            let (changed, style) = editor_edit(&id, &params, &fields, after, stored_stack_order.as_deref());
            if !changed.is_empty() || style.is_some() {
                pass.borrow_mut().acts.push(Act::Params(item, k, changed, style));
            }
            if rasterize {
                pass.borrow_mut().acts.push(Act::OtherResolution(key, raster_effects::is_other(after)));
            }
        }
        if let Some(request) = out.pick_color {
            pass.borrow_mut().acts.push(Act::PickColor(item, k, request));
        }
    }
}

/// The rows of the inline editor of effect `e` over `values` ([`editor_params`]): those of its dialog,
/// and none for Free Distort or an effect without values.
fn editor_rows(app: &VectorcraftApp, e: &Effect, values: &serde_json::Map<String, Value>) -> Vec<Param> {
    if e.id == crate::dialogs::free_distort::FREE_DISTORT || values.is_empty() {
        return vec![];
    }
    // The rows a plug-in shows depend on its values: the first list reads them, the second
    // shows them.
    let effect = EffectCx::new(app, &e.id, true);
    let opening = fields_of_params(&e.id, &effect_params(&effect, &DialogFields::new()), values);
    let mut rows = effect_params(&effect, &opening);
    // Load Texture… loads its file in the effect's dialog: the editor shows the parameters.
    if crate::dialogs::effect_params::loads_texture(&e.id) {
        rows.retain(|row| row.key != "texturePath");
    }
    // An effect with no rows of its own (a plug-in since removed) shows its values as they are.
    if rows.is_empty() {
        rows = stored_params(&effect, values);
    }
    // `effect` has no `on_art`, so that an effect with only that row still shows its stored values.
    if vectorcraft_effects::takes_on_art(&e.id)
        && let Some(on) = values.get(ON_ART).and_then(Value::as_bool)
    {
        rows.retain(|row| row.key != ON_ART);
        rows.push(on_art_row(on));
    }
    rows
}

/// What the inline editor of effect `id` sends for `rows` edited from `before` to `after`: the
/// parameters whose value changed, as the effect takes them, and the Warp style the user chose. A
/// field of a dialog's rows that the effect does not store goes the way its dialog sends it:
/// Rasterize's resolution preset as its resolution ([`params_of_rows`]), where a preset and the
/// Resolution field write one resolution as different numbers, which is no change; a Warp's Style as
/// `warpStyle` ([`take_warp_style`]).
fn editor_edit(
    id: &str,
    rows: &[Param],
    before: &DialogFields,
    after: &DialogFields,
    stored_stack_order: Option<&str>,
) -> (serde_json::Map<String, Value>, Option<String>) {
    let rasterize = id == vectorcraft_effects::RASTERIZE;
    let same = |a: &Value, b: &Value| a == b || (rasterize && a.as_f64().zip(b.as_f64()).is_some_and(|(x, y)| x == y));
    let held = params_of_rows(id, rows, before);
    let mut changed: serde_json::Map<String, Value> =
        params_of_rows(id, rows, after).into_iter().filter(|(key, v)| !held.get(key).is_some_and(|h| same(h, v))).collect();
    let style = take_warp_style(id, after, &mut changed);
    keep_chosen_stack_order(id, after, &mut changed, stored_stack_order);
    (changed, style)
}

/// The Rasterize effect in effect row `row` of the selection (of its first object, whose rows the
/// panel lists), as [`AppearancePanel::other_resolution`] holds it.
fn other_resolution(app: &VectorcraftApp, row: RowKey) -> Option<OtherResolution> {
    let (item, k) = row.effect()?;
    let n = first_subject(app)?;
    let e = n.appearance.effects_at(item)?.get(k)?;
    let st = app.session.active()?;
    Some(OtherResolution { doc: st.uid, subjects: st.selection.subjects().to_vec(), row, effect: (e.id.clone(), e.params.clone()) })
}

/// The rows of the list, in order: the object row, the note of a mixed selection, then the stack
/// of the object (its fills and strokes with their open Opacity and effect rows, the Contents row
/// in its slot, the object's effects and Opacity) or of new art.
struct StackRows {
    rows: Vec<StackRow>,
    read_only_items: bool,
}

fn panel_rows(app: &VectorcraftApp, node: Option<&Node>, new_art: &Appearance, mix: Option<&Mixed>, edit_rows: bool) -> StackRows {
    let mut rows = StackRows::new(node, new_art, mix, &app.ui.appearance_panel.open);
    if type_paths_selected(app) {
        rows.restrict_type_path();
    }
    if !edit_rows {
        rows.restrict_edits();
    }
    rows
}

/// One row of [`StackRows`].
struct StackRow {
    key: RowKey,
    depth: usize,
    /// The eye: on, and whether it toggles.
    eye: Option<(bool, bool)>,
    open: bool,
}

impl StackRows {
    fn restrict_edits(&mut self) {
        self.read_only_items = true;
        for row in &mut self.rows {
            row.eye = row.eye.map(|(on, _)| (on, false));
        }
    }

    /// Type paths expose item opacity but have no editable object opacity or effect controls.
    fn restrict_type_path(&mut self) {
        self.rows.retain(|row| row.key != RowKey::Opacity);
        for row in &mut self.rows {
            if row.key.effect().is_some() {
                row.eye = row.eye.map(|(on, _)| (on, false));
            }
        }
    }

    /// The rows of `node`, or of `new_art` with nothing selected; `mix`: a mixed selection (`node`
    /// its first object), which lists only the rows its objects share and no Contents row (each
    /// object's differs).
    fn new(node: Option<&Node>, new_art: &Appearance, mix: Option<&Mixed>, open: &HashSet<RowKey>) -> Self {
        let mut rows = vec![];
        let mut push = |key: RowKey, depth: usize, eye: Option<(bool, bool)>| rows.push(StackRow { key, depth, eye, open: open.contains(&key) });
        push(RowKey::Object, 0, None);
        let Some(n) = node else {
            for (i, it) in new_art.items.iter().enumerate().rev() {
                push(RowKey::NewArtItem(i), 0, Some((it.visible(), false)));
                for (k, e) in it.effects().iter().enumerate() {
                    push(RowKey::NewArtEffect(Some(i), k), 1, Some((e.visible, false)));
                }
            }
            for (k, e) in new_art.effects.iter().enumerate() {
                push(RowKey::NewArtEffect(None, k), 0, Some((e.visible, false)));
            }
            push(RowKey::NewArtOpacity, 0, Some((true, false)));
            return StackRows { rows, read_only_items: false };
        };
        if let Some(m) = mix {
            push(RowKey::Mixed, 0, None);
            if m.shared.items.is_empty() && m.shared.effects.is_empty() {
                return StackRows { rows, read_only_items: false };
            }
        }
        let contents = n.contents_label().is_some() && mix.is_none();
        let below = n.appearance.contents_at();
        for (i, it) in n.appearance.items.iter().enumerate().rev() {
            if mix.is_some_and(|m| !m.shared.has_item(i)) {
                continue;
            }
            // The Contents row sits right above the items painted below the members.
            if contents && i + 1 == below {
                push(RowKey::Contents, 0, Some((true, false)));
            }
            push(RowKey::Item(i), 0, Some((it.visible(), true)));
            if open.contains(&RowKey::Item(i)) {
                push(RowKey::ItemOpacity(i), 1, Some((true, false)));
                for (k, e) in it.effects().iter().enumerate() {
                    push(RowKey::ItemEffect(i, k), 1, Some((e.visible, true)));
                }
            }
        }
        if contents && below == 0 {
            push(RowKey::Contents, 0, Some((true, false)));
        }
        for (k, e) in n.appearance.effects.iter().enumerate() {
            if mix.is_none_or(|m| m.shared.has_effect(k)) {
                push(RowKey::Effect(k), 0, Some((e.visible, true)));
            }
        }
        push(RowKey::Opacity, 0, Some((true, false)));
        StackRows { rows, read_only_items: false }
    }

    /// The keys in display order.
    fn keys(&self) -> Vec<RowKey> {
        self.rows.iter().map(|row| row.key).collect()
    }
}

impl DisplayOrder<RowKey> for StackRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> RowKey {
        self.rows.get(at).map_or(RowKey::Object, |row| row.key)
    }

    fn depth(&self, at: usize) -> usize {
        self.rows.get(at).map_or(0, |row| row.depth)
    }

    fn has_children(&self, at: usize) -> bool {
        self.rows.get(at).is_some_and(|row| row.key.has_children())
    }

    fn open(&self, at: usize) -> bool {
        self.rows.get(at).is_some_and(|row| row.open)
    }

    /// Notes, new art and read-only item and effect rows display values without receiving focus.
    fn enabled(&self, at: usize) -> bool {
        self.rows.get(at).is_some_and(|row| match row.key {
            RowKey::Mixed | RowKey::NewArtItem(_) | RowKey::NewArtEffect(..) | RowKey::NewArtOpacity => false,
            RowKey::Item(_) | RowKey::ItemOpacity(_) => !self.read_only_items,
            RowKey::ItemEffect(..) | RowKey::Effect(_) => row.eye.is_some_and(|(_, enabled)| enabled),
            _ => true,
        })
    }
}

impl ItemSource<RowKey> for StackRows {
    fn toggled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == EYE && self.rows.get(at).and_then(|row| row.eye).is_some_and(|(on, _)| on)
    }

    fn toggle_enabled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == EYE && self.rows.get(at).and_then(|row| row.eye).is_some_and(|(_, toggles)| toggles)
    }
}

/// The first subject's appearance owner, as the `Arc` the document holds.
pub(crate) fn first_subject(app: &VectorcraftApp) -> Option<std::sync::Arc<Node>> {
    let st = app.session.active()?;
    // A selected type path lists as a path with its own fill and stroke.
    if st.selection.is_type_paths() {
        let n = st.doc.node(*st.selection.objects.first()?)?;
        return type_path_node(n).map(std::sync::Arc::new);
    }
    let owner = app.session.first_appearance_subject()?;
    super::layers::node_arc(&st.doc, owner.id)
}

/// Type `n`'s type path as the path the panel lists while it is selected: its frame or path with
/// its own fills and strokes, `n`'s id. `None` for point type and anything else.
fn type_path_node(n: &Node) -> Option<Node> {
    let vectorcraft_doc::NodeKind::Text(t) = &n.kind else { return None };
    Some(Node::path(n.id, t.type_path_outline()?, t.type_path_paint.as_deref().cloned().unwrap_or_default()))
}

/// The selection as the Control bar and the object row name it: "No Selection", the kind ("Path",
/// "Type", "Layer"…) of the object, or targeted layer, the panel lists, or of every selected
/// object when they are all of one kind, else "Mixed Objects".
#[cfg(test)]
pub(crate) fn object_label(app: &VectorcraftApp) -> &'static str {
    object_label_and_count(app).0
}

fn object_label_and_count(app: &VectorcraftApp) -> (&'static str, usize) {
    // A selected type path reads as a path.
    if type_paths_selected(app) {
        return ("Path", app.session.appearance_selection().count());
    }
    let mut kinds = app.session.appearance_selection().map(Node::kind_label);
    let Some(first) = kinds.next() else { return ("No Selection", 0) };
    let mut count = 1;
    let mut all_same = true;
    for kind in kinds {
        count += 1;
        all_same &= kind == first;
    }
    (if all_same { first } else { "Mixed Objects" }, count)
}

/// The selected objects the panel lists (several, at least one differing from the first in
/// appearance, opacity or blend mode): what their stacks share, and whether their opacity and blend
/// mode differ. `None` for one object, or several alike.
fn mixed(app: &VectorcraftApp) -> Option<Mixed> {
    // Selected type paths list the first one's fill and stroke.
    if type_paths_selected(app) {
        return None;
    }
    let nodes: Vec<&Node> = app.session.appearance_selection().collect();
    let (first, rest) = nodes.split_first()?;
    let transparency = rest.iter().any(|n| n.opacity != first.opacity || n.blend != first.blend);
    let stacks_differ = rest.iter().any(|n| n.appearance != first.appearance);
    if !transparency && !stacks_differ {
        return None;
    }
    let aps: Vec<&vectorcraft_doc::Appearance> = nodes.iter().map(|n| &*n.appearance).collect();
    let fills_differ = rest.iter().any(|n| n.appearance.fill_paint() != first.appearance.fill_paint());
    let object_effects_match = rest.iter().all(|n| n.appearance.same_effect_rows(&first.appearance));
    Some(Mixed {
        shared: vectorcraft_doc::appearance::SharedStack::of(&aps),
        transparency,
        fills_differ,
        object_effects_match,
        edit_rows: !stacks_differ || app.session.can_edit_aligned_appearance_rows(),
        effect_targets_match: app.session.can_reorder_selected_effects(),
    })
}

/// A mixed selection as the panel lists it ([`mixed`]).
struct Mixed {
    /// The fills, strokes and effects the objects share: the rows listed.
    shared: vectorcraft_doc::appearance::SharedStack,
    /// The objects' opacity or blend mode differ: the Opacity row reads "Mixed".
    transparency: bool,
    /// Their topmost fills differ: the object row shows no fill chip.
    fills_differ: bool,
    /// All objects have the same complete, ordered object effect list.
    object_effects_match: bool,
    /// Aligned row edits can use the displayed stack as their reference.
    edit_rows: bool,
    /// The command edits the same subjects whose rows the panel shows.
    effect_targets_match: bool,
}

/// Path geometry counts across the outermost selected objects, cached on [`Summary`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PathCounts {
    pub anchors: usize,
    pub closed_paths: usize,
    pub open_paths: usize,
}

fn count_path_geometry(n: &Node, counts: &mut PathCounts, seen: &mut HashSet<NodeId>) {
    if !seen.insert(n.id) {
        return;
    }
    if let vectorcraft_doc::NodeKind::Path { path, guide: false, .. } = &n.kind {
        for sp in &path.subpaths {
            if sp.anchors.is_empty() {
                continue;
            }
            counts.anchors += sp.anchors.len();
            if sp.closed {
                counts.closed_paths += 1;
            } else {
                counts.open_paths += 1;
            }
        }
    } else if let Some(children) = n.children() {
        for c in children {
            count_path_geometry(c, counts, seen);
        }
    }
}

fn path_counts(app: &VectorcraftApp) -> PathCounts {
    let mut counts = PathCounts::default();
    let mut seen = HashSet::new();
    if type_paths_selected(app) {
        for n in app.session.appearance_selection() {
            if let Some(tp) = type_path_node(n) {
                count_path_geometry(&tp, &mut counts, &mut seen);
            }
        }
        return counts;
    }
    for n in app.session.appearance_selection() {
        count_path_geometry(n, &mut counts, &mut seen);
    }
    counts
}

/// The selection's [`object_label`] and [`mixed`] summary for the active document as of one
/// revision and one list of appearance subjects ([`vectorcraft_doc::Selection::subjects`]), shared by
/// the Control bar and the Appearance panel ([`summary`]).
pub(crate) struct Summary {
    uid: u64,
    revision: u64,
    subjects: Vec<NodeId>,
    /// An explicit target keeps its own stack even when the subject IDs stay the same.
    target: Option<NodeId>,
    /// The subjects are selected as type paths ([`vectorcraft_doc::Selection::is_type_paths`]).
    type_paths: bool,
    /// [`object_label`] of these subjects.
    pub(crate) label: &'static str,
    /// Number of appearance subjects represented by [`Self::label`] (outermost selected objects,
    /// with a group counting as one).
    pub(crate) count: usize,
    /// [`mixed`] of these subjects, worked out the first time the Appearance panel asks for it.
    mixed: OnceLock<Option<Mixed>>,
    /// [`PathCounts`] of these subjects, worked out lazily when the Control bar tooltip asks for it.
    path_counts: OnceLock<PathCounts>,
}

impl Summary {
    /// [`mixed`] of the subjects this summary was made for.
    fn mixed<'a>(&'a self, app: &VectorcraftApp) -> Option<&'a Mixed> {
        self.mixed.get_or_init(|| mixed(app)).as_ref()
    }

    /// Anchor point, closed path, and open path counts across these subjects.
    pub(crate) fn path_counts(&self, app: &VectorcraftApp) -> PathCounts {
        *self.path_counts.get_or_init(|| path_counts(app))
    }
}

/// The active document's [`Summary`], made again only when the document changes (its id or its
/// revision) or the appearance subjects or target mode change; kept in
/// `CanvasCache::appearance_summary`. `None` with no document open.
pub(crate) fn summary(app: &mut VectorcraftApp) -> Option<Arc<Summary>> {
    let st = app.session.active()?;
    let subjects = st.selection.subjects();
    let type_paths = st.selection.is_type_paths();
    if let Some(s) = &app.canvas.appearance_summary
        && s.uid == st.uid
        && s.revision == st.revision
        && s.subjects == subjects
        && s.target == st.selection.target
        && s.type_paths == type_paths
    {
        return Some(s.clone());
    }
    let (label, count) = object_label_and_count(app);
    let s = Arc::new(Summary {
        uid: st.uid,
        revision: st.revision,
        subjects: subjects.to_vec(),
        target: st.selection.target,
        type_paths,
        label,
        count,
        mixed: OnceLock::new(),
        path_counts: OnceLock::new(),
    });
    app.canvas.appearance_summary = Some(s.clone());
    Some(s)
}

fn stacks_differ(app: &VectorcraftApp) -> bool {
    let mut aps = app.session.appearance_selection().map(|n| &n.appearance);
    aps.next().is_some_and(|first| aps.any(|a| a != first))
}

/// Add `aligned` when item or effect indices refer to the shared rows of different stacks.
pub(super) fn aligned(app: &VectorcraftApp, mut params: Value) -> Value {
    if stacks_differ(app)
        && let Some(m) = params.as_object_mut()
    {
        m.insert("aligned".into(), json!(true));
    }
    params
}

/// Shows or hides a fill/stroke or effect: its eye was clicked.
fn toggle_eye(app: &mut VectorcraftApp, key: RowKey, on: bool) {
    if !can_edit_rows(app) || (type_paths_selected(app) && key.effect().is_some()) {
        return;
    }
    let (cmd, params) = match key {
        RowKey::Item(i) => ("appearance.setItem", json!({"index": i, "visible": on})),
        RowKey::Effect(k) => ("effect.setParams", json!({"item": null, "index": k, "visible": on})),
        RowKey::ItemEffect(i, k) => ("effect.setParams", json!({"item": i, "index": k, "visible": on})),
        _ => return,
    };
    app.run(cmd, aligned(app, params)).ok();
}

/// A double click (or Enter) on a row of `n`: Contents targets the members, Characters opens the
/// Color panel on the characters' paint, an effect row edits the effect.
fn activate(app: &mut VectorcraftApp, n: &Node, key: RowKey) {
    match key {
        RowKey::Contents => {
            select_row(app, Sel::Contents);
            match n.kind {
                vectorcraft_doc::NodeKind::Text(_) => open_row_popup(app, "color", key),
                vectorcraft_doc::NodeKind::Image(_) => {}
                _ => {
                    app.run("appearance.targetContents", json!({"displayed": true})).ok();
                }
            }
        }
        RowKey::Effect(_) | RowKey::ItemEffect(..) => edit_effect(app, n, key),
        _ => {}
    }
}

/// Edits effect row `key` of `n`: its settings dialog, or the inline editor of an effect without
/// settings.
fn edit_effect(app: &mut VectorcraftApp, n: &Node, key: RowKey) {
    if !can_edit_stack(app) || !can_edit_rows(app) {
        return;
    }
    let Some((item, k)) = key.effect() else { return };
    let Some(id) = n.appearance.effects_at(item).and_then(|fx| fx.get(k)).map(|e| e.id.clone()) else { return };
    select_row(app, key.sel());
    if has_options(&id) {
        super::run_or_report(app, "effect.dialog", aligned(app, json!({"effect": id, "index": k, "item": item})));
    } else {
        let open = &mut app.ui.appearance_panel.open;
        if !open.remove(&key) {
            open.insert(key);
        }
    }
}

/// A row's name link was clicked: the row is selected and the panel that edits it opens as its
/// popover (an effect edits itself; a fill with a gradient opens the Gradient panel on its stops); new art's
/// Fill:/Stroke: first makes that paint of the next object the one the Color panel edits.
fn follow_link(app: &mut VectorcraftApp, node: Option<&Node>, key: RowKey) {
    match key {
        RowKey::Item(i) => {
            select_row(app, Sel::Item(i));
            let item = node.and_then(|n| n.appearance.items.get(i));
            let stroke = item.is_some_and(|it| !it.is_fill());
            let gradient = item.is_some_and(|it| matches!(it.paint(), Paint::Gradient(_)));
            let panel = match (stroke, gradient) {
                (true, _) => "stroke",
                (false, true) => "gradient",
                (false, false) => "color",
            };
            open_row_popup(app, panel, key);
        }
        RowKey::ItemOpacity(_) | RowKey::Opacity => {
            select_row(app, key.sel());
            open_row_popup(app, "transparency", key);
        }
        RowKey::Contents => {
            select_row(app, Sel::Contents);
            open_row_popup(app, "character", key);
        }
        RowKey::Effect(_) | RowKey::ItemEffect(..) => {
            if let Some(n) = node {
                edit_effect(app, n, key);
            }
        }
        RowKey::NewArtItem(i) => {
            let fill = app.session.new_art().items.get(i).is_some_and(AppearanceItem::is_fill);
            app.run("paint.toggleActive", json!({ "fill": fill })).ok();
            open_row_popup(app, if fill { "color" } else { "stroke" }, key);
        }
        _ => {}
    }
}

/// A row's swatch was clicked: Shift opens the Color panel on its paint (selecting its row, or for
/// new art making that paint the one the Color panel edits); a plain click shows or hides the
/// document's swatches.
fn swatch_pressed(app: &mut VectorcraftApp, key: RowKey, painted: Painted, shift: bool) {
    match painted {
        Painted::CharactersFill { .. } => {
            select_row(app, Sel::Contents);
            // A second click still opens the same swatches, including when used as a double-click.
            let panel = &mut app.ui.appearance_panel;
            panel.reveal_swatch = panel.swatches_for != Some(key) || panel.characters_swatch_target != Some(painted);
            panel.swatches_for = Some(key);
            panel.characters_swatch_target = Some(painted);
            return;
        }
        _ if !shift => {
            let panel = &mut app.ui.appearance_panel;
            panel.swatches_for = (panel.swatches_for != Some(key)).then_some(key);
            panel.reveal_swatch = panel.swatches_for.is_some();
            return;
        }
        Painted::Item(i) => select_row(app, Sel::Item(i)),
        Painted::NewArt { fill } => {
            app.run("paint.toggleActive", json!({ "fill": fill })).ok();
        }
    }
    open_row_popup(app, "color", key);
}

/// Opens panel `id` as the popover of row `row`. A panel showing already (in the dock, a floating
/// window or an icon column's flyout) opens no popover.
fn open_row_popup(app: &mut VectorcraftApp, id: &str, row: RowKey) {
    let showing = crate::panel_docking::showing(&app.ui, id);
    app.ui.transient_panel = (!showing).then(|| id.to_string());
    app.ui.appearance_panel.popup_row = (!showing).then_some(row);
}

/// Puts a row's popover away.
fn close_row_popup(app: &mut VectorcraftApp) {
    app.ui.transient_panel = None;
    app.ui.appearance_panel.popup_row = None;
}

/// A panel that was hidden shows again without the popovers it had open. A sizing pass alone leaves them: it shares
/// its frame, or follows the last one, with the passes that draw the rows. Run in every frame the panel is on screen,
/// outside its memoized body, which a frame may replay without running.
pub(crate) fn put_popups_away_if_hidden(app: &mut VectorcraftApp, ui: &Ui) {
    let frame = ui.ctx().cumulative_frame_nr();
    if app.ui.appearance_panel.shown_in.replace(frame).is_some_and(|last| last.saturating_add(1) < frame) {
        app.ui.appearance_panel.swatches_for = None;
        if app.ui.appearance_panel.popup_row.is_some() {
            close_row_popup(app);
        }
    }
}

/// The popover a row's link opened: its panel beside the panel body `body` (before it, else after
/// it when there is no room), level with the row's link (`links`), so it shows which row it
/// belongs to. Escape, a press outside, the row leaving the view or the panel showing elsewhere
/// puts it away.
fn show_row_popup(app: &mut VectorcraftApp, ui: &mut Ui, links: &[(RowKey, egui::Response)], body: Rect) {
    let (Some(row), Some(id)) = (app.ui.appearance_panel.popup_row, app.ui.transient_panel.clone()) else { return };
    let opener = links.iter().find(|(key, _)| *key == row).map(|(_, response)| response);
    let Some(opener) = opener.filter(|_| !crate::panel_docking::showing(&app.ui, &id)) else { return close_row_popup(app) };
    let band = Rect::from_x_y_ranges(body.x_range(), opener.rect.y_range());
    let label = crate::state::all_panels().find(|(p, _)| *p == id).map_or(id.as_str(), |(_, l)| l).to_string();
    let mut open = true;
    Popover::new(tl!(&label).to_string(), Bind::bound(&mut open))
        .opened_by(opener)
        .overlay(|o| o.place(Place::anchored(Anchor::Rect(band), Side::Start, Align::Start).flipping_across()))
        .show(ui, |ui, _| {
            // The popover already measures and scrolls its body. Give the form its dock width.
            Stack::new().width(LeastWidth::DockColumn).show(ui, |ui, _| super::show_icon_panel(app, ui, &id));
        });
    if !open {
        close_row_popup(app);
    }
}

/// The swatches a row's swatch shows (`swatches`: the swatches shown, with what they paint and the swatch their paint
/// comes from), with that swatch chosen, under an eyedropper that samples a color from the art into the same paint
/// ([`sampled_paint`]); a pick, the eyedropper or a press outside puts them away, as does the row leaving the view.
fn show_swatch_popup(app: &mut VectorcraftApp, ui: &mut Ui, swatches: &[(RowKey, Painted, Option<String>, egui::Response)]) {
    let panel = &mut app.ui.appearance_panel;
    let Some(row) = panel.swatches_for else { return };
    let Some((_, target, current, opener)) = swatches.iter().find(|(key, target, _, _)| {
        *key == row && (!matches!(target, Painted::CharactersFill { .. }) || panel.characters_swatch_target == Some(*target))
    }) else {
        app.ui.appearance_panel.swatches_for = None;
        return;
    };
    let reveal = std::mem::take(&mut panel.reveal_swatch);
    let mut open = true;
    let mut sampled = false;
    let picked = Popover::new(tl!("Swatches"), Bind::bound(&mut open))
        .opened_by(opener)
        .show(ui, |ui, _| {
            sampled = sampled_paint(app, *target).is_some_and(|fill| super::dropper_button(app, ui, super::paint_dropper_tip(fill)));
            swatch_picker(app, ui, *target, current.as_deref(), reveal)
        })
        .inner;
    if !open || sampled || picked == Some(true) {
        app.ui.appearance_panel.swatches_for = None;
    }
    if sampled {
        sample_into(app, *target);
    }
}

/// Returns `Some(true)` for a fill eyedropper, `Some(false)` for a stroke eyedropper, or `None` if hidden.
/// Highlighted characters take precedence over object fill and stroke rows when sampling.
/// Fill and stroke rows also hide the eyedropper when selected objects have different stacks,
/// because the pick cannot skip objects without a matching row as `appearance.setItem {aligned}` does.
/// Type path rows hide it because sampling can fall back to the topmost row of the same kind.
/// The Characters row offers an eyedropper for type selected alone with no fill row of its own.
/// On selected art, the eyedropper is hidden when the active tool uses the color for its own paint.
fn sampled_paint(app: &VectorcraftApp, target: Painted) -> Option<bool> {
    let on_art = |fill: &bool| !app.session.tool_paints(!*fill);
    match target {
        Painted::Item(_) if type_paths_selected(app) || app.session.proxy_text_selection().is_some() || stacks_differ(app) => None,
        Painted::Item(index) => first_subject(app)?.appearance.items.get(index).map(AppearanceItem::is_fill).filter(on_art),
        Painted::NewArt { fill } => Some(fill),
        Painted::CharactersFill { node, .. } => {
            let st = app.session.active()?;
            let own_fill = st.doc.node(node)?.appearance.items.iter().any(AppearanceItem::is_fill);
            (!own_fill && st.selection.subjects() == [node]).then_some(true).filter(on_art)
        }
    }
}

/// Arms the Eyedropper for one pick into `target`, whose row becomes the active one.
fn sample_into(app: &mut VectorcraftApp, target: Painted) {
    let (cmd, params) = match target {
        Painted::Item(index) => {
            select_row(app, Sel::Item(index));
            // An active row stays active when the other proxy comes to the front: this brings the row's own forward.
            ("appearance.setActiveItem", json!({ "index": index }))
        }
        Painted::NewArt { fill } => ("paint.toggleActive", json!({ "fill": fill })),
        Painted::CharactersFill { .. } => {
            select_row(app, Sel::Contents);
            ("paint.toggleActive", json!({ "fill": true }))
        }
    };
    super::gradient::arm_eyedropper(app, "paint", Some((cmd, params)));
}

/// Does the effect have a dialog (any parameters, or a Pathfinder effect's Pathfinder Options)?
fn has_options(id: &str) -> bool {
    vectorcraft_effects::takes_pathfinder_options(id)
        || vectorcraft_effects::default_params(id).is_some_and(|d| d.as_object().is_some_and(|o| !o.is_empty()))
}

/// The values the inline editor lists: the effect's own values over its defaults, as the numbers and
/// switches that it draws with, with earlier keys in their current form (Scribble's one `variation` as
/// its Path Overlap and Spacing variations) and, as its dialog shows it, Rasterize's resolution as its
/// preset.
fn editor_params(e: &Effect) -> serde_json::Map<String, Value> {
    let mut values = match vectorcraft_effects::drawn_params(&e.id, &e.params) {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    if e.id == vectorcraft_effects::addons::halftone::HALFTONE {
        crate::dialogs::halftone::canonical_choices(&mut values);
    } else if e.id == vectorcraft_effects::RASTERIZE {
        raster_effects::preset_of(&mut values);
    } else if e.id == "distort.transform" {
        values.entry("stackOrder").or_insert_with(|| json!("below"));
    }
    values
}

/// The paint a swatch sets. A Characters popover belongs to the text and document that opened it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Painted {
    Item(usize),
    NewArt { fill: bool },
    CharactersFill { document: (u64, u64), node: NodeId },
}

/// The swatches of one version of a document: the swatch picker's presets.
#[derive(MemoProps)]
struct DocSwatches<'a> {
    uid: u64,
    revision: u64,
    #[memo_props(
        covered_by = "revision",
        reason = "a document version's swatches and color mode are fixed, and a color settings change is a new revision"
    )]
    doc: &'a Document,
}

/// The document's swatches (its own, then its groups') with their paints.
fn doc_swatches(doc: &Document) -> impl Iterator<Item = (&String, &Paint)> {
    doc.swatches.iter().chain(doc.swatch_groups.iter().flat_map(|g| &g.swatches)).map(|s| (&s.name, &s.paint))
}

/// The document's swatches (its own, then its groups') as chips, with `current` (the swatch the target's paint comes
/// from) chosen and revealed when `reveal` requests it; a pick paints `target`. Each chip shows its paint as
/// [`shown_paint`] and [`printable_paint`] give it. Whether a swatch was picked.
fn swatch_picker(app: &mut VectorcraftApp, ui: &mut Ui, target: Painted, current: Option<&str>, reveal: bool) -> bool {
    // The source borrows the document until it drops, before the pick runs its command.
    let (name, none) = {
        let Some(st) = app.session.active() else { return false };
        let fns = PresetFns::<DocSwatches<'_>, String>::new(|s, _| {
            let cmyk = s.doc.color_mode == ColorMode::Cmyk;
            doc_swatches(s.doc)
                .map(|(name, paint)| {
                    let face = paint_preview::rect_face(&printable_paint(cmyk, &shown_paint(s.doc, paint)));
                    PresetRow::item(name.clone(), name.clone(), 0).preview_face(ThumbAspect::SQUARE, face)
                })
                .collect()
        })
        .can_rename(|_, _| false);
        let source = PresetSource::new(DocSwatches { uid: st.uid, revision: st.revision, doc: &st.doc }, fns);
        let chosen = current.map(str::to_owned).map_or_else(Selection::default, Selection::single);
        let mut browser = PresetBrowser::new(tl!("Swatches"), Bind::given(PresetState::default()), &source)
            .selection(Bind::given(chosen))
            .tiles(PresetTiles::Chips)
            .view_lock(PresetView::Grid)
            .row_menu(PresetRowMenu::Off)
            .columns(SWATCH_COLUMNS)
            .max_rows(SWATCH_ROWS);
        if let Some(name) = current.filter(|_| reveal) {
            browser = browser.reveal(name.to_owned());
        }
        let out = browser.show(ui);
        let picked = out.events.into_iter().find_map(|event| match event {
            PresetEvent::Select { key, .. } | PresetEvent::Activate { key, .. } => Some(key),
            _ => None,
        });
        let Some(name) = picked else { return false };
        let none = doc_swatches(&st.doc).any(|(n, p)| *n == name && p.is_none());
        (name, none)
    };
    let paint = if none { json!({"none": true}) } else { json!({ "swatch": name }) };
    let (cmd, mut params) = match target {
        Painted::Item(index) => ("appearance.setItem", json!({ "index": index })),
        // With nothing selected these set up the next object drawn.
        Painted::NewArt { fill: true } => ("paint.setFill", json!({})),
        Painted::NewArt { fill: false } => ("paint.setStroke", json!({})),
        Painted::CharactersFill { node, .. } => {
            let params = if super::character::text_editing(app).is_some_and(|(id, start, end)| id == node && start != end) {
                json!({"target": "contents"})
            } else {
                json!({"target": "contents", "id": node.0})
            };
            ("paint.setFill", params)
        }
    };
    if let (Some(p), Some(extra)) = (params.as_object_mut(), paint.as_object()) {
        p.extend(extra.clone());
    }
    // On a mixed selection, the row is the first object's: each other one paints its equal one.
    let params = if matches!(target, Painted::Item(_)) { aligned(app, params) } else { params };
    app.run(cmd, params).ok();
    true
}

/// The footer: Add New Stroke, Add New Fill and Add New Effect at the start; Clear Appearance,
/// Duplicate Selected Item and Delete Selected Item at the end, the last two taking rows of the
/// list `list` dropped on them, also while disabled.
fn footer_bar(has: bool, edit_rows: bool, can: bool, can_delete: bool, list: egui::Id) -> FooterBar {
    let icon = |name: &'static str| IconSpec::svg(IconId::new(name));
    let drops =
        move |copy: bool| move |drag: &ListDrag<RowKey>| has && edit_rows && drag.list == list && button_drop_command(&drag.keys, copy).is_some();
    FooterBar::actions([
        FooterAction::new(icon("dc-new-stroke"), tl!("Add New Stroke")).enabled(has),
        FooterAction::new(icon("dc-new-fill"), tl!("Add New Fill")).enabled(has),
        FooterAction::new(icon("dc-fx"), tl!("Add New Effect")).enabled(has).popup(PopupKind::Menu),
        FooterAction::new(icon("trash-2"), tl!("Delete Selected Item")).enabled(can_delete).takes_drops_disabled(true).accepts_drops(drops(false)),
        FooterAction::new(icon("dc-new-item"), tl!("Duplicate Selected Item")).enabled(can).takes_drops_disabled(true).accepts_drops(drops(true)),
        FooterAction::new(icon("dc-clear"), tl!("Clear Appearance")).enabled(has),
    ])
    .at_start(ADD_EFFECT + 1)
}

/// Rows `keys` of `n` dropped on Duplicate Selected Item (`copy`) or Delete Selected Item are
/// copied or removed, as rows dropped on the Layers panel's buttons are, and the selection follows
/// ([`highlight_copies`], [`highlight_after_removal`]); `sel` is the active row.
fn drop_on_footer(app: &mut VectorcraftApp, n: &Node, sel: Sel, keys: &[RowKey], copy: bool) {
    let Some((cmd, params)) = button_drop_command(keys, copy) else { return };
    let gone: Vec<usize> = params["indices"].as_array().map(|a| a.iter().filter_map(Value::as_u64).map(|k| k as usize).collect()).unwrap_or_default();
    let rows = effects_of(keys).map_or(Rows::Items, |(list, _)| Rows::Effects(list));
    if app.run(cmd, aligned(app, params)).is_err() {
        return;
    }
    if copy {
        return highlight_copies(app, n, sel, rows, &gone);
    }
    // When the active effect was among them, its fill/stroke (or nothing) is selected; the engine
    // clears or renumbers the active fill/stroke itself.
    let active_gone = match (rows, sel) {
        (Rows::Effects(None), Sel::Effect(a)) => gone.contains(&a),
        (Rows::Effects(Some(i)), Sel::ItemEffect(j, a)) => i == j && gone.contains(&a),
        _ => false,
    };
    match rows {
        Rows::Effects(item) if active_gone => select_row(app, item.map_or(Sel::None, Sel::Item)),
        _ => highlight_after_removal(app, n, sel, rows, &gone),
    }
}

/// After the rows `gone` of kind `rows` were removed while the active row `sel` survived, the active
/// row, the picked rows and the anchor move up past the removed rows below them; removed rows drop
/// out. `n` is the object as it was before the removal.
fn highlight_after_removal(app: &mut VectorcraftApp, n: &Node, sel: Sel, rows: Rows, gone: &[usize]) {
    if sel.rows().is_some_and(|(r, _)| r != rows) {
        return;
    }
    let held = list_selection(app, n, sel);
    let shift = |k: usize| (!gone.contains(&k)).then(|| k - gone.iter().filter(|g| **g < k).count());
    let moved = |key: &RowKey| key.sel().rows().filter(|(r, _)| *r == rows).and_then(|(_, k)| shift(k)).map(|k| rows.key(k));
    // A fill/stroke's Opacity row stays selected (renumbered) while its fill/stroke survives.
    let lead = match (sel, rows) {
        (Sel::ItemOpacity(i), Rows::Items) => shift(i).map(RowKey::ItemOpacity),
        _ => RowKey::of(sel).and_then(|key| moved(&key)),
    };
    let mut items: Vec<RowKey> = held.items.iter().filter_map(moved).collect();
    if let Some(lead) = lead.filter(|lead| !items.contains(lead)) {
        items.push(lead);
    }
    let anchor = held.anchor.and_then(|anchor| moved(&anchor)).or(lead);
    set_active(app, lead.map_or(Sel::None, RowKey::sel));
    app.ui.appearance_panel.selection = Selection::new(items, lead, anchor);
}

/// The fill/stroke rows of `keys`, ascending, when every one is one.
fn items_of(keys: &[RowKey]) -> Option<Vec<usize>> {
    let mut set = keys
        .iter()
        .map(|key| match key {
            RowKey::Item(i) => Some(*i),
            _ => None,
        })
        .collect::<Option<Vec<usize>>>()?;
    set.sort_unstable();
    (!set.is_empty()).then_some(set)
}

/// The effect list (`None`: the object's) and positions, ascending, of `keys`, when every one is
/// an effect row of one list.
fn effects_of(keys: &[RowKey]) -> Option<(Option<usize>, Vec<usize>)> {
    let mut found = keys.iter().map(|key| key.effect());
    let (list, first) = found.next()??;
    let mut set = vec![first];
    for effect in found {
        let (other, k) = effect?;
        if other != list {
            return None;
        }
        set.push(k);
    }
    set.sort_unstable();
    Some((list, set))
}

/// The command the rows `keys` dropped on Duplicate Selected Item (`copy`) or Delete Selected Item
/// run: the dragged fills/strokes, or effects of one list. The Contents row and the other rows are
/// neither copied nor removed (None).
fn button_drop_command(keys: &[RowKey], copy: bool) -> Option<(&'static str, Value)> {
    if let Some(indices) = items_of(keys) {
        return Some((if copy { "appearance.duplicateItem" } else { "appearance.removeItem" }, json!({ "indices": indices })));
    }
    let (item, indices) = effects_of(keys)?;
    Some((if copy { "effect.duplicate" } else { "effect.remove" }, json!({"item": item, "indices": indices})))
}

/// Duplicate the picked fills/strokes or effects of `node` with `sel` active: each copy shows right
/// above its row and the copies are picked ([`highlight_copies`]).
fn duplicate_selected(app: &mut VectorcraftApp, node: Option<&Node>, sel: Sel) -> Result<(), String> {
    let Some(n) = node else { return Ok(()) };
    let (rows, indices) = match selected_effects(app, n, sel) {
        Some((item, ks)) => (Rows::Effects(item), ks),
        None if matches!(sel, Sel::Item(_)) => (Rows::Items, selected_items(app, n, sel)),
        None => return Ok(()),
    };
    let (cmd, params) = match rows {
        Rows::Effects(item) => ("effect.duplicate", json!({"item": item, "indices": indices})),
        Rows::Items => ("appearance.duplicateItem", json!({ "indices": indices })),
    };
    app.run(cmd, aligned(app, params))?;
    highlight_copies(app, n, sel, rows, &indices);
    Ok(())
}

/// After the rows `dup` of kind `rows` were copied in place, the copies are picked, as the Layers
/// panel picks its duplicates: each shows right above its original, a fill/stroke's at the next
/// paint index, an effect's where the original was (the original one below it). The copy of the
/// active row `sel` becomes active (else the first copy), the copy of the anchor the anchor. `n`
/// is the object as it was before the copy.
fn highlight_copies(app: &mut VectorcraftApp, n: &Node, sel: Sel, rows: Rows, dup: &[usize]) {
    let below = |k: usize| dup.iter().filter(|d| **d < k).count();
    let copy = |k: usize| match rows {
        Rows::Items => k + below(k) + 1,
        Rows::Effects(_) => k + below(k),
    };
    let held = list_selection(app, n, sel);
    let copied = |key: &RowKey| key.sel().rows().filter(|(r, k)| *r == rows && dup.contains(k)).map(|(_, k)| rows.key(copy(k)));
    // The copies of the picked rows in their order, then any other copied row.
    let mut items: Vec<RowKey> = held.items.iter().filter_map(copied).collect();
    for c in dup.iter().map(|k| rows.key(copy(*k))) {
        if !items.contains(&c) {
            items.push(c);
        }
    }
    let lead = RowKey::of(sel).and_then(|key| copied(&key)).or(items.first().copied());
    let anchor = held.anchor.and_then(|anchor| copied(&anchor)).or(lead);
    set_active(app, lead.map_or(Sel::None, RowKey::sel));
    app.ui.appearance_panel.selection = Selection::new(items, lead, anchor);
}

/// Remove the picked fills/strokes or effects of `node` with `sel` active; a removed item effect
/// leaves its fill/stroke selected. A selected Opacity row is set back to Default (100%, Normal)
/// and stays selected.
fn delete_selected(app: &mut VectorcraftApp, node: Option<&Node>, sel: Sel) -> Result<(), String> {
    let Some(n) = node else { return Ok(()) };
    match sel {
        Sel::Opacity => {
            app.run("transparency.set", json!({"item": null, "opacity": 100, "blend": "Normal"}))?;
            return Ok(());
        }
        Sel::ItemOpacity(i) => {
            app.run("transparency.set", aligned(app, json!({"item": i, "opacity": 100, "blend": "Normal"})))?;
            return Ok(());
        }
        _ => {}
    }
    match selected_effects(app, n, sel) {
        Some((item, ks)) => app.run("effect.remove", aligned(app, json!({"item": item, "indices": ks})))?,
        None if matches!(sel, Sel::Item(_)) => app.run("appearance.removeItem", aligned(app, json!({"indices": selected_items(app, n, sel)})))?,
        None => return Ok(()),
    };
    // Removing the active item clears it in the engine; a removed item effect leaves its item
    // selected.
    select_row(app, if let Sel::ItemEffect(i, _) = sel { Sel::Item(i) } else { Sel::None });
    Ok(())
}

/// Whether the rows of `drag` may land before position `insert` of `order` (`over`: the row under
/// the pointer, which takes them when it holds rows): a drop that moves or copies them
/// ([`reorder_command`]).
fn accepts(n: &Node, order: &[RowKey], mix: Option<&Mixed>, drag: &ListDrag<RowKey>, over: Option<&RowKey>, insert: usize, copy: bool) -> bool {
    let before = order.get(..insert).map_or(0, |rows| rows.iter().filter(|key| drag.keys.contains(key)).count());
    let mv = ReorderMove::new(drag.grabbed, drag.keys.clone(), insert.saturating_sub(before), copy);
    let into = over.copied().filter(|key| key.has_children()).map(|key| mv.clone().in_group(Some(key)));
    reorder_for_selection(n, order, mix, &mv).is_some() || into.is_some_and(|mv| reorder_for_selection(n, order, mix, &mv).is_some())
}

/// A mixed selection has an unambiguous destination only within a list that all its objects share.
fn reorder_for_selection(n: &Node, order: &[RowKey], mix: Option<&Mixed>, mv: &ReorderMove<RowKey>) -> Option<(&'static str, Value)> {
    let (cmd, params) = reorder_command(n, order, mv)?;
    let Some(mix) = mix else { return Some((cmd, params)) };
    let (item, _) = mv.key.effect()?;
    let shared = item.map_or(mix.object_effects_match, |i| mix.shared.has_item(i));
    (cmd == "effect.move" && !mv.copy && mix.effect_targets_match && shared && params["fromItem"] == params["toItem"]).then_some((cmd, params))
}

/// Runs the reorder `mv` of the rows `order` of `n` and picks the moved rows (the copies), the
/// grabbed one the lead; a moved Contents row keeps its selection.
fn reorder(app: &mut VectorcraftApp, n: &Node, order: &[RowKey], mix: Option<&Mixed>, mv: &ReorderMove<RowKey>) {
    let Some((cmd, mut params)) = reorder_for_selection(n, order, mix, mv) else { return };
    if mix.is_some() {
        if let Some((Some(item), _)) = mv.key.effect() {
            // The panel shows the first selected object's rows. The engine's implicit active
            // item uses that same anchor, even when another target paints first.
            if app.session.appearance_item() != Some(item) && app.run("appearance.setActiveItem", json!({"index": item})).is_err() {
                return;
            }
            if let Some(fields) = params.as_object_mut() {
                fields.remove("fromItem");
                fields.remove("toItem");
            }
        }
        params = aligned(app, params);
    }
    let Ok(result) = app.run(cmd, params.clone()) else { return };
    let Some((kind, grabbed)) = mv.key.sel().rows() else { return };
    let mut set: Vec<usize> = mv.keys.iter().filter_map(|key| key.sel().rows().map(|(_, k)| k)).collect();
    set.sort_unstable();
    let (rows, landed) = match kind {
        Rows::Effects(_) => (Rows::Effects(result["item"].as_u64().map(|i| i as usize)), result["index"].as_u64()),
        Rows::Items if mv.copy => (Rows::Items, params["to"].as_u64()),
        Rows::Items => (Rows::Items, result["index"].as_u64().or_else(|| params["to"].as_u64())),
    };
    let Some(landed) = landed.map(|k| k as usize) else { return };
    let keys: Vec<RowKey> = (0..set.len()).map(|at| rows.key(landed + at)).collect();
    let lead = set.iter().position(|k| *k == grabbed).and_then(|at| keys.get(at).copied());
    set_active(app, lead.map_or(Sel::None, RowKey::sel));
    app.ui.appearance_panel.selection = Selection::new(keys, lead, lead);
}

/// The command the reorder `mv` of rows `order` of `n` runs, or None where it would change nothing
/// or the rows can't go.
///
/// `mv.to` is a place between rows of `order` once the moved rows are taken out. Fill/strokes land
/// as one block in their order there, on its side of the Contents row; dropped into a fill/stroke
/// row (`mv.parent`), they land above it when they move up and below it when they move down; Alt
/// copies them there. The Contents row moves the same way. Effects land in the list next to the
/// place (an effect row's, else the object's beside the object's own rows), or at the end of the
/// fill/stroke they are dropped into, or before the effect they are dropped into.
// PLAN: the sheet's `reorder_command(node, &ReorderMove<RowKey>)` cannot place `ReorderMove::to`, a position in the shown rows: it also takes them (`order`).
fn reorder_command(n: &Node, order: &[RowKey], mv: &ReorderMove<RowKey>) -> Option<(&'static str, Value)> {
    if mv.parent.is_some_and(|parent| mv.keys.contains(&parent)) {
        return None;
    }
    let remaining: Vec<RowKey> = order.iter().copied().filter(|key| !mv.keys.contains(key)).collect();
    let gap = mv.to.min(remaining.len());
    if mv.keys == [RowKey::Contents] {
        return contents_move(n, &remaining, gap, mv.parent);
    }
    if let Some(set) = items_of(&mv.keys) {
        return items_move(n, order, &remaining, gap, &set, mv);
    }
    let (from_item, set) = effects_of(&mv.keys)?;
    effects_move(n, &remaining, gap, from_item, &set, mv)
}

/// The place in `remaining` a drop into fill/stroke row `j` stands for: above it for rows that
/// move up to it, below it and its Opacity and effect rows for rows that move down.
fn gap_at(remaining: &[RowKey], j: usize, up: bool) -> Option<usize> {
    let row = remaining.iter().position(|key| *key == RowKey::Item(j))?;
    if up {
        return Some(row);
    }
    let under = remaining.get(row + 1..).map_or(0, |rest| rest.iter().take_while(|key| key.sel().item() == Some(j)).count());
    Some(row + 1 + under)
}

/// How many fill/stroke rows are in `rows`.
fn item_rows(rows: &[RowKey]) -> usize {
    rows.iter().filter(|key| matches!(key, RowKey::Item(_))).count()
}

/// Whether the items `set` (ascending) stand together.
fn contiguous(set: &[usize]) -> bool {
    set.windows(2).all(|w| w.get(1).copied() == w.first().map(|a| a + 1))
}

/// The Contents row moved to `gap` of `remaining` (into fill/stroke `parent`): the items below it
/// afterwards.
fn contents_move(n: &Node, remaining: &[RowKey], gap: usize, parent: Option<RowKey>) -> Option<(&'static str, Value)> {
    let k = n.appearance.contents_at();
    let gap = match parent {
        Some(RowKey::Item(j) | RowKey::ItemEffect(j, _)) => gap_at(remaining, j, j >= k)?,
        _ => gap,
    };
    let to = remaining.get(gap..).map_or(0, item_rows);
    (to != k).then(|| ("appearance.moveItem", json!({"from": "contents", "to": to})))
}

/// The fills/strokes `set` (ascending) moved or copied to `gap` of `remaining`.
fn items_move(
    n: &Node,
    order: &[RowKey],
    remaining: &[RowKey],
    gap: usize,
    set: &[usize],
    mv: &ReorderMove<RowKey>,
) -> Option<(&'static str, Value)> {
    let grabbed = match mv.key {
        RowKey::Item(g) => g,
        _ => *set.first()?,
    };
    let gap = match mv.parent {
        Some(RowKey::Item(j) | RowKey::ItemEffect(j, _)) => gap_at(remaining, j, j > grabbed)?,
        _ => gap,
    };
    let unmoved = remaining.get(gap..).map_or(0, item_rows);
    let k = n.appearance.contents_at();
    let m = set.len();
    let below_contents = remaining.iter().position(|key| *key == RowKey::Contents).is_some_and(|c| gap > c);
    let has_contents = n.contents_label().is_some();
    if mv.copy {
        // The originals stay: those after the place count below the copies too.
        let shown_at = |key: &RowKey| order.iter().position(|o| o == key);
        let above = gap.checked_sub(1).and_then(|at| remaining.get(at)).and_then(shown_at);
        let copied_below = set.iter().filter(|i| above.is_none_or(|a| shown_at(&RowKey::Item(**i)).is_some_and(|p| p > a))).count();
        let to = unmoved + copied_below;
        let params = match set {
            [from] => json!({"index": from, "to": to}),
            _ if has_contents => json!({"indices": set, "to": to, "contents": k + if below_contents { m } else { 0 }}),
            _ => json!({"indices": set, "to": to}),
        };
        return Some(("appearance.duplicateItem", params));
    }
    let contents = has_contents.then(|| (0..k).filter(|i| !set.contains(i)).count() + if below_contents { m } else { 0 });
    if contiguous(set) && set.first() == Some(&unmoved) && contents.is_none_or(|c| c == k) {
        return None;
    }
    let mut params = match set {
        [from] => json!({"from": from, "to": unmoved}),
        _ => json!({"indices": set, "to": unmoved}),
    };
    if let Some(c) = contents {
        params["contents"] = json!(c);
    }
    Some(("appearance.moveItem", params))
}

/// An edge between rows in an expanded fill or stroke can report that item as its parent.
/// A drop immediately after the item header still means append to its effects.
fn item_effect_gap(remaining: &[RowKey], gap: usize, item: usize) -> Option<usize> {
    let above = gap.checked_sub(1).and_then(|at| remaining.get(at)).copied();
    if above == Some(RowKey::Item(item)) {
        return None;
    }
    let index = |key: Option<RowKey>| match key {
        Some(RowKey::ItemEffect(row, index)) if row == item => Some(index),
        _ => None,
    };
    index(remaining.get(gap).copied()).or_else(|| index(above).map(|at| at + 1))
}

/// The effects `set` (ascending) of list `from_item` moved or copied to `gap` of `remaining`.
fn effects_move(
    n: &Node,
    remaining: &[RowKey],
    gap: usize,
    from_item: Option<usize>,
    set: &[usize],
    mv: &ReorderMove<RowKey>,
) -> Option<(&'static str, Value)> {
    let (item, pos) = match mv.parent {
        Some(RowKey::Item(i)) => {
            let end = n.appearance.effects_at(Some(i))?.len();
            let pos = if from_item == Some(i) && !mv.copy { item_effect_gap(remaining, gap, i).unwrap_or(end) } else { end };
            (Some(i), pos)
        }
        Some(key) => key.effect()?,
        None => {
            let above = gap.checked_sub(1).and_then(|at| remaining.get(at)).copied();
            let below = remaining.get(gap).copied();
            match (above.and_then(RowKey::effect), below.and_then(RowKey::effect)) {
                (_, Some(at)) => at,
                (Some((list, k)), None) => (list, k + 1),
                (None, None) if above.into_iter().chain(below).any(RowKey::object_level) => (None, n.appearance.effects.len()),
                (None, None) => return None,
            }
        }
    };
    // Within their own list the effects leave their places first.
    let same = item == from_item && !mv.copy;
    let pos = if same { pos.saturating_sub(set.iter().filter(|s| **s < pos).count()) } else { pos };
    if same && contiguous(set) && set.first() == Some(&pos) {
        return None;
    }
    let from = match set {
        [k] => json!(k),
        _ => json!(set),
    };
    Some(("effect.move", json!({"from": from, "fromItem": from_item, "to": pos, "toItem": item, "copy": mv.copy})))
}

/// The fx menu (Appearance panel, Properties), the body of a framework `Menu`: effects grouped by
/// their Effect-menu submenu; a pick opens the effect dialog.
pub(crate) fn fx_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
    let mut groups: Vec<(String, Vec<(String, String)>)> = vec![];
    let plugins: Vec<_> = vectorcraft_effects::plugin_effects()
        .into_iter()
        .map(|e| (e.id.to_string(), crate::dialogs::plugin::effect_item_label(&e).trim_end_matches('…').to_string(), catalog_entry(e).2))
        .collect();
    // Built-in effects named as the Effect menu names them; a plug-in's by the name it gives in it.
    let lang = crate::i18n::current();
    let built_in = catalog().iter().map(|(id, label, menu)| (id, crate::i18n::effect_name(lang, id).unwrap_or_else(|| label.clone()), menu));
    for (id, label, menu) in built_in.chain(plugins.iter().map(|(id, label, menu)| (id, label.clone(), menu))) {
        let g = menu.get(1).cloned().unwrap_or_else(|| "Other".into());
        match groups.iter_mut().find(|(n, _)| *n == g) {
            Some((_, v)) => v.push((id.clone(), label.to_string())),
            None => groups.push((g, vec![(id.clone(), label.to_string())])),
        }
    }
    // A menu row reads `&` as its mnemonic marker: `&&` is the character ("Distort & Transform").
    for (g, items) in groups {
        Menu::submenu_row(ui, tl!(&g).replace('&', "&&"), |ui, _| {
            for (id, label) in &items {
                if MenuItem::new(format!("{}…", label.replace('&', "&&"))).show(ui).ran {
                    super::run_or_report(app, "effect.dialog", json!({ "effect": id }));
                }
            }
        });
    }
}

/// The panel menu's New Art Has Basic Appearance row: the command turns the preference over.
fn new_art_basic(app: &VectorcraftApp) -> CommandRef {
    CommandRef::with_params("appearance.setNewArtBasic", json!({ "on": !app.session.prefs.new_art_basic }))
}

/// The panel menu's rows, in the reference app's order.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let command = |id: &str| PanelRow::Command(CommandRef::new(id));
    vec![
        command("appearance.addFill"),
        command("appearance.addStroke"),
        PanelRow::Separator,
        command(DUPLICATE_ITEM),
        command(REMOVE_ITEM),
        command("appearance.clear"),
        command("appearance.reduceToBasic"),
        PanelRow::Separator,
        PanelRow::Command(new_art_basic(app)),
        command(THUMBNAIL),
        PanelRow::Separator,
        command("graphicStyle.redefine"),
        command("appearance.showAllHidden"),
    ]
}

/// The enabled, checked and title states of the panel menu's rows.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let node = first_subject(app);
    let has = node.is_some();
    let sel = current_sel(app, node.as_deref());
    let enabled = |on: bool| CommandState::new().enabled(on);
    states.set("appearance.addFill", enabled(has));
    states.set("appearance.addStroke", enabled(has));
    let edit_rows = can_edit_rows(app);
    states.set(DUPLICATE_ITEM, enabled(has && edit_rows && sel.editable()).title(tl!("Duplicate Item")));
    states.set(REMOVE_ITEM, enabled(has && (edit_rows || sel == Sel::Opacity) && sel.deletable()).title(tl!("Remove Item")));
    states.set("appearance.clear", enabled(has));
    states.set("appearance.reduceToBasic", enabled(any_subject_needs_reduction(app)));
    states.set(new_art_basic(app), enabled(true).checked(app.session.prefs.new_art_basic));
    let thumbnail = if app.ui.appearance_panel.hide_thumb { tl!("Show Thumbnail") } else { tl!("Hide Thumbnail") };
    states.set(THUMBNAIL, enabled(true).title(thumbnail));
    let style = app.session.selection_graphic_style().map(|(g, _)| g.name.as_str());
    // Translated around the style's name.
    let redefine = match style {
        Some(name) => crate::i18n::fmt(tl!("Redefine Graphic Style “{name}”"), &[("name", name)]),
        None => tl!("Redefine Graphic Style").to_string(),
    };
    let can_redefine = style.is_some() && app.session.active().is_some_and(|st| !st.selection.is_empty() && st.selection.symbol_part.is_none());
    states.set("graphicStyle.redefine", enabled(can_redefine).title(redefine));
    states.set("appearance.showAllHidden", enabled(node.as_ref().is_some_and(|n| n.appearance.has_hidden())));
}

/// Runs the panel's own menu commands (`ui.appearance.*`); `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    let done = match id {
        DUPLICATE_ITEM | REMOVE_ITEM => {
            let node = first_subject(app);
            let sel = current_sel(app, node.as_deref());
            if id == DUPLICATE_ITEM { duplicate_selected(app, node.as_deref(), sel) } else { delete_selected(app, node.as_deref(), sel) }
        }
        THUMBNAIL => {
            let panel = &mut app.ui.appearance_panel;
            panel.hide_thumb = !panel.hide_thumb;
            Ok(())
        }
        _ => return None,
    };
    Some(done.map(|()| Value::Null))
}

#[cfg(test)]
mod tests;
