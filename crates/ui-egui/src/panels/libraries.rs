//! Libraries panel (Window › Libraries, #745): the current library's colors, color themes,
//! gradients, patterns, character and paragraph styles, text and graphics, from the engine's
//! `library.*` commands. Art dragged off the canvas and swatches dragged in are added where they are
//! dropped (one type object as text, or with Ctrl or Command held as a graphic); Add Content adds
//! the selection's graphic, text, colors, pattern, gradient or text styles, and the Swatches panel
//! adds a color group as a color theme. A click on a color, gradient or pattern paints the selection
//! through the active Fill/Stroke proxy, a style click applies it to the selected type, a double
//! click on a color theme adds it to the document's swatches, a graphic or a text item is dragged
//! onto the canvas to place a copy, and a double click opens a graphic or a text item as a document
//! whose Save puts the art or the text back into the library. A text item dropped on type goes into
//! its text at the character under the pointer, and its menu places a copy too, also without its
//! styles, or inline in the type being edited. Libraries are kept on this machine.
//!
//! The search field filters the items by name; items move into user-named groups, shown as
//! sections after the ungrouped items that drag to reorder; and the panel menu exports the library
//! to a `.vclibrary` file and imports one as a new library (#926).
//!
//! Shift-click and Ctrl/Cmd-click select items without using them, across the kinds and groups. An
//! item's context menu copies or moves the selected items to another library (Copy To, Move To).
//!
//! The thumbnail view draws its chips and tiles at one of three sizes, picked in the panel menu
//! ([`ThumbnailSize`], #16893).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::behavior::{EditEvent, EditPolicy, IconId, Selection, SelectionChange, SelectionModel as _, keyed};
use craft::host::PickRequest;
use craft::keymap::{CommandRef, Mods};
use craft::theme::variant::Tone;
use craft::ui::choice::Segmented;
use craft::ui::contract::{
    ActivateOn, Bind, BodyCx, CollectionEvent, DropAt, DropKind, DropPlace, Entry, LeadSource, ListDrag, Props as _, ReorderRule, Scroll, SelectMode,
    Show as _, ShowCollection as _, ShowContainer as _, Sizing, SpaceAction, Trigger,
};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow, RowEvent, ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::notices::{Notice, NoticeAction, NoticeIcon, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::primitives::textures::{Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::primitives::{ContentPainterCx, IconSpec};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::memory::Remember as _;
use craft::ui::sections::{DropAction, FooterAction, FooterBar, Panel, Section, SectionOutput, SectionStack, StackSlot};
use craft::ui::style::DataColor;
use craft::ui::text::TextField;
use craft::ui::tile_grid::{CaptionPlace, GridZoom, Tile, TileGrid};
use egui::{Color32, ColorImage, Rect, Response, Shape, Ui};
use serde_json::{Value, json};
use vectorcraft_color::{Color, GradientPaint, Paint};
use vectorcraft_doc::resample::{Resample, fitted};
use vectorcraft_doc::swatches::color_channels;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::cmd::library::{ItemKind, LIBRARY_EXT, LIBRARY_EXTS, Libraries, Library, LibraryColor, LibraryGroup};

use crate::VectorcraftApp;
use crate::file_asks::{Owner, open_params};
use crate::panel_drag::PanelDrag;

/// The panel menu's rows, by command id.
const CREATE: &str = "ui.libraries.create";
const RENAME: &str = "ui.libraries.rename";
const DELETE: &str = "ui.libraries.delete";
const NEW_GROUP: &str = "ui.libraries.newGroup";
const IMPORT: &str = "ui.libraries.import";
const EXPORT: &str = "ui.libraries.export";
pub(crate) const THUMBNAILS: &str = "ui.libraries.thumbnails";

/// How large the thumbnail view draws the items: every chip and tile takes the same factor of its kind's [`tile_size`].
/// Character and paragraph styles are rows in both views and keep their height. Kept with the preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThumbnailSize {
    /// Three quarters of the medium size.
    Small,
    /// The default.
    #[default]
    Medium,
    /// Twice the medium size.
    Large,
}

impl ThumbnailSize {
    /// The sizes with their rows in the panel menu.
    const ALL: [(ThumbnailSize, &'static str); 3] =
        [(ThumbnailSize::Small, "Small Thumbnails"), (ThumbnailSize::Medium, "Medium Thumbnails"), (ThumbnailSize::Large, "Large Thumbnails")];

    /// The zoom of the tile grids, in the proportions of the Swatches panel's three thumbnail views.
    fn zoom(self) -> f64 {
        match self {
            ThumbnailSize::Small => 0.75,
            ThumbnailSize::Medium => 1.0,
            ThumbnailSize::Large => 2.0,
        }
    }

    /// The command that picks this size.
    fn command(self) -> CommandRef {
        CommandRef::with_params(THUMBNAILS, json!({ "size": self }))
    }
}

/// The side of the chips and tiles of `kind` in the Medium size.
fn tile_size(kind: ItemKind) -> ThumbSize {
    match kind {
        ItemKind::Graphic | ItemKind::Text => ThumbSize::Large,
        ItemKind::ColorTheme => ThumbSize::Medium,
        _ => ThumbSize::Small,
    }
}

/// Opens a graphic as a document whose Save puts its art back into the library.
const EDIT_GRAPHIC: &str = "library.editGraphic";
/// Opens a text item as a document whose Save puts its text back into the library.
const EDIT_TEXT: &str = "library.editText";

/// The kinds of item in the order their collections show, each under its heading.
const KINDS: [ItemKind; 8] = [
    ItemKind::Color,
    ItemKind::ColorTheme,
    ItemKind::Gradient,
    ItemKind::Pattern,
    ItemKind::CharStyle,
    ItemKind::ParaStyle,
    ItemKind::Text,
    ItemKind::Graphic,
];

/// What Add Content's menu adds: its rows and their `library.add` kinds.
const ADDS: [(&str, &str); 10] = [
    ("Graphic", "graphic"),
    ("Text", "text"),
    ("Fill Color", "fillColor"),
    ("Stroke Color", "strokeColor"),
    ("Fill Pattern", "fillPattern"),
    ("Stroke Pattern", "strokePattern"),
    ("Fill Gradient", "fillGradient"),
    ("Stroke Gradient", "strokeGradient"),
    ("Character Style", "charStyle"),
    ("Paragraph Style", "paraStyle"),
];

/// An item of the library shown: its kind and its key (its name; a graphic's id).
pub(crate) type ItemKey = (ItemKind, String);

/// The current library: its id and a copy of it (the panel menu acts on it after reading).
fn current(app: &VectorcraftApp) -> Option<(String, Library)> {
    let libs = &app.session.libraries;
    let id = libs.current()?;
    Some((id.to_string(), libs.get(id)?.clone()))
}

/// Report a failure in the status bar (a file dialog closed or still open says nothing).
fn report<T>(app: &mut VectorcraftApp, r: Result<T, String>) {
    if let Err(e) = r
        && e != "cancelled"
    {
        app.status(e);
    }
}

/// Run `cmd`, reporting a failure in the status bar.
// PLAN: renamed from `run`: the panel menu's `run` (ap.AS3, conflicts A15) takes that name in this module.
fn run_and_report(app: &mut VectorcraftApp, cmd: &str, p: Value) {
    let r = app.run(cmd, p);
    // Missing links and fonts are asked about as for a document opened with File › Open. The reply
    // lists the links only when the item wasn't open already.
    if matches!(cmd, EDIT_GRAPHIC | EDIT_TEXT)
        && let Ok(opened) = &r
        && !opened["missingLinks"].is_null()
    {
        crate::io::opened(app, opened);
    }
    report(app, r);
}

/// The name dialog for a new library, or for renaming the current one.
fn ask_name(app: &mut VectorcraftApp, rename: Option<&str>) {
    let (cmd, label, name) = match rename {
        Some(n) => ("library.rename", "Rename Library", n.to_string()),
        None => ("library.create", "Create New Library", "My Library".to_string()),
    };
    ask(app, cmd, label, name, json!({}));
}

/// The name dialog for a new group of `library` (`items`: `[{kind, item}]` moved into it), or for
/// renaming group `rename`.
fn ask_group_name(app: &mut VectorcraftApp, library: &str, rename: Option<&str>, items: Value) {
    let (cmd, label, name, fixed) = match rename {
        Some(g) => ("library.renameGroup", "Rename Library Group", g, json!({ "library": library, "group": g })),
        None => ("library.createGroup", "New Library Group", "Group", json!({ "library": library, "items": items })),
    };
    ask(app, cmd, label, name.to_string(), fixed);
}

/// The name dialog for renaming item `item` (its key) of `kind` in `library`, filled with its name.
fn ask_item_name(app: &mut VectorcraftApp, library: &str, kind: ItemKind, item: &str) {
    let name = app.session.libraries.get(library).and_then(|l| l.items().find(|(k, key, _)| *k == kind && *key == item)).map(|(.., n)| n.to_string());
    let fixed = json!({ "library": library, "kind": kind_param(kind), "item": item });
    ask(app, "library.renameItem", "Rename Library Item", name.unwrap_or_else(|| item.to_string()), fixed);
}

/// The dialog titled `title` that asks for a name, filled with `name`. OK runs `command` with the
/// name and the `fixed` params; a refusal keeps the dialog open with the reason under its row.
pub(crate) fn ask(app: &mut VectorcraftApp, command: &'static str, title: &'static str, name: String, fixed: Value) {
    let Some(ctx) = app.ui_ctx.clone() else { return };
    let fields = DialogFields::from_pairs([("name", name.clone())]);
    let dialog = HostedParamDialog::command(&ctx, command, fields, move |fields| {
        ParamDialog::command(command, tl!(title), vec![Param::new("name", tl!("Name"), ParamKind::text(name.clone()))]).values(Bind::bound(fields))
    });
    let opened = crate::dialogs::host::open_held(app, dialog, move |app, answer| {
        let mut params = fixed.clone();
        params["name"] = json!(answer.fields.text("name").unwrap_or_default());
        app.run(command, params).map(|_| ())
    });
    if opened.is_none() {
        app.status("There is no window to show the dialog in");
    }
}

/// What a part of the panel asks for, run once the panel has shown: the parts read the library
/// while they show.
// PLAN: the sheet lists `Act` as going; the framework parts show while the library is borrowed from the session, so what they ask still runs after the panel.
enum Act {
    Run(&'static str, Value),
    /// The New Group dialog; the items (`[{kind, item}]`) go into the new group.
    NewGroup(Value),
    RenameGroup(String),
    /// The Rename dialog for an item (its kind and key).
    RenameItem(ItemKind, String),
    Pick(Pick),
}

/// A selection change one collection reported. Each collection selects among its own items; the
/// panel's selection is the picks of all of them.
struct Pick {
    kind: ItemKind,
    /// The items the collection shows.
    keys: HashSet<String>,
    change: SelectionChange<String>,
    /// The picks in the other collections stay (a Shift or Ctrl/Cmd pick).
    adds: bool,
    /// A Shift pick: the anchor stays, for the next one to go on from.
    extends: bool,
}

impl Pick {
    /// Make the change to `selection`, the panel's.
    fn apply(self, selection: &mut Selection<ItemKey>) {
        let Pick { kind, keys, change, adds, extends } = self;
        let mine = |(k, key): &ItemKey| *k == kind && keys.contains(key);
        let mut here = within(selection, mine);
        let anchor = here.anchor.clone().filter(|_| extends);
        here.apply(change);
        // `Set` makes its first key the anchor, which a range added to other picks need not start with.
        if let Some(anchor) = anchor.filter(|anchor| here.items.contains(anchor)) {
            here.anchor = Some(anchor);
        }
        if adds {
            selection.items.retain(|item| !mine(item));
        } else {
            selection.items.clear();
        }
        let item = |key: String| (kind, key);
        selection.items.extend(here.items.into_iter().map(item));
        selection.lead = here.lead.map(item);
        selection.anchor = here.anchor.map(item);
    }
}

/// The keys down at the press of the click in progress when Shift or Ctrl/Cmd is one of them, kept
/// in the section's memory until the pointer is up: such a click only picks, also when the key goes
/// up before the button.
#[derive(Clone, Debug, Default)]
struct Picking(Option<Mods>);

/// `events` as the press of their click decides them: a `picking` one uses no item, and another
/// replaces the picks, whatever keys are down at its release. A pick from the keyboard goes by the
/// keys `held`.
fn as_pressed<E>(picking: Option<Mods>, held: Mods, events: Vec<CollectionEvent<String, E>>) -> Vec<CollectionEvent<String, E>> {
    let as_pressed = |event| match event {
        CollectionEvent::Activate(_) if picking.is_some() => None,
        CollectionEvent::Selection { change, by: LeadSource::Keys, .. } => {
            Some(CollectionEvent::Selection { change, by: LeadSource::Keys, mods: held })
        }
        CollectionEvent::Selection { change, by, .. } => Some(CollectionEvent::Selection { change, by, mods: picking.unwrap_or(Mods::NONE) }),
        event => Some(event),
    };
    events.into_iter().filter_map(as_pressed).collect()
}

/// Whether a double click uses an item of `kind`: a graphic or a text item opens for editing and a
/// color theme is added to the swatches by one. Every other item is used by a click.
fn used_by_double_click(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Graphic | ItemKind::Text | ItemKind::ColorTheme)
}

/// `events` of the rows of `kind` (`keys`, in order) with a click on a row's picture as that click
/// on the row: it picks and uses the item, or with Shift or Ctrl/Cmd at the press (`picking`) only
/// picks it, beside or in place of the ones `picked`. The list's own pick, which goes by the keys
/// at the release, is left out.
fn on_rows(
    picking: Option<Mods>,
    mut events: Vec<CollectionEvent<String, RowEvent>>,
    kind: ItemKind,
    keys: &[&str],
    picked: &Selection<String>,
) -> Vec<CollectionEvent<String, RowEvent>> {
    let on_picture = events.iter().find_map(|event| match event {
        CollectionEvent::Item(key, RowEvent::ThumbClicked { clicks, .. }) => Some((key.clone(), *clicks)),
        _ => None,
    });
    let Some((key, clicks)) = on_picture else { return events };
    events.retain(|event| !matches!(event, CollectionEvent::Selection { .. } | CollectionEvent::Picked { .. }));
    let change = match picking {
        Some(mods) if mods.shift => {
            // Without an anchor the list too starts a range at the lead.
            let from = picked.anchor.as_deref().or(picked.lead.as_deref()).or(keys.first().copied()).unwrap_or(&key);
            let mut keys = range(keys, from, &key);
            if mods.cmd {
                // The first key is the new anchor and the last one the lead.
                let kept: Vec<String> = picked.items.iter().filter(|item| !keys.contains(item)).cloned().collect();
                let at = keys.len().saturating_sub(1).min(1);
                keys.splice(at..at, kept);
            }
            SelectionChange::Set(keys)
        }
        Some(_) => SelectionChange::Toggle(key.clone()),
        None => SelectionChange::Set(vec![key.clone()]),
    };
    events.push(CollectionEvent::Selection { change, by: LeadSource::Pointer, mods: picking.unwrap_or(Mods::NONE) });
    if picking.is_none() && (!used_by_double_click(kind) || clicks == 2) {
        events.push(CollectionEvent::Activate(key));
    }
    events
}

/// The `keys` from `from` to `to`, both included, in that direction.
fn range(keys: &[&str], from: &str, to: &str) -> Vec<String> {
    let at = |key: &str| keys.iter().position(|k| *k == key);
    let Some(end) = at(to) else { return vec![] };
    let start = at(from).unwrap_or(end);
    let between = keys.iter().take(start.max(end) + 1).skip(start.min(end)).map(|key| key.to_string());
    if start <= end { between.collect() } else { between.rev().collect() }
}

/// The part of the panel's `selection` that `mine` holds, by key.
fn within(selection: &Selection<ItemKey>, mine: impl Fn(&ItemKey) -> bool) -> Selection<String> {
    let key = |item: &Option<ItemKey>| item.as_ref().filter(|item| mine(item)).map(|(_, key)| key.clone());
    let items = selection.items.iter().filter(|item| mine(item)).map(|(_, key)| key.clone()).collect();
    Selection::new(items, key(&selection.lead), key(&selection.anchor))
}

/// The params that name `items`: `kind` and `item` for one, else `items`.
fn items_params(items: &[(ItemKind, &str)]) -> Value {
    match items {
        [(kind, item)] => json!({ "kind": kind_param(*kind), "item": item }),
        _ => json!({ "items": item_list(items) }),
    }
}

/// `items` as the `library.*` commands list them.
fn item_list(items: &[(ItemKind, &str)]) -> Value {
    items.iter().map(|(kind, item)| json!({ "kind": kind_param(*kind), "item": item })).collect()
}

/// What a drag in the panel holds for the library shown: its items, or something to add to it. A group's header
/// moves the group within the panel's section stack.
#[derive(Clone, Debug, PartialEq)]
enum Grab {
    /// Items of one kind in one group (or in none): the one grabbed, or the selected ones of its collection.
    Items(ItemKind, Vec<String>),
    /// Art dragged off the canvas, or a swatch from elsewhere (a colour, also from another library,
    /// or a gradient or pattern swatch): added where it is dropped, with these `library.add` params.
    New(ItemKind, Value),
}

/// The kind and `library.add` params of what `drag` holds, to add to library `library`: a color
/// (not one of that library's own; a spot colour with its swatch's name), or a gradient or pattern
/// swatch, by its name in the document the drag came from.
fn swatch_add(drag: &PanelDrag, library: &str, active_document: Option<(u64, u64)>) -> Option<(ItemKind, Value)> {
    let PanelDrag::Paint { paint, params, library: from, rows, .. } = drag else { return None };
    let swatch = || params.get("swatch").and_then(Value::as_str);
    let add_swatch = |kind| {
        let mut add = json!({"kind": kind_param(kind), "swatch": swatch()?});
        if let Some(rows) = rows
            && active_document.is_none_or(|(document, _)| document != rows.document)
        {
            add["sourceDocument"] = json!(rows.document);
            add["sourceReverts"] = json!(rows.reverts);
        }
        Some((kind, add))
    };
    match paint {
        Paint::Solid { color, .. } if from.as_ref().is_none_or(|own| own.0 != library) => {
            // A spot swatch's name (and tint) come along, so the library keeps the ink.
            let mut add = json!({ "kind": "fillColor", "color": color });
            if let Some(s) = swatch() {
                add["swatch"] = json!(s);
                if let Some(t) = params.get("tint") {
                    add["tint"] = t.clone();
                }
            }
            Some((ItemKind::Color, add))
        }
        Paint::Gradient(_) => add_swatch(ItemKind::Gradient),
        Paint::Pattern { .. } => add_swatch(ItemKind::Pattern),
        _ => None,
    }
}

/// Which group each grouped item of the library shown is in, owned so that the drop targets,
/// which keep their test, can read it: what a drop into a group, or out of every group, does.
#[derive(Clone)]
struct Membership {
    library: String,
    /// The selected items, in the order the panel shows them.
    selected: Vec<ItemKey>,
    active_document: Option<(u64, u64)>,
    /// The type object a drag of it alone adds as text.
    text_object: Option<NodeId>,
    /// The group of each grouped item, by its index in the library's groups.
    index: HashMap<ItemKind, HashMap<String, usize>>,
    /// The groups' names, in the library's order.
    names: Vec<String>,
}

impl Membership {
    fn of(library: &str, lib: &Library, active_document: Option<(u64, u64)>, text_object: Option<NodeId>) -> Self {
        let mut index: HashMap<ItemKind, HashMap<String, usize>> = HashMap::new();
        for ((kind, item), group) in lib.group_index() {
            index.entry(kind).or_default().insert(item.to_owned(), group);
        }
        let names = lib.groups.iter().map(|g| g.name.clone()).collect();
        Membership { library: library.to_string(), selected: vec![], active_document, text_object, index, names }
    }

    /// The items a drag of `item` moves, as its collection drags them: the selected ones of its kind
    /// in its group when it is one of them, else that item.
    fn dragged(&self, kind: ItemKind, item: &str) -> Grab {
        if !self.selected.iter().any(|(k, key)| *k == kind && key == item) {
            return Grab::Items(kind, vec![item.to_string()]);
        }
        let group = self.group_of(kind, item);
        let with_it = self.selected.iter().filter(|(k, key)| *k == kind && self.group_of(kind, key) == group);
        Grab::Items(kind, with_it.map(|(_, key)| key.clone()).collect())
    }

    /// The items of this library that `drag` holds, or what it would add. `library.add` reads object IDs in the current document.
    fn grabbed(&self, drag: &PanelDrag) -> Option<Grab> {
        if drag.stale_rows(self.active_document) {
            return None;
        }
        let library = &self.library;
        match drag {
            PanelDrag::Paint { library: Some(own), .. } if own.0 == *library => Some(self.dragged(ItemKind::Color, &own.1)),
            PanelDrag::LibraryGraphic { library: l, item } if l == library => Some(self.dragged(ItemKind::Graphic, item)),
            PanelDrag::LibraryItem { library: l, kind, item } if l == library => Some(self.dragged(*kind, item)),
            PanelDrag::Art { .. } => {
                let (uid, reverts) = self.active_document?;
                let art = drag.artwork_for(uid, reverts)?;
                let kind = if matches!((art, self.text_object), ([id], Some(text)) if *id == text) { ItemKind::Text } else { ItemKind::Graphic };
                let ids: Vec<u64> = art.iter().map(|id| id.0).collect();
                Some(Grab::New(kind, json!({ "kind": kind_param(kind), "ids": ids })))
            }
            PanelDrag::Paint { .. } => swatch_add(drag, library, self.active_document).map(|(kind, add)| Grab::New(kind, add)),
            _ => None,
        }
    }

    fn group_of(&self, kind: ItemKind, key: &str) -> Option<usize> {
        self.index.get(&kind)?.get(key).copied()
    }

    /// `params` with the name of `group` when there is one; without it an item goes out of every group.
    fn in_group(&self, params: &mut Value, group: Option<usize>) {
        if let Some(name) = group.and_then(|g| self.names.get(g)) {
            params["group"] = json!(name);
        }
    }

    /// Whether `items` of `kind`, which are all in one group or in none, are in `group`.
    fn all_in(&self, kind: ItemKind, items: &[String], group: Option<usize>) -> bool {
        items.first().is_none_or(|item| self.group_of(kind, item) == group)
    }

    /// `items` moved beside `at` (the side and the key there) in `group`.
    fn moved(&self, items: &[(ItemKind, &str)], at: Option<(&'static str, &str)>, group: Option<usize>) -> Act {
        let mut params = items_params(items);
        if let Some((side, key)) = at {
            params[side] = json!(key);
        }
        self.in_group(&mut params, group);
        Act::Run("library.moveItem", params)
    }

    /// What a drop of `drag` on group `group` (`None`: away from every group) runs: items of
    /// another group move in, art or a swatch is added there. `None` when nothing would change,
    /// as for an item dropped on its own group, so that the target does not take it.
    fn landing(&self, drag: &PanelDrag, group: Option<usize>) -> Option<Act> {
        match self.grabbed(drag)? {
            Grab::Items(kind, items) => (!self.all_in(kind, &items, group)).then(|| self.moved(&of_kind(kind, &items), None, group)),
            Grab::New(_, mut add) => {
                self.in_group(&mut add, group);
                Some(Act::Run("library.add", add))
            }
        }
    }
}

/// `items`, the keys of items of `kind`, with their kind.
fn of_kind(kind: ItemKind, items: &[String]) -> Vec<(ItemKind, &str)> {
    items.iter().map(|item| (kind, item.as_str())).collect()
}

/// An item as the panel shows it: its key and the name it shows, in the library's order.
struct Shown<'a> {
    kind: ItemKind,
    key: &'a str,
    name: &'a str,
    group: Option<usize>,
}

/// Which item's context menu the last context request in a section asked for, kept in the
/// section's memory while the menu shows.
#[derive(Clone, Debug, Default)]
struct ItemMenu(Option<(ItemKind, String)>);

/// How an item paints in its chip, tile or row thumbnail.
enum Look<'a> {
    Color(Color),
    /// A color theme's colors, side by side in order, a tint of an ink as the tint.
    Theme(&'a [LibraryColor]),
    Gradient(&'a GradientPaint),
    /// A PNG thumbnail (base64), stored as a texture under the library and the item's kind and key.
    Png {
        key: (String, String),
        png: &'a str,
    },
}

/// The stored channels of a CMYK, gray or Lab color in the Swatches and Info panels' notation
/// ("C 10% M 20% Y 30% K 0%", "K 40%", "L 52 a 70 b -30"), rounded as the color's generated name
/// ([`vectorcraft_doc::swatches::color_name`]) rounds them; `None` for an RGB color.
fn model_value(color: &Color) -> Option<String> {
    let unit = if matches!(color, Color::Cmyk { .. } | Color::Gray { .. }) { "%" } else { "" };
    (!matches!(color, Color::Rgb { .. }))
        .then(|| color_channels(*color).into_iter().map(|(channel, value)| format!("{channel} {value}{unit}")).collect::<Vec<_>>().join(" "))
}

/// The values of a color in its own model: [`model_value`], or the hex of an RGB color.
pub(crate) fn own_value(color: &Color) -> String {
    model_value(color).unwrap_or_else(|| color.to_hex())
}

/// The colors of a theme in words, in order: each by its swatch's name ([`shortened`]), or its values
/// without one.
fn theme_value(colors: &[LibraryColor]) -> String {
    let word = |c: &LibraryColor| if c.name.trim().is_empty() { own_value(&c.color.tinted(c.tint)) } else { shortened(&c.name) };
    colors.iter().map(word).collect::<Vec<_>>().join(", ")
}

/// `name`, or its beginning and its end with "…" between them when it has more than 256 characters, so
/// that long names with different ends differ.
fn shortened(name: &str) -> String {
    const START: usize = 128;
    const END: usize = 127;
    if name.chars().nth(START + END + 1).is_none() {
        return name.to_string();
    }
    let start = name.chars().take(START);
    let end = name.char_indices().nth_back(END - 1).map_or("", |(at, _)| &name[at..]);
    start.chain(['…']).chain(end.chars()).collect()
}

impl Look<'_> {
    fn paint(&self, cx: &ContentPainterCx<'_>, rect: Rect) {
        match self {
            Look::Color(color) => {
                let [r, g, b, _] = color.to_rgba8(1.0);
                cx.data_shapes([Shape::rect_filled(rect, 0.0, Color32::from_rgb(r, g, b))]);
            }
            Look::Theme(colors) => {
                let width = rect.width() / colors.len().max(1) as f32;
                cx.data_shapes(colors.iter().enumerate().map(|(i, c)| {
                    let [r, g, b, _] = c.color.tinted(c.tint).to_rgba8(1.0);
                    let stripe = rect.with_min_x(rect.left() + width * i as f32).with_max_x(rect.left() + width * (i + 1) as f32);
                    Shape::rect_filled(stripe, 0.0, Color32::from_rgb(r, g, b))
                }));
            }
            Look::Gradient(paint) => paint_gradient(cx, rect, paint),
            Look::Png { key, png } => paint_graphic(cx, rect, key, png),
        }
    }
}

/// What the panel's parts read: the library shown, the items the search leaves, and what the
/// selection and document allow.
struct View<'a> {
    library: &'a str,
    lib: &'a Library,
    membership: Arc<Membership>,
    /// The matching items in each group and kind, in the library's order.
    items: HashMap<(Option<usize>, ItemKind), Vec<Shown<'a>>>,
    /// How many of `items` are ungrouped (first), then in each group.
    counts: Vec<usize>,
    /// The search, trimmed and in lower case; empty while not searching.
    query: String,
    searching: bool,
    /// The library has no item and no group.
    empty: bool,
    /// The items show in lists (else colours, gradients, patterns and graphics as icons).
    list: bool,
    /// The size of the icons.
    thumbs: ThumbnailSize,
    fill_active: bool,
    allows: Allows,
    /// The selected items, all of them showing.
    selection: Selection<ItemKey>,
    /// The other libraries, as (id, name): where items can be copied or moved to.
    others: Vec<(&'a str, &'a str)>,
}

/// What the document and its selection allow.
struct Allows {
    /// The open document: its uid and how often it was reverted.
    document: Option<(u64, u64)>,
    /// Whether type is selected for a character style to apply to.
    apply: bool,
    /// Whether the Type tool is editing type for text to be placed in.
    inline: bool,
    /// Whether a graphic can be placed linked.
    linked: bool,
    /// The type object a drag of it alone adds as text.
    text_object: Option<NodeId>,
}

impl<'a> View<'a> {
    fn new(library: &'a str, lib: &'a Library, query: &str, list: bool, fill_active: bool, allows: Allows) -> Self {
        let membership = Membership::of(library, lib, allows.document, allows.text_object);
        let query = query.trim().to_lowercase();
        let searching = !query.is_empty();
        let mut items: HashMap<(Option<usize>, ItemKind), Vec<Shown<'a>>> = HashMap::new();
        let mut counts = vec![0usize; lib.groups.len() + 1];
        for (kind, key, name) in lib.items().filter(|(_, _, name)| !searching || name.to_lowercase().contains(&query)) {
            let group = membership.group_of(kind, key);
            if let Some(n) = counts.get_mut(group.map_or(0, |g| g + 1)) {
                *n += 1;
            }
            items.entry((group, kind)).or_default().push(Shown { kind, key, name, group });
        }
        let empty = lib.items().next().is_none() && lib.groups.is_empty();
        View {
            library,
            lib,
            membership: Arc::new(membership),
            items,
            counts,
            query,
            searching,
            empty,
            list,
            thumbs: ThumbnailSize::default(),
            fill_active,
            allows,
            selection: Selection::default(),
            others: vec![],
        }
    }

    /// The view with `selection` selected, without the items that do not show: those the search
    /// leaves out, those in a group in `closed` and those no longer in the library. An anchor that
    /// shows stays without a selected item, for the next Shift-click to select from.
    fn selecting(mut self, mut selection: Selection<ItemKey>, closed: &HashSet<(String, String)>) -> Self {
        if selection.items.is_empty() && selection.anchor.is_none() {
            return self;
        }
        let mut selected: HashMap<ItemKind, HashSet<String>> = HashMap::new();
        for (kind, key) in std::mem::take(&mut selection.items) {
            selected.entry(kind).or_default().insert(key);
        }
        let (lead, anchor) = (selection.lead.take(), selection.anchor.take());
        for item in self.showing(closed) {
            let named = |key: &Option<ItemKey>| key.as_ref().is_some_and(|(kind, key)| *kind == item.kind && key == item.key);
            if named(&lead) {
                selection.lead.clone_from(&lead);
            }
            if named(&anchor) {
                selection.anchor.clone_from(&anchor);
            }
            let key = selected.get_mut(&item.kind).and_then(|keys| keys.take(item.key));
            selection.items.extend(key.map(|key| (item.kind, key)));
        }
        Arc::make_mut(&mut self.membership).selected.clone_from(&selection.items);
        self.selection = selection;
        self
    }

    /// The items the panel shows, in its order: the ungrouped ones, then those of each open group.
    fn showing(&self, closed: &HashSet<(String, String)>) -> impl Iterator<Item = &Shown<'a>> {
        let open = move |name: &str| self.searching || !closed.contains(&(self.library.to_string(), name.to_string()));
        let groups = self.lib.groups.iter().enumerate().filter(move |(_, g)| open(&g.name)).map(|(i, _)| Some(i));
        std::iter::once(None).chain(groups).flat_map(move |group| KINDS.into_iter().filter_map(move |kind| self.items.get(&(group, kind))).flatten())
    }

    /// What the context menu of `item` acts on: the selected items when it is one of them, else that item.
    fn acted_on(&self, item: &Shown<'a>) -> Vec<(ItemKind, &str)> {
        let selected: Vec<(ItemKind, &str)> = self.selection.items.iter().map(|(kind, key)| (*kind, key.as_str())).collect();
        if selected.contains(&(item.kind, item.key)) { selected } else { vec![(item.kind, item.key)] }
    }

    /// The list: the ungrouped items, then the groups as sections, scrolling under the header when
    /// they are taller than the panel. A drop anywhere on it away from the items and groups takes an
    /// item out of its group, or adds art or a swatch ungrouped.
    fn show(&self, ui: &mut Ui, closed: &mut HashSet<(String, String)>, acts: &RefCell<Vec<Act>>) {
        let membership = Arc::clone(&self.membership);
        let list = DropAction::new(move |drag: &PanelDrag| membership.landing(drag, None).is_some())
            .sizing(Sizing::Fill)
            .show(ui, |ui, _| Stack::new().fill().scroll(Scroll::vertical()).show(ui, |ui, cx| self.contents(ui, cx, closed, acts)));
        if let Some(drag) = &list.output.dropped
            && let Some(act) = self.membership.landing(drag, None)
        {
            acts.borrow_mut().push(act);
        }
    }

    fn contents(&self, ui: &mut Ui, cx: &mut BodyCx<'_>, closed: &mut HashSet<(String, String)>, acts: &RefCell<Vec<Act>>) {
        if self.empty {
            super::notice_frame(ui, |ui| {
                Notice::new(Tone::Neutral, tl!("Drag art or swatches here, or use + to add the selection's colors and text styles."))
                    .title(tl!("This library is empty"))
                    .layout(NoticeLayout::Centred)
                    .show(ui);
            });
            return;
        }
        if self.searching && self.counts.iter().all(|n| *n == 0) {
            let message = crate::i18n::fmt(tl!("No items in this library match “{query}”."), &[("query", &self.query)]);
            super::notice_frame(ui, |ui| {
                Notice::new(Tone::Neutral, message.clone()).title(tl!("No results")).layout(NoticeLayout::Centred).show(ui);
            });
            return;
        }
        if !self.kinds(ui, cx, None, acts) && self.dragging_grouped(ui) {
            // With no ungrouped item showing, the strip is where an item leaves its group.
            let membership = Arc::clone(&self.membership);
            let strip = DropAction::new(move |drag: &PanelDrag| membership.landing(drag, None).is_some())
                .sizing(Sizing::FillWidth)
                .show(ui, |ui, _| Text::new(tl!("Drop here to take it out of its group")).shade(Shade::Muted).show(ui));
            if let Some(drag) = &strip.output.dropped
                && let Some(act) = self.membership.landing(drag, None)
            {
                acts.borrow_mut().push(act);
            }
        }
        let order: Vec<String> = self
            .lib
            .groups
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.searching || self.counts.get(i + 1).is_some_and(|n| *n > 0))
            .map(|(_, g)| g.name.clone())
            .collect();
        if order.is_empty() {
            return;
        }
        let stack = SectionStack::new(&order);
        let rows = stack.rows();
        let shown = stack.show(ui, |ui, _| rows.each(ui, |ui, name, slot| self.group(ui, name, slot, closed, acts)));
        for event in shown.output.moves {
            if let EditEvent::Set { after, .. } = event
                && let Some(to) = group_to(&self.lib.groups, &order, &after.key, after.to)
            {
                acts.borrow_mut().push(Act::Run("library.moveGroup", json!({ "group": after.key, "to": to })));
            }
        }
    }

    /// Whether the drag in progress holds an item of one of this library's groups.
    fn dragging_grouped(&self, ui: &Ui) -> bool {
        craft::ui::runtime::drag::active::<PanelDrag>(ui.ctx()).is_some_and(
            |drag| matches!(self.membership.grabbed(&drag), Some(Grab::Items(kind, items)) if !self.membership.all_in(kind, &items, None)),
        )
    }

    /// Group `name` as a section of the stack: its items, its count at the header's end and the
    /// header's Rename Group… and Delete Group. The whole section, header and body, takes items
    /// into the group, and art and swatches dropped on it are added to it.
    fn group(&self, ui: &mut Ui, name: &str, slot: StackSlot, closed: &mut HashSet<(String, String)>, acts: &RefCell<Vec<Act>>) -> SectionOutput {
        let index = self.lib.groups.iter().position(|g| g.name == name);
        let count = index.and_then(|i| self.counts.get(i + 1)).copied().unwrap_or_default();
        let key = (self.library.to_string(), name.to_string());
        // A search opens every group it shows, to show what matched.
        let mut open = !closed.contains(&key);
        let mut section = |ui: &mut Ui| {
            let bind = if self.searching { Bind::given(true) } else { Bind::bound(&mut open) };
            Section::new(name.to_string())
                .open(bind)
                .in_stack(slot)
                .controls(move |ui, _| {
                    Text::new(count.to_string()).shade(Shade::Muted).show(ui);
                })
                .menu(|ui, _| {
                    if MenuItem::new(tl!("Rename Group…")).show(ui).ran {
                        acts.borrow_mut().push(Act::RenameGroup(name.to_string()));
                    }
                    if MenuItem::new(tl!("Delete Group")).show(ui).ran {
                        acts.borrow_mut().push(Act::Run("library.deleteGroup", json!({ "group": name })));
                    }
                })
                .show(ui, |ui, cx| match index.filter(|_| count > 0) {
                    Some(group) => {
                        self.kinds(ui, cx, Some(group), acts);
                    }
                    None => {
                        Text::new(tl!("Drag an item here, or right-click one, to put it in this group.")).shade(Shade::Muted).show(ui);
                    }
                })
                .output
        };
        let membership = Arc::clone(&self.membership);
        let wrapped = DropAction::new(move |drag: &PanelDrag| index.is_some() && membership.landing(drag, index).is_some())
            .sizing(Sizing::FillWidth)
            .show(ui, |ui, _| section(ui));
        if let Some(drag) = &wrapped.output.dropped
            && index.is_some()
            && let Some(act) = self.membership.landing(drag, index)
        {
            acts.borrow_mut().push(act);
        }
        // The action shows its child whenever it shows; a section is still due when it ran no body.
        let output = match wrapped.inner {
            Some(output) => output,
            None => section(ui),
        };
        if !self.searching {
            if open {
                closed.remove(&key);
            } else {
                closed.insert(key);
            }
        }
        output
    }

    /// The items of `group` (`None`: the ungrouped ones), each kind under its heading in its own
    /// collection. → whether any item showed.
    fn kinds(&self, ui: &mut Ui, cx: &mut BodyCx<'_>, group: Option<usize>, acts: &RefCell<Vec<Act>>) -> bool {
        let mut any = false;
        let pointer = craft::ui::runtime::pointer::frame(ui.ctx());
        if let Some(mods) = pointer.press_mods {
            cx.memory::<Picking>().0 = Some(mods).filter(|mods| mods.shift || mods.cmd);
        }
        for kind in KINDS {
            let Some(shown) = self.items.get(&(group, kind)) else { continue };
            any = true;
            Text::new(heading(kind)).shade(Shade::Muted).show(ui);
            self.collection(ui, cx, kind, shown, group, acts);
        }
        // Not in the pass of the press or the release: the click's events can come a pass after them.
        if pointer.press.is_none() && pointer.release.is_none() && pointer.buttons.is_empty() {
            cx.memory::<Picking>().0 = None;
        }
        any
    }

    /// The collection of the items `shown` of `kind` in `group`: rows in the list view (text
    /// styles always), else chips and tiles. An item drags to another place in it, onto the
    /// canvas or into another group; one of its kind dragged from another collection, and art or
    /// a swatch, lands where it is dropped.
    fn collection(&self, ui: &mut Ui, cx: &mut BodyCx<'_>, kind: ItemKind, shown: &[Shown<'a>], group: Option<usize>, acts: &RefCell<Vec<Act>>) {
        let keys: Vec<&str> = shown.iter().map(|item| item.key).collect();
        let source = keyed(shown, |item: &Shown<'a>| item.key.to_string());
        let takes = DropKind::new::<PanelDrag>(
            DropPlace::Between,
            move |drag: &PanelDrag, _: &DropAt<String>| matches!(self.membership.grabbed(drag), Some(Grab::Items(k, _) | Grab::New(k, _)) if k == kind),
        );
        let activate = if used_by_double_click(kind) { ActivateOn::DoubleClick } else { ActivateOn::Click };
        let label = heading(kind);
        let salt = ("library-items", kind_param(kind), group);
        let name_at = |at: usize, key: &str| shown.get(at).map_or_else(|| key.to_string(), |item| item.name.to_string());
        let selection = within(&self.selection, |(k, key)| *k == kind && self.membership.group_of(kind, key) == group);
        let picked = selection.clone();
        let picking = cx.memory::<Picking>().0;
        let held = craft::ui::runtime::pointer::frame(ui.ctx()).mods;
        let opener = if self.list || matches!(kind, ItemKind::CharStyle | ItemKind::ParaStyle) {
            let out = List::<String>::new(label)
                .id_salt(salt)
                .select(SelectMode::Multi)
                .select_all(false)
                .selection(Bind::given(selection))
                .natural_height(true)
                .reorder(ReorderRule::new())
                .activate(activate)
                .space(SpaceAction::ActivateLead)
                .drag_payload(self.payload(kind))
                .takes_drop(takes)
                .show_items(ui, &source, &mut |key, item| self.row(kind, key, &name_at(item.at, key)));
            let events = on_rows(picking, as_pressed(picking, held, out.events), kind, &keys, &picked);
            self.handle(cx, kind, &keys, group, events, acts);
            out.response
        } else {
            let out = TileGrid::<String>::new(label)
                .id_salt(salt)
                .select(SelectMode::Multi)
                .select_all(false)
                .selection(Bind::given(selection))
                .natural_height(true)
                .reorder(ReorderRule::new())
                .activate(activate)
                .space(SpaceAction::ActivateLead)
                .caption(CaptionPlace::None)
                .thumb_size(tile_size(kind))
                .zoom(GridZoom::Fixed(self.thumbs.zoom()))
                .drag_payload(self.payload(kind))
                .takes_drop(takes)
                .show_items(ui, &source, &mut |key, item| self.tile(kind, key, &name_at(item.at, key)));
            self.handle(cx, kind, &keys, group, as_pressed(picking, held, out.response.events), acts);
            out.response.response
        };
        let target = cx.memory::<ItemMenu>().0.clone();
        if let Some(item) = target.filter(|(k, _)| *k == kind).and_then(|(_, key)| shown.iter().find(|item| item.key == key)) {
            let items = self.acted_on(item);
            if items.len() > 1 {
                self.items_menu(ui, &opener, &items, acts);
            } else {
                self.item_menu(ui, &opener, item, acts);
            }
        }
    }

    /// What the collection of `kind` in `group` (showing `keys`, in order) reported: a pick, a move
    /// within it, a drop from elsewhere, a click that uses an item (a Shift or Ctrl/Cmd click only
    /// picks it), a double click that opens a graphic or a text item for editing or adds a color
    /// theme to the swatches, and a request for an item's menu, which the menu shown after the
    /// collection reads.
    fn handle<E>(
        &self,
        cx: &mut BodyCx<'_>,
        kind: ItemKind,
        keys: &[&str],
        group: Option<usize>,
        events: Vec<CollectionEvent<String, E>>,
        acts: &RefCell<Vec<Act>>,
    ) {
        for event in events {
            let act = match event {
                CollectionEvent::Selection { change, mods, .. } => {
                    let adds = mods.shift || mods.cmd || matches!(change, SelectionChange::Toggle(_));
                    let keys = keys.iter().map(|key| key.to_string()).collect();
                    Some(Act::Pick(Pick { kind, keys, change, adds, extends: mods.shift }))
                }
                CollectionEvent::Reorder(EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) => {
                    let moving: HashSet<&str> = after.keys.iter().map(String::as_str).collect();
                    let rest: Vec<&str> = keys.iter().copied().filter(|key| !moving.contains(key)).collect();
                    Some(self.membership.moved(&of_kind(kind, &after.keys), beside(&rest, after.to), group))
                }
                CollectionEvent::Dropped { at: DropAt::Gap { insert, .. }, payload, .. } => {
                    payload.get::<PanelDrag>().and_then(|drag| self.dropped(drag, kind, beside(keys, insert), group))
                }
                CollectionEvent::Activate(key) if kind == ItemKind::Graphic => Some(Act::Run(EDIT_GRAPHIC, json!({ "item": key }))),
                CollectionEvent::Activate(key) if kind == ItemKind::Text => Some(Act::Run(EDIT_TEXT, json!({ "item": key }))),
                CollectionEvent::Activate(key) if kind == ItemKind::ColorTheme => Some(Act::Run("library.addToSwatches", json!({ "item": key }))),
                CollectionEvent::Activate(key) => Some(Act::Run("library.use", self.use_params(kind, &key))),
                CollectionEvent::ContextMenu(request) => {
                    cx.memory::<ItemMenu>().0 = Some((kind, request.key));
                    None
                }
                // A click that leaves the collection's selection as it was: the picks in the others go.
                CollectionEvent::Picked { key, .. } => {
                    let keys = keys.iter().map(|key| key.to_string()).collect();
                    Some(Act::Pick(Pick { kind, keys, change: SelectionChange::Set(vec![key]), adds: false, extends: false }))
                }
                _ => None,
            };
            if let Some(act) = act {
                acts.borrow_mut().push(act);
            }
        }
    }

    /// What dropping `drag` beside `at` in the collection of `kind` in `group` runs: items of
    /// `kind` move there, art or a swatch of that kind is added there. Nothing for an item dropped
    /// beside itself.
    fn dropped(&self, drag: &PanelDrag, kind: ItemKind, at: Option<(&'static str, &str)>, group: Option<usize>) -> Option<Act> {
        match self.membership.grabbed(drag)? {
            Grab::Items(k, items) if k == kind => {
                let beside_itself = at.is_some_and(|(_, key)| items.iter().any(|item| item == key));
                (!beside_itself).then(|| self.membership.moved(&of_kind(kind, &items), at, group))
            }
            Grab::New(k, mut params) if k == kind => {
                if let Some((side, key)) = at {
                    params[side] = json!(key);
                }
                self.membership.in_group(&mut params, group);
                Some(Act::Run("library.add", params))
            }
            _ => None,
        }
    }

    /// The `library.use` params of item `key` of `kind`: a paint goes through the active
    /// Fill/Stroke proxy, a style onto the selected type.
    fn use_params(&self, kind: ItemKind, key: &str) -> Value {
        match kind {
            ItemKind::Color | ItemKind::Gradient | ItemKind::Pattern => {
                let to = if self.fill_active { "fill" } else { "stroke" };
                json!({ "kind": kind_param(kind), "item": key, "to": to })
            }
            _ => json!({ "kind": kind_param(kind), "item": key }),
        }
    }

    /// What a drag of an item of `kind` carries for the targets outside its collection: a colour
    /// is a paint (the Swatches panel and art take it), a graphic or a text item is placed where it
    /// is dropped on the canvas, and every item moves within the panel.
    fn payload(&self, kind: ItemKind) -> impl Fn(&ListDrag<String>) -> Option<PanelDrag> + Send + Sync + use<> {
        let library = self.library.to_string();
        let colors: HashMap<String, vectorcraft_color::Color> =
            if kind == ItemKind::Color { self.lib.colors.iter().map(|c| (c.name.clone(), c.color)).collect() } else { HashMap::new() };
        move |drag: &ListDrag<String>| {
            let item = drag.grabbed.clone();
            Some(match kind {
                ItemKind::Color => {
                    let color = *colors.get(&item)?;
                    PanelDrag::Paint {
                        paint: Paint::solid(color),
                        params: json!({ "color": color }),
                        rows: None,
                        library: Some(Box::new((library.clone(), item))),
                        source: None,
                    }
                }
                ItemKind::Graphic => PanelDrag::LibraryGraphic { library: library.clone(), item },
                kind => PanelDrag::LibraryItem { library: library.clone(), kind, item },
            })
        }
    }

    /// How item `key` of `kind` paints; `None` for a text style, which shows its icon.
    fn look(&self, kind: ItemKind, key: &str) -> Option<Look<'a>> {
        let lib = self.lib;
        let png = |prefix: &str, png: &'a str| Look::Png { key: (self.library.to_string(), format!("{prefix}:{key}")), png };
        match kind {
            ItemKind::Color => lib.colors.iter().find(|c| c.name == key).map(|c| Look::Color(c.color)),
            ItemKind::ColorTheme => lib.color_themes.iter().find(|t| t.name == key).map(|t| Look::Theme(&t.colors)),
            ItemKind::Gradient => lib.gradients.iter().find(|g| g.name == key).map(|g| Look::Gradient(&g.gradient)),
            ItemKind::Pattern => lib.patterns.iter().find(|p| p.name == key).map(|p| png("pattern", &p.thumbnail)),
            ItemKind::Graphic => lib.graphics.iter().find(|g| g.id == key).map(|g| png("graphic", &g.thumbnail)),
            ItemKind::Text => lib.texts.iter().find(|t| t.name == key).map(|t| png("text", &t.thumbnail)),
            ItemKind::CharStyle | ItemKind::ParaStyle | ItemKind::Unknown => None,
        }
    }

    /// Item `key` of `kind`, named `name`, as a row: a style with its icon, a colour with its value
    /// where that differs from its name, and other items with their thumbnail, a color theme's colors
    /// in its tip.
    fn row(&self, kind: ItemKind, key: &str, name: &str) -> ListRow<'a> {
        let row = ListRow::new(name.to_string());
        match (kind, self.look(kind, key)) {
            (ItemKind::CharStyle | ItemKind::ParaStyle, _) => {
                let icon = if kind == ItemKind::ParaStyle { "pilcrow" } else { "dc-char-styles-panel" };
                row.icon(IconSpec::svg(IconId::new(icon))).tooltip(tl!("Click to apply to the selected type"))
            }
            (_, Some(Look::Color(color))) => {
                let value = own_value(&color);
                // Named, so a screen reader reads the value with the row, as it is seen beside the name.
                let row = if value.eq_ignore_ascii_case(name) { row } else { row.trailing_named(value.clone(), value) };
                row.thumb(ThumbSize::Small, move |cx, rect| Look::Color(color).paint(cx, rect))
            }
            (_, Some(Look::Theme(colors))) => {
                row.tooltip(theme_value(colors)).thumb(ThumbSize::Small, move |cx, rect| Look::Theme(colors).paint(cx, rect))
            }
            (_, Some(look)) => {
                let size = if matches!(kind, ItemKind::Graphic | ItemKind::Text) { ThumbSize::Medium } else { ThumbSize::Small };
                row.thumb(size, move |cx, rect| look.paint(cx, rect))
            }
            (_, None) => row,
        }
    }

    /// Item `key` of `kind`, named `name`, as a chip or tile. The tip includes a CMYK, gray or Lab
    /// color's values and a color theme's colors.
    fn tile(&self, kind: ItemKind, key: &str, name: &str) -> Tile<'a> {
        let look = self.look(kind, key);
        let value = match &look {
            Some(Look::Color(color)) => model_value(color),
            Some(Look::Theme(colors)) => Some(theme_value(colors)),
            _ => None,
        };
        let tile = Tile::new(name.to_string());
        let tile = if let Some(value) = value {
            let name_and_value = format!("{name}, {value}");
            tile.tooltip(name_and_value.clone()).accessible_name(name_and_value)
        } else {
            tile.tooltip(name.to_string())
        };
        match look {
            Some(look) => tile.thumb(ThumbAspect::SQUARE, move |cx, rect| look.paint(cx, rect)),
            None => tile,
        }
    }

    /// Copy To and Move To in the context menu of `items`: a submenu each with the other libraries,
    /// disabled without one. → what a picked library runs.
    fn transfers(&self, ui: &mut Ui, items: &[(ItemKind, &str)]) -> Option<Act> {
        let mut act = None;
        for (label, command) in [(tl!("Copy To"), "library.copyItems"), (tl!("Move To"), "library.moveItems")] {
            Menu::submenu_row_enabled(ui, label, !self.others.is_empty(), |ui, _| {
                for (id, name) in &self.others {
                    // Two libraries can have one name: their rows show the names of their files too.
                    let shared = self.others.iter().filter(|(_, other)| other == name).count() > 1;
                    let row = if shared { format!("{name} ({id})") } else { name.to_string() };
                    // An `&` would mark the row's letter.
                    if MenuItem::new(row.replace('&', "&&")).id_salt(*id).show(ui).ran {
                        act = Some(Act::Run(command, json!({ "items": item_list(items), "to": id })));
                    }
                }
            });
        }
        act
    }

    /// The context menu of several selected `items`, hanging from the collection of the one under
    /// the pointer: Copy To, Move To, Move to Group and Delete, for all of them.
    fn items_menu(&self, ui: &mut Ui, opener: &Response, items: &[(ItemKind, &str)], acts: &RefCell<Vec<Act>>) {
        let in_group = |group: Option<usize>| items.iter().all(|(kind, key)| self.membership.group_of(*kind, key) == group);
        let shown = Menu::context(tl!("Selected items"), opener).show(ui, |ui, _| {
            let mut act = self.transfers(ui, items);
            Menu::submenu_row(ui, tl!("Move to Group"), |ui, _| {
                let groups = self.lib.groups.iter().enumerate().map(|(i, g)| (Some(i), g.name.as_str()));
                for (group, name) in std::iter::once((None, tl!("No Group"))).chain(groups) {
                    let there = in_group(group);
                    if MenuItem::new(name.replace('&', "&&")).id_salt(group).check(there).show(ui).ran && !there {
                        act = Some(self.membership.moved(items, None, group));
                    }
                }
                Divider::horizontal().show(ui);
                if MenuItem::new(tl!("New Group…")).show(ui).ran {
                    act = Some(Act::NewGroup(item_list(items)));
                }
            });
            if MenuItem::new(tl!("Delete")).show(ui).ran {
                act = Some(Act::Run("library.removeItem", items_params(items)));
            }
            act
        });
        if let Some(act) = shown.inner.flatten() {
            acts.borrow_mut().push(act);
        }
    }

    /// The context menu of `item` alone, hanging from its collection: Edit, Place and Place Linked (with a
    /// document open and a library folder to keep the linked file in) for a graphic; Edit,
    /// Place Copy, Place Without Styles and Place Inline (while the Type tool edits type) for a text
    /// item; Apply Character Style (with type selected) and Add to Character Styles (the document's,
    /// not applied) for a character style; Add to Swatches for a color theme; Copy To and Move To;
    /// Move to Group (No Group, the library's groups, New Group…); Rename… for every kind but a
    /// color; and Delete.
    fn item_menu(&self, ui: &mut Ui, opener: &Response, item: &Shown<'_>, acts: &RefCell<Vec<Act>>) {
        let (kind, key) = (item.kind, item.key);
        let this = json!({ "kind": kind_param(kind), "item": key });
        let shown = Menu::context(item.name.to_string(), opener).show(ui, |ui, _| {
            let mut act = None;
            if kind == ItemKind::Graphic {
                if MenuItem::new(tl!("Edit")).show(ui).ran {
                    act = Some(Act::Run(EDIT_GRAPHIC, json!({ "item": key })));
                }
                if MenuItem::new(tl!("Place")).show(ui).ran {
                    act = Some(Act::Run("library.use", this.clone()));
                }
                if MenuItem::new(tl!("Place Linked")).enabled(self.allows.linked).show(ui).ran {
                    act = Some(Act::Run("library.use", json!({ "kind": "graphic", "item": key, "place": "linked" })));
                }
            }
            if kind == ItemKind::Text {
                if MenuItem::new(tl!("Edit")).show(ui).ran {
                    act = Some(Act::Run(EDIT_TEXT, json!({ "item": key })));
                }
                let has_doc = self.allows.document.is_some();
                for (label, place, enabled) in [
                    (tl!("Place Copy"), "copy", has_doc),
                    (tl!("Place Without Styles"), "withoutStyles", has_doc),
                    (tl!("Place Inline"), "inline", self.allows.inline),
                ] {
                    if MenuItem::new(label).enabled(enabled).show(ui).ran {
                        act = Some(Act::Run("library.use", json!({ "kind": "text", "item": key, "place": place })));
                    }
                }
                Divider::horizontal().show(ui);
            }
            if kind == ItemKind::CharStyle {
                if MenuItem::new(tl!("Apply Character Style")).enabled(self.allows.apply).show(ui).ran {
                    act = Some(Act::Run("library.use", this.clone()));
                }
                if MenuItem::new(tl!("Add to Character Styles")).enabled(self.allows.document.is_some()).show(ui).ran {
                    act = Some(Act::Run("library.addToCharacterStyles", json!({ "item": key })));
                }
                Divider::horizontal().show(ui);
            }
            if kind == ItemKind::ColorTheme {
                if MenuItem::new(tl!("Add to Swatches")).enabled(self.allows.document.is_some()).show(ui).ran {
                    act = Some(Act::Run("library.addToSwatches", json!({ "item": key })));
                }
                Divider::horizontal().show(ui);
            }
            if let Some(transfer) = self.transfers(ui, &[(kind, key)]) {
                act = Some(transfer);
            }
            Menu::submenu_row(ui, tl!("Move to Group"), |ui, _| {
                if MenuItem::new(tl!("No Group")).check(item.group.is_none()).show(ui).ran && item.group.is_some() {
                    act = Some(self.membership.moved(&[(kind, key)], None, None));
                }
                for (i, g) in self.lib.groups.iter().enumerate() {
                    if MenuItem::new(g.name.replace('&', "&&")).check(item.group == Some(i)).show(ui).ran && item.group != Some(i) {
                        act = Some(self.membership.moved(&[(kind, key)], None, Some(i)));
                    }
                }
                Divider::horizontal().show(ui);
                if MenuItem::new(tl!("New Group…")).show(ui).ran {
                    act = Some(Act::NewGroup(json!([this.clone()])));
                }
            });
            if kind != ItemKind::Color && MenuItem::new(tl!("Rename…")).show(ui).ran {
                act = Some(Act::RenameItem(kind, key.to_string()));
            }
            if MenuItem::new(tl!("Delete")).show(ui).ran {
                act = Some(Act::Run("library.removeItem", this.clone()));
            }
            act
        });
        if let Some(act) = shown.inner.flatten() {
            acts.borrow_mut().push(act);
        }
    }
}

/// Where a drop before position `insert` of `keys` (the items shown, in order) lands: before the
/// item at `insert`, after the last item past the end, nowhere among no items. In `[A, B, C]`,
/// before C is `insert` 2 and the end is 3. A move within the collection counts in the order left
/// once the moved item is taken out: C moved to 0 of `[A, B]` lands before A.
fn beside<'k>(keys: &[&'k str], insert: usize) -> Option<(&'static str, &'k str)> {
    match keys.get(insert) {
        Some(key) => Some(("before", *key)),
        None => keys.last().map(|key| ("after", *key)),
    }
}

/// The library position of group `moving` moved to `to` of the groups shown (`shown`, the groups a
/// search leaves, `moving` taken out): before the shown group now at `to`, else after the last
/// shown group, counted among the library's groups with `moving` taken out. With every group
/// shown that is `to` itself; searching `[A, B, C, D]` shows `[A, C, D]`, and D moved to 0 lands
/// before A, at 0 of `[A, B, C]`.
fn group_to(groups: &[LibraryGroup], shown: &[String], moving: &str, to: usize) -> Option<usize> {
    let rest: Vec<&str> = groups.iter().map(|g| g.name.as_str()).filter(|g| *g != moving).collect();
    let shown: Vec<&str> = shown.iter().map(String::as_str).filter(|g| *g != moving).collect();
    match shown.get(to) {
        Some(next) => rest.iter().position(|g| g == next),
        None => shown.last().and_then(|last| rest.iter().position(|g| g == last)).map(|at| at + 1),
    }
}

/// The heading over the items of `kind`.
fn heading(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Color => tl!("Colors"),
        ItemKind::ColorTheme => tl!("Color Themes"),
        ItemKind::Gradient => tl!("Gradients"),
        ItemKind::Pattern => tl!("Patterns"),
        ItemKind::CharStyle => tl!("Character Styles"),
        ItemKind::ParaStyle => tl!("Paragraph Styles"),
        ItemKind::Text => tl!("Text"),
        ItemKind::Graphic => tl!("Graphics"),
        ItemKind::Unknown => "",
    }
}

/// The panel: the library picker, the list and thumbnail views and the search field over the
/// current library's items, and the footer's Add Content and New Group. With no library it offers
/// to create one.
///
/// What the parts report comes from the input of the pass they show in, so a second pass in one
/// frame runs nothing again.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(lib_id) = app.session.libraries.current().map(str::to_string) else {
        if no_library(ui) {
            ask_name(app, None);
        }
        return;
    };
    let acts = RefCell::new(Vec::new());
    let active_document = app.session.active().map(|st| (st.uid, st.reverts));
    let has_doc = active_document.is_some();
    let inline = super::character::text_editing(app).is_some();
    // Type dropped with Ctrl (Command on a Mac) held is added as a graphic.
    let text_object = if craft::ui::runtime::drag::drop_modifiers(ui.ctx()).cmd { None } else { dragged_type(app, ui) };
    {
        // PLAN: assumed `UiState::{libraries_list_view: bool, library_search: String, library_groups_closed: HashSet<(String, String)>}` (ap.AS17, hub-w1).
        let (session, state) = (&app.session, &mut app.ui);
        let Some(lib) = session.libraries.get(&lib_id) else { return };
        PictureRevisions::refresh(ui.ctx(), session.libraries.changes());
        // Whether a character style's Apply Character Style is enabled (looked up only when the library has one).
        let apply =
            has_doc && !lib.char_styles.is_empty() && vectorcraft_engine::cmd::textstyles::target_style_attrs(session, &json!({}), false).is_some();
        let allows = Allows { document: active_document, apply, inline, linked: has_doc && session.libraries.can_link(), text_object };
        let (picked_in, selection) = std::mem::take(&mut state.library_picks);
        let selection = if picked_in == lib_id { selection } else { Selection::default() };
        let mut view = View::new(&lib_id, lib, &state.library_search, state.libraries_list_view, session.fill_active, allows)
            .selecting(selection, &state.library_groups_closed);
        view.thumbs = state.libraries_thumbnails;
        view.others = session.libraries.all().iter().filter(|(id, _)| *id != lib_id).map(|(id, l)| (id.as_str(), l.name.as_str())).collect();
        Panel::new(tl!("Libraries")).footer(|ui, _| footer(ui, has_doc, &acts)).show(ui, |ui, _| {
            let search = (!view.empty).then_some(&mut state.library_search);
            header(ui, &session.libraries, &lib_id, &mut state.libraries_list_view, search, &acts);
            view.show(ui, &mut state.library_groups_closed, &acts);
        });
        state.library_picks = (lib_id.clone(), view.selection);
    }
    for act in acts.into_inner() {
        apply(app, &lib_id, act);
    }
}

/// The object that the running drag carries when it is one type object of the open document.
fn dragged_type(app: &VectorcraftApp, ui: &Ui) -> Option<NodeId> {
    let drag = craft::ui::runtime::drag::active::<PanelDrag>(ui.ctx())?;
    let st = app.session.active()?;
    match drag.artwork_for(st.uid, st.reverts)? {
        [id] => st.doc.node(*id).filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| n.id),
        _ => None,
    }
}

/// The panel with no library: what libraries are, and Create New Library. → whether it was pressed.
fn no_library(ui: &mut Ui) -> bool {
    let shown = Panel::new(tl!("Libraries")).show(ui, |ui, _| {
        super::notice_frame(ui, |ui| {
            Notice::new(
                Tone::Neutral,
                tl!(
                    "Keep graphics, colors and text styles here to use them in any document. Libraries are stored on this machine — no account required."
                ),
            )
            .title(tl!("Local Libraries"))
            .icon(NoticeIcon::Custom(IconSpec::svg(IconId::new("library"))))
            .layout(NoticeLayout::Centred)
            .action(NoticeAction::new(tl!("Create New Library")))
            .show(ui)
            .action
            .is_some()
        })
        .unwrap_or_default()
    });
    shown.inner.unwrap_or_default()
}

/// The library picker and the list and thumbnail view buttons in a row, and under them the search
/// field (`None` for an empty library).
fn header(ui: &mut Ui, libraries: &Libraries, current: &str, list_view: &mut bool, search: Option<&mut String>, acts: &RefCell<Vec<Act>>) {
    let names: Vec<Entry<String>> = libraries.all().iter().map(|(id, l)| Entry::new(id.clone(), l.name.clone())).collect();
    let views = [
        Entry::new(true, tl!("Show List View")).icon(IconId::new("dc-list-view")),
        Entry::new(false, tl!("Show Thumbnail View")).icon(IconId::new("dc-grid-view")),
    ];
    let mut picked = current.to_string();
    Row::new().fill_width().show(ui, |ui, _| {
        Select::new(tl!("Library"), Bind::bound(&mut picked).policy(EditPolicy::OnCommit), &names).sizing(Sizing::FillWidth).show(ui);
        Segmented::new(tl!("View"), Bind::bound(&mut *list_view), &views).show(ui);
    });
    if picked != current {
        acts.borrow_mut().push(Act::Run("library.setCurrent", json!({ "library": picked })));
    }
    if let Some(search) = search {
        TextField::search(tl!("Search"), Bind::bound(search)).sizing(Sizing::FillWidth).show(ui);
    }
}

/// The footer: Add Content, whose menu adds the selection's graphic, text, colors, patterns, gradients
/// or text styles (with a document open), and New Group.
fn footer(ui: &mut Ui, has_doc: bool, acts: &RefCell<Vec<Act>>) {
    let out = FooterBar::actions([
        FooterAction::new(IconId::new("plus"), tl!("Add Content")).enabled(has_doc).popup(PopupKind::Menu),
        FooterAction::new(IconId::new("dc-group"), tl!("New Group")),
    ])
    .show_footer(ui);
    if out.picked == Some(1) {
        acts.borrow_mut().push(Act::NewGroup(json!([])));
    }
    let Some(add) = out.responses.first() else { return };
    let added = Menu::new(tl!("Add Content")).opened_by(add, Trigger::Press).show(ui, |ui, _| {
        let mut added = None;
        for (label, kind) in ADDS {
            if MenuItem::new(tl!(label)).show(ui).ran {
                added = Some(kind);
            }
        }
        added
    });
    if let Some(kind) = added.inner.flatten() {
        acts.borrow_mut().push(Act::Run("library.add", json!({ "kind": kind })));
    }
}

/// Runs what a part of the panel asked for, on library `library`.
fn apply(app: &mut VectorcraftApp, library: &str, act: Act) {
    match act {
        Act::Run(cmd, mut p) => {
            if cmd != "library.setCurrent" {
                p["library"] = json!(library);
            }
            if cmd == "library.use"
                && (p["kind"] == "graphic" || p["kind"] == "text" && p["place"] != "inline")
                && let Some(v) = app.view()
            {
                // Placed at the centre of the view.
                p["center"] = json!([v.center.x, v.center.y]);
            }
            match cmd {
                "library.copyItems" | "library.moveItems" => transfer(app, cmd, p),
                "library.add" if p["ids"].is_array() => add_art(app, p),
                _ => run_and_report(app, cmd, p),
            }
        }
        Act::NewGroup(items) => ask_group_name(app, library, None, items),
        Act::RenameGroup(g) => ask_group_name(app, library, Some(&g), Value::Null),
        Act::RenameItem(kind, item) => ask_item_name(app, library, kind, &item),
        Act::Pick(pick) => pick.apply(&mut app.ui.library_picks.1),
    }
}

/// Add art dropped from the canvas with `library.add` and params `p`, saying in the status bar the name
/// it has in the library and the heading it is under, whether the library had it already, and whether the
/// search hides it. A warning of the command stays instead.
fn add_art(app: &mut VectorcraftApp, p: Value) {
    let text = p["kind"] == "text";
    match app.run("library.add", p) {
        Ok(added) if added["warning"].is_null() => {
            let name = added["name"].as_str().unwrap_or_default();
            let library = added["library"].as_str().and_then(|id| app.session.libraries.get(id)).map(|l| l.name.clone()).unwrap_or_default();
            let query = app.ui.library_search.trim().to_lowercase();
            let hidden = !name.to_lowercase().contains(&query);
            let said = match (added["existing"] == true, text, hidden) {
                (false, false, false) => "Added {name} to {library} under Graphics",
                (false, false, true) => "Added {name} to {library} under Graphics. Clear the search to see it",
                (false, true, false) => "Added {name} to {library} under Text",
                (false, true, true) => "Added {name} to {library} under Text. Clear the search to see it",
                (true, false, false) => "{library} already has {name} under Graphics",
                (true, false, true) => "{library} already has {name} under Graphics. Clear the search to see it",
                (true, true, false) => "{library} already has {name} under Text",
                (true, true, true) => "{library} already has {name} under Text. Clear the search to see it",
            };
            app.status(crate::i18n::fmt(said, &[("name", name), ("library", &library)]));
        }
        Ok(_) => {}
        Err(e) => report::<()>(app, Err(e)),
    }
}

/// Run `cmd`, which copies or moves items to another library, saying in the status bar how many went
/// to which library, or why none did.
fn transfer(app: &mut VectorcraftApp, cmd: &str, p: Value) {
    match app.run(cmd, p) {
        Ok(r) => {
            let n = r["items"].as_array().map_or(0, Vec::len) as u64;
            let to = r["to"].as_str().and_then(|id| app.session.libraries.get(id)).map(|l| l.name.clone()).unwrap_or_default();
            app.status(if cmd == "library.moveItems" {
                crate::i18n::msg_n(n, "Moved {n} item to {to}", "Moved {n} items to {to}", &[("to", &to)])
            } else {
                crate::i18n::msg_n(n, "Copied {n} item to {to}", "Copied {n} items to {to}", &[("to", &to)])
            });
        }
        Err(e) => app.status(e),
    }
}

/// `kind` as the `library.*` commands' `kind` param (a colour as a fill colour).
fn kind_param(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Graphic => "graphic",
        ItemKind::Text => "text",
        ItemKind::CharStyle => "charStyle",
        ItemKind::ParaStyle => "paraStyle",
        ItemKind::ColorTheme => "colorTheme",
        ItemKind::Gradient => "fillGradient",
        ItemKind::Pattern => "fillPattern",
        ItemKind::Color | ItemKind::Unknown => "fillColor",
    }
}

/// A gradient laid out as on an object of the chip's shape (by its kind, angle, contour or
/// freeform points), with the mesh the Swatches panel's chip draws
/// ([`crate::paint_preview::gradient_mesh`]), over the checkerboard where a stop is see-through.
fn paint_gradient(cx: &ContentPainterCx<'_>, rect: Rect, paint: &GradientPaint) {
    if paint.gradient.stops.iter().any(|s| s.color.to_rgba8(s.opacity)[3] < u8::MAX) {
        cx.checker(rect);
    }
    crate::paint_preview::gradient_mesh(cx, rect, paint);
}

/// The largest side of a graphic or pattern thumbnail, in pixels.
const MAX_THUMB_PX: u32 = 256;

/// A graphic's or pattern's thumbnail: the library, the item's kind and key, and the side in pixels
/// it is asked at, so a tile and a row of the same item each keep their own picture.
type GraphicThumb = (String, String, u32);

/// The revision of each thumbnail shown since the libraries last changed, by the library and the
/// item's kind and key. It covers the whole PNG, so that an item that takes the name of another
/// shows its own picture, also when the two PNGs are as long and end alike; a PNG can be some
/// megabytes, so it is read once and not in every frame.
#[derive(Clone, Default)]
struct PictureRevisions {
    /// [`Libraries::changes`] when the thumbnails were read.
    changes: u64,
    of: HashMap<(String, String), Revision>,
}

impl PictureRevisions {
    fn id() -> egui::Id {
        egui::Id::unique("vectorcraft.libraries.picture_revisions")
    }

    /// Forget the revisions when the libraries, at `changes` now, changed since they were read.
    fn refresh(ctx: &egui::Context, changes: u64) {
        ctx.data_mut(|data| {
            let known = data.get_temp_mut_or_default::<PictureRevisions>(Self::id());
            if known.changes != changes {
                *known = PictureRevisions { changes, of: HashMap::new() };
            }
        });
    }

    /// The revision of `png`, the thumbnail of `key`.
    fn get(ctx: &egui::Context, key: &(String, String), png: &str) -> Revision {
        ctx.data_mut(|data| {
            let known = data.get_temp_mut_or_default::<PictureRevisions>(Self::id());
            if let Some(revision) = known.of.get(key) {
                return *revision;
            }
            #[cfg(test)]
            counters::READ.with(|c| c.set(c.get() + 1));
            let revision = Revision::of(&png);
            known.of.insert(key.clone(), revision);
            revision
        })
    }
}

/// Makes the picture of one item's PNG thumbnail `png` (base64), at `revision`
/// ([`PictureRevisions`]).
struct GraphicPicture<'a> {
    png: &'a str,
    revision: Revision,
}

impl ThumbSource<GraphicThumb> for GraphicPicture<'_> {
    fn revision(&self, _: &GraphicThumb, _: &ThumbRequest) -> Revision {
        self.revision
    }

    /// Decoded on the UI thread, which the store limits to a few decodes a pass.
    fn render(&self, _: &GraphicThumb, request: &ThumbRequest) -> ThumbRender {
        ThumbRender::Ready(thumbnail_image(self.png, request.side))
    }
}

/// The PNG thumbnail `png` (base64) of a graphic or pattern on white in `rect`, from the panel's
/// store of thumbnails under `key` (the library and the item's kind and key) at the size it shows.
fn paint_graphic(cx: &ContentPainterCx<'_>, rect: Rect, key: &(String, String), png: &str) {
    let ctx = cx.painter.ctx();
    let thumbs = Thumbnails::<GraphicThumb>::in_context(ctx, "library-thumbnails", ThumbnailOptions::new().max_side(MAX_THUMB_PX));
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), cx.pixels_per_point());
    let picture = GraphicPicture { png, revision: PictureRevisions::get(ctx, key, png) };
    let key = (key.0.clone(), key.1.clone(), request.side.min(MAX_THUMB_PX));
    let state = thumbs.state(ctx, &picture, &key, &request, Priority::VISIBLE);
    // The whole cell is white, around a picture of another shape too.
    cx.data_shapes([Shape::rect_filled(rect, 0.0, Color32::WHITE)]);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().paper(DataColor::new(Color32::WHITE)));
}

/// The PNG thumbnail `png` (base64) at most `px` pixels a side, shrunk smoothly: the GPU draws it
/// without mipmaps, so a texture much larger than its tile would break thin strokes up. One clear
/// pixel when it does not decode.
fn thumbnail_image(png: &str, px: u32) -> ColorImage {
    #[cfg(test)]
    counters::DECODED.with(|c| c.set(c.get() + 1));
    vectorcraft_format::base64_decode(png)
        .and_then(|png| craft_image_codecs::decode_as(craft_image_codecs::Format::Png, &png).ok())
        .and_then(|img| image::RgbaImage::from_raw(img.width(), img.height(), img.to_rgba8()).map(image::DynamicImage::ImageRgba8))
        .map(|img| {
            let rgba = shrunk_thumbnail(img, px);
            #[cfg(test)]
            counters::SIDE.with(|c| c.set(rgba.width().max(rgba.height())));
            ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
        })
        .unwrap_or_else(|| ColorImage::from_rgba_unmultiplied([1, 1], &[0, 0, 0, 0]))
}

/// Thumbnail `img` shrunk smoothly to at most `px` pixels a side, its colors weighted by its alpha
/// so that clear pixels don't darken the edges of the art, as RGBA.
fn shrunk_thumbnail(img: image::DynamicImage, px: u32) -> image::RgbaImage {
    let img = if img.width().max(img.height()) > px { fitted(img, px, px, Resample::Filter(image::imageops::FilterType::Triangle)) } else { img };
    img.into_rgba8()
}

/// Graphic and pattern thumbnails decoded, the longer side of the last one in pixels, and thumbnails read whole for
/// their revision, on this test thread.
#[cfg(test)]
pub(crate) mod counters {
    thread_local! {
        pub(crate) static SIDE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        pub(crate) static DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(crate) static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
}

/// Import a library file (`library.import`'s params), saying so in the status bar.
pub(crate) fn import(app: &mut VectorcraftApp, p: Value) -> Result<Value, String> {
    let r = app.run("library.import", p)?;
    let name = r["name"].as_str().unwrap_or_default().to_string();
    app.status(format!("Imported library {name}"));
    Ok(r)
}

/// Import Library…: a picked `.vclibrary` file becomes a new library (on the web, from the bytes
/// the browser read).
fn import_picked(app: &mut VectorcraftApp) -> Value {
    let request = PickRequest::open("library").filter(crate::file_asks::filter_name(crate::i18n::current(), "Libraries"), LIBRARY_EXTS);
    crate::file_asks::ask(app, request, Owner::Free, |app, picked| match open_params(&picked) {
        Some(params) => import(app, Value::Object(params)),
        None => Ok(Value::Null),
    })
}

/// Export Library…: library `id` written to a picked file named after it (the web downloads it).
fn export_picked(app: &mut VectorcraftApp, id: &str, name: &str) -> Result<Value, String> {
    let file = format!("{}.{LIBRARY_EXT}", vectorcraft_engine::cmd::library::file_stem_for(name));
    crate::io::save_command_output_named(app, "library.export", &file, json!({ "library": id }), |_, _| Ok(Value::Null))
}

/// The panel menu: Create New Library…, Rename Library…, Delete Library, New Group…, Import
/// Library… and Export Library…, and the thumbnail sizes.
// PLAN: the first six `ui.libraries.*` ids need their `UI_COMMANDS` entries (menus, hub-w2); `menu_states` gives their titles meanwhile.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    let row = |id: &str| PanelRow::Command(CommandRef::new(id));
    let mut rows = vec![row(CREATE), row(RENAME), row(DELETE), PanelRow::Separator, row(NEW_GROUP), PanelRow::Separator, row(IMPORT), row(EXPORT)];
    rows.push(PanelRow::Separator);
    rows.extend(ThumbnailSize::ALL.map(|(size, _)| PanelRow::Command(size.command())));
    rows
}

/// The panel menu's rows' titles, and which are enabled: all but Create New Library… and Import
/// Library… act on the current library, and the thumbnail sizes on its thumbnail view.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let open = app.session.libraries.current().is_some();
    let thumbnails = open && !app.ui.libraries_list_view;
    for (size, title) in ThumbnailSize::ALL {
        let checked = app.ui.libraries_thumbnails == size;
        states.set(size.command(), CommandState::new().enabled(thumbnails).checked(checked).title(tl!(title)));
    }
    for (id, title, on) in [
        (CREATE, "Create New Library…", true),
        (RENAME, "Rename Library…", open),
        (DELETE, "Delete Library", open),
        (NEW_GROUP, "New Group…", open),
        (IMPORT, "Import Library…", true),
        (EXPORT, "Export Library…", open),
    ] {
        states.set(id, CommandState::new().enabled(on).title(tl!(title)));
    }
}

/// Runs the panel menu's row `id`; `None` for an id that is not one of them.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        THUMBNAILS => set_thumbnails(app, params),
        CREATE => {
            ask_name(app, None);
            Ok(Value::Null)
        }
        IMPORT => Ok(import_picked(app)),
        RENAME | DELETE | NEW_GROUP | EXPORT => on_current(app, id),
        _ => return None,
    })
}

/// `ui.libraries.thumbnails {size}`: the size of the thumbnail view's items. A missing or unknown size is an error and
/// changes nothing. → {size}
fn set_thumbnails(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    // Only a string: serde also reads an object such as `{"large": null}` as a size.
    let given = p.get("size").filter(|v| v.is_string()).cloned().unwrap_or_default();
    let size: ThumbnailSize = serde_json::from_value(given).map_err(|_| "`size` is small, medium or large".to_string())?;
    app.ui.libraries_thumbnails = size;
    Ok(json!({ "size": size }))
}

/// The panel menu's row `id` on the current library.
fn on_current(app: &mut VectorcraftApp, id: &str) -> Result<Value, String> {
    let (library, lib) = current(app).ok_or_else(|| tl!("No library is open").to_string())?;
    match id {
        RENAME => ask_name(app, Some(&lib.name)),
        DELETE => {
            let message = crate::i18n::fmt(tl!("Delete the library “{name}”?"), &[("name", &lib.name)]);
            crate::dialogs::confirm::ask(
                app,
                &message,
                tl!("Its graphics, colors and text styles are deleted from this machine."),
                "library.delete",
                json!({ "library": library }),
            );
        }
        NEW_GROUP => ask_group_name(app, &library, None, json!([])),
        EXPORT => return export_picked(app, &library, &lib.name),
        _ => return Err(format!("Unknown command {id}")),
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests;
