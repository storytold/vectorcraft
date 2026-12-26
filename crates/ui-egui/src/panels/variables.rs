//! Variables panel: the document's variables (what they drive, which objects) and its
//! datasets. Clicking a dataset applies it; clicking a variable selects what it binds; the
//! arrows step to the next or previous one. Everything the reference panel does here runs a
//! `variable.*` / `dataset.*` command, so the panel and an agent drive the document the same
//! way — the commands are also in Window › Variables, the palette and over MCP.
//!
//! A row's name goes in italics when an edit has moved the art away from what the row says:
//! the document then no longer matches the active dataset, and "Update Data Set" writes the
//! art back into it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft::behavior::{ColumnKey, ColumnWidth, IconId, Selection, SelectionChange, keyed};
use craft::host::PickRequest;
use craft::keymap::CommandRef;
use craft::ui::buttons::IconButton;
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnEvent, ColumnSort, ColumnSpec, PopupKind, Props as _, Scroll, SelectMode, Show as _, ShowCollection as _,
    ShowContainer as _, Trigger, Validity,
};
use craft::ui::display::{Divider, Icon, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::Message;
use craft::ui::sections::FooterBar;
use craft::ui::style::TypeRole;
use craft::ui::table::Table;
use craft::ui::text::TextField;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind, VariableKind};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fileio::lossy_source;
use vectorcraft_engine::cmd::{VariableSort, VariableSortKey, variable_order};

use crate::VectorcraftApp;
use crate::caches::CanvasCache;
use crate::file_asks::{self, Owner};
use crate::io::save;

/// The panel id, as the dock, the Window menu and `window.panel` name it.
pub const ID: &str = "variables";

/// The variable list's columns, each with the order a press on its header sorts by.
const TYPE: ColumnKey = ColumnKey::new("type");
const NAME: ColumnKey = ColumnKey::new("name");
const OBJECT: ColumnKey = ColumnKey::new("object");
const SORTS: [(ColumnKey, VariableSortKey); 3] = [(TYPE, VariableSortKey::Type), (NAME, VariableSortKey::Name), (OBJECT, VariableSortKey::Object)];

/// The panel's own commands, for its menu rows and its bottom bar.
const UNBIND: &str = "ui.variables.unbind";
const DELETE_VARIABLE: &str = "ui.variables.deleteVariable";
const DELETE_DATA_SET: &str = "ui.variables.deleteDataSet";
const IMPORT: &str = "ui.variables.import";
const IMPORT_DATA_SETS: &str = "ui.variables.importDataSets";
const EXPORT_DATA_SETS: &str = "ui.variables.exportDataSets";
const LOAD_LIBRARY: &str = "ui.variables.loadLibrary";
const SAVE_LIBRARY: &str = "ui.variables.saveLibrary";
const SELECT_BOUND: &str = "ui.variables.selectBoundObject";
const SELECT_ALL_BOUND: &str = "ui.variables.selectAllBound";
const LOCK: &str = "variable.lock";

/// The panel menu's rows in the reference panel's order; an empty id is a separator.
const MENU: [&str; 25] = [
    "variable.define",
    "variable.rename",
    "variable.makeTextDynamic",
    "variable.makeVisibilityDynamic",
    "variable.makeImageDynamic",
    "variable.makeGraphDynamic",
    UNBIND,
    DELETE_VARIABLE,
    LOCK,
    "",
    "dataset.capture",
    "dataset.update",
    "dataset.new",
    "dataset.set",
    "dataset.rename",
    DELETE_DATA_SET,
    "",
    IMPORT,
    IMPORT_DATA_SETS,
    EXPORT_DATA_SETS,
    LOAD_LIBRARY,
    SAVE_LIBRARY,
    "",
    SELECT_BOUND,
    SELECT_ALL_BOUND,
];

/// The bottom bar's two rows of buttons: each one's icon and command.
const FOOTER: [&[(&str, &str)]; 2] = [
    &[
        ("type", "variable.makeTextDynamic"),
        ("eye", "variable.makeVisibilityDynamic"),
        ("image", "variable.makeImageDynamic"),
        ("chart-column", "variable.makeGraphDynamic"),
        ("plus", "variable.define"),
        ("link-2-off", UNBIND),
        // The bin deletes the highlighted variable only, as the reference panel's does.
        ("trash-2", DELETE_VARIABLE),
        // Drawn pressed while the variables are locked.
        ("lock", LOCK),
    ],
    // Capture records what the art holds now as a new row (paste: take it in); Update writes the art
    // back into the row that is active (save: write it out).
    &[("clipboard-paste", "dataset.capture"), ("save", "dataset.update")],
];

/// The file types of the Import… and Import Data Sets… dialogs.
const CSV: (&str, &[&str]) = ("CSV", &["csv", "tsv", "txt"]);
const XML: (&str, &[&str]) = ("XML", &["xml"]);

/// The icon of a variable's kind, so a text variable and a visibility one read apart.
fn kind_icon(kind: VariableKind) -> &'static str {
    match kind {
        VariableKind::Text => "type",
        VariableKind::Visibility => "eye",
        VariableKind::Image => "image",
        VariableKind::Graph => "chart-column",
        VariableKind::Unknown => "square-dashed",
    }
}

/// One variable row: its kind's icon, its name, and the object it drives.
#[derive(Debug, PartialEq)]
struct VarRow {
    name: String,
    kind: VariableKind,
    bound: Vec<u64>,
    /// The name of the object it drives, or "Multiple objects" when it drives more than one.
    object: String,
}

/// One dataset row: its name and how many values it carries.
#[derive(Debug, PartialEq)]
struct SetRow {
    name: String,
    values: usize,
    active: bool,
    /// False once an edit has moved the art away from what this row says.
    matches: bool,
}

/// The panel's two lists: the variables in the order `variable.sort` set, and the data sets.
#[derive(Debug, PartialEq)]
pub struct Rows {
    vars: Vec<VarRow>,
    sets: Vec<SetRow>,
}

/// Build the panel's rows. `xml_id` names a variable's one object by its XML id, as Identify
/// Objects By › XML ID does.
fn build_rows(st: &DocState, xml_id: bool) -> Rows {
    #[cfg(test)]
    BUILT.with(|n| n.set(n.get() + 1));
    // In the order `variable.sort` set, which `variable.list` reports too.
    let all = &st.doc.variables.variables;
    let objects = st.doc.variables.objects_by_name();
    let vars: Vec<VarRow> = variable_order(st, xml_id)
        .into_iter()
        .filter_map(|i| all.get(i))
        .map(|v| {
            let bound: Vec<u64> = objects.get(v.name.as_str()).into_iter().flatten().map(|id| id.0).collect();
            let object = match bound.as_slice() {
                [] => String::new(),
                [one] => st.doc.node(NodeId(*one)).map(|n| n.identify_label(xml_id)).unwrap_or_default(),
                _ => tl!("Multiple objects").to_string(),
            };
            VarRow { name: v.name.clone(), kind: v.kind, bound, object }
        })
        .collect();
    // What the art holds now, read once for every row's drift check.
    let current = st.doc.captured_values();
    let sets: Vec<SetRow> = st
        .doc
        .variables
        .datasets
        .iter()
        .map(|d| SetRow {
            name: d.name.clone(),
            values: d.values.len(),
            active: st.doc.variables.active_dataset.as_deref() == Some(d.name.as_str()),
            matches: d.matches(&current),
        })
        .collect();
    Rows { vars, sets }
}

#[cfg(test)]
thread_local! {
    /// How many times [`build_rows`] has run on this thread.
    static BUILT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Everything the rows are built from: the document version (its address, which the held
/// [`Weak`] keeps from being reused, and its revision), the list's order, Identify Objects By, the
/// interface language that "Multiple objects" is written in, and the document's new art. New art
/// on a locked artboard is read by a data set's drift check, and selecting or deselecting it
/// changes the set in place without a new revision.
pub struct RowsKey {
    doc: Weak<Document>,
    revision: u64,
    sort: VariableSort,
    xml_id: bool,
    lang: crate::i18n::Lang,
    new_art: Arc<HashSet<NodeId>>,
}

impl RowsKey {
    fn of(st: &DocState, xml_id: bool) -> Self {
        RowsKey {
            doc: Arc::downgrade(&st.doc),
            revision: st.revision,
            sort: st.variables_sort,
            xml_id,
            lang: crate::i18n::current(),
            new_art: st.doc.new_art.get(),
        }
    }

    fn same(&self, other: &RowsKey) -> bool {
        self.doc.ptr_eq(&other.doc)
            && self.revision == other.revision
            && self.sort == other.sort
            && self.xml_id == other.xml_id
            && self.lang == other.lang
            && Arc::ptr_eq(&self.new_art, &other.new_art)
    }
}

/// The panel's rows for `st`, built again only when one of the inputs in [`RowsKey`] changes.
/// The selection and the highlighted row are not among them: the panel reads those every frame.
fn cached_rows(cache: &mut CanvasCache, st: &DocState, xml_id: bool) -> Rc<Rows> {
    let key = RowsKey::of(st, xml_id);
    if let Some((_, rows)) = cache.variable_rows.as_ref().filter(|(k, _)| k.same(&key)) {
        return rows.clone();
    }
    let rows = Rc::new(build_rows(st, xml_id));
    cache.variable_rows = Some((key, rows.clone()));
    rows
}

/// The row the panel acts on: Delete, Options… and Select Bound Object all mean it. A name
/// the document no longer defines highlights nothing (deleted from the palette, undone).
fn highlighted_row(st: &DocState) -> Option<String> {
    st.variables_highlight.clone().filter(|h| st.doc.variables.variable(h).is_some())
}

/// What a variable drives, as object ids: what Select Bound Object selects.
fn bound_objects(st: &DocState, name: &str) -> Vec<u64> {
    st.doc.variables.objects_of(name).iter().map(|i| i.0).collect()
}

/// A row click: highlight the row, and select what it drives (its bindings are left alone).
pub(crate) fn click_row(app: &mut VectorcraftApp, name: &str, bound: &[u64]) {
    app.run("variable.highlight", json!({"variable": name})).ok();
    if !bound.is_empty() {
        app.run("select.set", json!({"ids": bound})).ok();
    }
}

/// Select Bound Object: select what the highlighted variable drives; its bindings stay.
pub(crate) fn select_bound_object(app: &mut VectorcraftApp) {
    let ids = app.session.active().map(|st| highlighted_row(st).map(|h| bound_objects(st, &h))).unwrap_or_default().unwrap_or_default();
    if !ids.is_empty() {
        app.run("select.set", json!({"ids": ids})).ok();
    }
}

/// What the selection allows the bottom bar's and the panel menu's commands to do.
struct Picked {
    has_selection: bool,
    /// Unbind needs a bound object under the selection, not just any selection.
    selection_bound: bool,
    /// Make Text Dynamic needs one type object without an existing text variable.
    single_type: bool,
    /// Make Image Dynamic needs exactly one image object.
    single_image: bool,
    /// Make Graph Dynamic needs a selection of graph roots only.
    selection_graph: bool,
}

fn picked(st: &vectorcraft_engine::DocState) -> Picked {
    let selected = st.selection.objects.as_slice();
    let selection_bound = selected.iter().any(|id| st.doc.variables.bindings.contains_key(id));
    let single_type = match selected {
        [one] if st.doc.node(*one).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))) => st
            .doc
            .variables
            .bindings
            .get(one)
            .is_none_or(|bound| !st.doc.variables.variables.iter().any(|v| v.kind == VariableKind::Text && bound.contains(&v.name))),
        _ => false,
    };
    let single_image = matches!(selected, [one] if st.doc.node(*one).is_some_and(|n| matches!(n.kind, NodeKind::Image(_))));
    let selection_graph = !selected.is_empty() && selected.iter().all(|id| st.doc.node(*id).is_some_and(|n| n.extras().graph.is_some()));
    Picked { has_selection: !selected.is_empty(), selection_bound, single_type, single_image, selection_graph }
}

/// Delete Variable: the highlighted variable only (the command's default); the rest stay.
pub(crate) fn delete_highlighted(app: &mut VectorcraftApp) {
    app.run("variable.delete", json!({})).ok();
}

/// Delete Data Set: the current one only (the command's default); the rest of the rows stay.
pub(crate) fn delete_active_dataset(app: &mut VectorcraftApp) {
    app.run("dataset.delete", json!({})).ok();
}

/// The Data Set box: a new name typed over the current data set's renames it with
/// `dataset.rename`, in one undo step. The same name runs nothing, so no undo step is added; an
/// empty or taken name is refused, and the status bar says why.
pub(crate) fn rename_active_dataset(app: &mut VectorcraftApp, from: &str, to: &str) {
    if from.is_empty() || to.trim() == from {
        return;
    }
    if let Err(e) = app.run("dataset.rename", json!({"name": from, "newName": to})) {
        app.status(e);
    }
}

/// What the bottom bar's buttons and the panel menu's rows may do: one rule for both.
struct RowStates {
    picked: Picked,
    /// Lock Variables: no variable is defined, deleted or renamed until they are unlocked.
    locked: bool,
    highlighted: Option<String>,
    /// The highlighted variable drives an object.
    highlighted_bound: bool,
    /// Some object is bound to a variable.
    any_bound: bool,
    has_variables: bool,
    has_sets: bool,
    active_set: bool,
}

fn row_states(st: &DocState) -> RowStates {
    let vars = &st.doc.variables;
    let highlighted = highlighted_row(st);
    RowStates {
        picked: picked(st),
        locked: vars.locked,
        highlighted_bound: highlighted.as_deref().is_some_and(|h| vars.bindings.values().any(|names| names.contains(h))),
        highlighted,
        any_bound: !vars.bindings.is_empty(),
        has_variables: !vars.variables.is_empty(),
        has_sets: !vars.datasets.is_empty(),
        active_set: vars.active_dataset.is_some(),
    }
}

impl RowStates {
    /// Whether the row or button of command `id` can run.
    fn enabled(&self, id: &str) -> bool {
        let p = &self.picked;
        match id {
            "variable.makeTextDynamic" => p.single_type && !self.locked,
            "variable.makeVisibilityDynamic" => p.has_selection && !self.locked,
            "variable.makeImageDynamic" => p.single_image && !self.locked,
            "variable.makeGraphDynamic" => p.selection_graph && !self.locked,
            "variable.define" => !self.locked,
            "variable.rename" => self.has_variables && !self.locked,
            UNBIND => p.selection_bound,
            DELETE_VARIABLE => self.highlighted.is_some() && !self.locked,
            "dataset.update" | "dataset.set" | DELETE_DATA_SET => self.active_set,
            "dataset.rename" => self.has_sets,
            EXPORT_DATA_SETS | SAVE_LIBRARY => self.has_variables,
            SELECT_BOUND => self.highlighted_bound,
            SELECT_ALL_BOUND => self.any_bound,
            _ => true,
        }
    }
}

/// The name of command `id`'s menu row and button; the lock's follows `locked`.
fn title(id: &str, locked: bool) -> &'static str {
    match id {
        "variable.define" => tl!("New Variable…"),
        "variable.rename" => tl!("Variable Options…"),
        "variable.makeTextDynamic" => tl!("Make Text Dynamic"),
        "variable.makeVisibilityDynamic" => tl!("Make Visibility Dynamic"),
        "variable.makeImageDynamic" => tl!("Make Image Dynamic"),
        "variable.makeGraphDynamic" => tl!("Make Graph Dynamic"),
        UNBIND => tl!("Unbind Variable"),
        DELETE_VARIABLE => tl!("Delete Variable"),
        LOCK if locked => tl!("Unlock Variables"),
        LOCK => tl!("Lock Variables"),
        "dataset.capture" => tl!("Capture Data Set"),
        "dataset.update" => tl!("Update Data Set"),
        "dataset.new" => tl!("New Data Set…"),
        "dataset.set" => tl!("Edit Data Set…"),
        "dataset.rename" => tl!("Rename Data Set…"),
        DELETE_DATA_SET => tl!("Delete Data Set"),
        IMPORT => tl!("Import…"),
        IMPORT_DATA_SETS => tl!("Import Data Sets…"),
        EXPORT_DATA_SETS => tl!("Export Data Sets…"),
        LOAD_LIBRARY => tl!("Load Variable Library…"),
        SAVE_LIBRARY => tl!("Save Variable Library…"),
        SELECT_BOUND => tl!("Select Bound Object"),
        SELECT_ALL_BOUND => tl!("Select All Bound Objects"),
        _ => "",
    }
}

/// What a pass of the panel asks for, run once the panel is drawn.
enum Act {
    /// Run a command with its params.
    Run(&'static str, Value),
    /// The Data Set box: rename the current data set from the first name to the second.
    Rename(String, String),
    /// A click on a variable's row.
    Click(String),
    /// A context request highlights its variable without changing the canvas selection.
    Highlight(String),
    /// A double click on a variable's row: Variable Options for it.
    Options(String),
}

/// Draw document variables, data sets and their two-row footer of capture and binding controls.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else {
        Text::new(tl!("No document")).shade(Shade::Muted).show(ui);
        return;
    };
    let xml_id = app.session.prefs.identify_objects_by == "xmlId";
    let rows = cached_rows(&mut app.canvas, st, xml_id);
    let states = row_states(st);
    let sort = st.variables_sort;
    let doc_uid = st.uid;
    let reverts = st.reverts;
    let (mut acts, mut pressed) = (Vec::new(), None);
    // The body scrolls above the footer, which stays pinned, so the footer covers none of the body in a short group.
    Stack::new().fill().scroll(Scroll::vertical()).footer(|ui, _| pressed = footer(ui, &states)).show(ui, |ui, _| {
        data_set_bar(ui, &rows.sets, (doc_uid, reverts), &mut acts);
        variable_table(ui, &rows.vars, sort, &states, doc_uid, &mut acts);
        Text::new(tl!("Data Sets")).role(TypeRole::Heading).show(ui);
        data_set_list(ui, &rows.sets, &mut acts);
    });
    if let Some(id) = pressed {
        activate(app, id);
    }
    for act in acts {
        match act {
            Act::Run(id, params) => {
                app.run(id, params).ok();
            }
            Act::Rename(from, to) => rename_active_dataset(app, &from, &to),
            Act::Click(name) => {
                let bound = rows.vars.iter().find(|v| v.name == name).map(|v| v.bound.clone()).unwrap_or_default();
                click_row(app, &name, &bound);
            }
            Act::Highlight(name) => {
                app.run("variable.highlight", json!({"variable": name})).ok();
            }
            Act::Options(name) => {
                crate::dialogs::variables::open(app, "variable.rename", Some(&name));
            }
        }
    }
}

/// The current data set across the top: its name in a box that renames it when the typed name is
/// committed (Enter or leaving the box), the list that chooses another, and the arrows that step
/// through them. `doc` is the document's uid and how many times File › Revert replaced its
/// content. With the current data set's name, it is the box's edit target, so a name typed or
/// being composed and not yet committed is dropped when another document, a reverted one or a data
/// set with another name becomes current. Data sets have no identity besides their names, so a
/// data set that replaces the current one under the same name in the same document takes the
/// unfinished name.
fn data_set_bar(ui: &mut Ui, sets: &[SetRow], doc: (u64, u64), acts: &mut Vec<Act>) {
    let current = sets.iter().find(|s| s.active).map(|s| s.name.as_str());
    Row::new().show(ui, |ui, _| {
        Field::new(tl!("Data Set")).show(ui, |ui, _| {
            let typed = TextField::new(
                tl!("Data Set"),
                Bind::given(current.unwrap_or_default().to_owned()).check_with(current.is_some(), |has_set, name| {
                    // An empty or blank name is the box's to refuse; the engine refuses a taken one. With no current
                    // data set the disabled box is empty, which is no error.
                    if *has_set && name.trim().is_empty() { Validity::Refuse(Message::new(tl!("A data set needs a name"))) } else { Validity::Ok }
                }),
            )
            .enabled(current.is_some())
            .edit_target((doc, current))
            .show(ui)
            .events
            .committed()
            .cloned();
            if let (Some(from), Some(to)) = (current, typed) {
                acts.push(Act::Rename(from.to_owned(), to));
            }
        });
        // The closed list shows no name, only its arrow; the open list marks the current data set.
        let list = IconButton::new(IconId::new("chevron-down")).label(tl!("Data Sets")).tooltip(tl!("Data Sets")).popup(PopupKind::Menu).show(ui);
        Menu::new(tl!("Data Sets")).opened_by(&list.response, Trigger::Press).show(ui, |ui, _| {
            for set in sets {
                if MenuItem::new(set.name.clone()).radio_mark(set.active).show(ui).ran && !set.active {
                    acts.push(Act::Run("dataset.select", json!({"name": set.name})));
                }
            }
        });
        for (icon, label, command) in
            [("chevron-left", tl!("Previous Data Set"), "dataset.prev"), ("chevron-right", tl!("Next Data Set"), "dataset.next")]
        {
            if IconButton::new(IconId::new(icon)).label(label).tooltip(label).enabled(!sets.is_empty()).show(ui).clicked() {
                acts.push(Act::Run(command, json!({})));
            }
        }
    });
}

/// The variables under their three sortable columns: a row's kind, its name and what it drives.
/// A click highlights the row and selects what it drives; a double click opens Variable Options.
fn variable_table(ui: &mut Ui, vars: &[VarRow], sort: VariableSort, states: &RowStates, doc_uid: u64, acts: &mut Vec<Act>) {
    let columns = vec![
        ColumnSpec::new(TYPE, tl!("Type"), ColumnWidth::Content).icon(IconId::new("arrow-up-down")).tip(tl!("Type")).sortable(),
        ColumnSpec::new(NAME, tl!("Variables"), ColumnWidth::fill(1.0)).sortable(),
        ColumnSpec::new(OBJECT, tl!("Objects"), ColumnWidth::fill(1.0)).sortable(),
    ];
    let sorted = SORTS.iter().find(|(_, by)| *by == sort.by).map(|(key, _)| ColumnSort::new(key.clone(), sort.descending));
    let by_name: HashMap<&str, &VarRow> = vars.iter().map(|v| (v.name.as_str(), v)).collect();
    let out = Table::<String>::new(tl!("Variables"), columns)
        .id(ui.scope_id().with(("variables-table", doc_uid)))
        .select(SelectMode::Single)
        .sort(sorted)
        .empty(tl!("None"))
        .selection(Bind::given(states.highlighted.clone().map(Selection::single).unwrap_or_default()))
        .show_items(ui, &keyed(vars, |v| v.name.clone()), &mut |name, icx| {
            let Some(row) = by_name.get(name.as_str()) else { return ListRow::spacer() };
            ListRow::new(row.name.clone())
                .cells(icx.cells())
                .cell_field(TYPE, Icon::new(IconSpec::svg(IconId::new(kind_icon(row.kind)))), |_| {})
                .cell(NAME, row.name.clone())
                .cell(OBJECT, row.object.clone())
                .cell_muted(OBJECT)
        });
    let opening_menu = out.events.iter().any(|event| matches!(event, CollectionEvent::ContextMenu(_)));
    if let Some(request) = &out.menu
        && let Some(row) = by_name.get(request.key.as_str())
    {
        variable_menu(ui, &out.response, row, states, acts);
    }
    for event in out.events {
        match event {
            CollectionEvent::ContextMenu(request) => acts.push(Act::Highlight(request.key)),
            CollectionEvent::Column(ColumnEvent::Sort { key, descending, .. }) => {
                if let Some((_, by)) = SORTS.iter().find(|(column, _)| *column == key) {
                    acts.push(Act::Run("variable.sort", json!({"by": by.id(), "descending": descending})));
                }
            }
            CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } if !opening_menu => {
                acts.extend(keys.into_iter().next().map(Act::Click));
            }
            // A click on the highlighted row changes no selection, and still selects what it drives.
            CollectionEvent::Picked { key, .. } if !opening_menu => acts.push(Act::Click(key)),
            CollectionEvent::Activate(name) if !states.locked => acts.push(Act::Options(name)),
            _ => {}
        }
    }
}

/// A variable's item menu, retained by the table by key and scoped to its document.
/// Row actions name their target explicitly; dynamic actions use the canvas selection.
fn variable_menu(ui: &mut Ui, opener: &egui::Response, row: &VarRow, states: &RowStates, acts: &mut Vec<Act>) {
    Menu::context(row.name.clone(), opener).id(opener.id.with("variable-row-menu")).show(ui, |ui, _| {
        for id in [
            SELECT_BOUND,
            "variable.rename",
            UNBIND,
            "",
            "variable.makeTextDynamic",
            "variable.makeVisibilityDynamic",
            "variable.makeImageDynamic",
            "variable.makeGraphDynamic",
            "",
            DELETE_VARIABLE,
        ] {
            if id.is_empty() {
                Divider::horizontal().show(ui);
                continue;
            }
            let enabled = match id {
                SELECT_BOUND => !row.bound.is_empty(),
                "variable.rename" | DELETE_VARIABLE => !states.locked,
                UNBIND => !row.bound.is_empty() && !states.locked,
                _ => states.enabled(id),
            };
            if MenuItem::new(title(id, states.locked)).enabled(enabled).show(ui).ran {
                acts.push(match id {
                    SELECT_BOUND => Act::Run("select.set", json!({"ids": row.bound})),
                    "variable.rename" => Act::Options(row.name.clone()),
                    UNBIND => Act::Run("variable.unbind", json!({"ids": row.bound, "variable": row.name})),
                    DELETE_VARIABLE => Act::Run("variable.delete", json!({"names": [row.name]})),
                    _ => Act::Run(id, json!({})),
                });
            }
        }
    });
}

/// The data sets, the active one selected; a row the art has drifted from is in italics, so an edit
/// that left the document not matching it is visible. A click on another row applies it.
fn data_set_list(ui: &mut Ui, sets: &[SetRow], acts: &mut Vec<Act>) {
    let active = sets.iter().find(|s| s.active).map(|s| s.name.clone());
    let by_name: HashMap<&str, &SetRow> = sets.iter().map(|s| (s.name.as_str(), s)).collect();
    let out = List::<String>::new(tl!("Data Sets"))
        .select(SelectMode::Single)
        .empty(tl!("None"))
        .selection(Bind::given(active.clone().map(Selection::single).unwrap_or_default()))
        .show_items(ui, &keyed(sets, |s| s.name.clone()), &mut |name, _| {
            let Some(row) = by_name.get(name.as_str()) else { return ListRow::spacer() };
            ListRow::new(format!("{}{} · {}", if row.active { "● " } else { "" }, row.name, row.values)).italic(!row.matches)
        });
    for event in out.events {
        if let CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } = event
            && let Some(name) = keys.into_iter().next()
            && active.as_ref() != Some(&name)
        {
            acts.push(Act::Run("dataset.select", json!({"name": name})));
        }
    }
}

/// The bottom bar: make the selection dynamic, define and delete what the lists show, lock the
/// variables, and capture or update a data set. Returns the command of the button pressed.
fn footer(ui: &mut Ui, states: &RowStates) -> Option<&'static str> {
    let mut pressed = None;
    FooterBar::body().show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            for row in FOOTER {
                Row::new().wrap(true).show(ui, |ui, _| {
                    for &(icon, id) in row {
                        let name = title(id, states.locked);
                        let button = IconButton::new(IconId::new(icon)).label(name).tooltip(name).enabled(states.enabled(id));
                        if button.selected(id == LOCK && states.locked).show(ui).clicked() {
                            pressed = Some(id);
                        }
                    }
                });
            }
        });
    });
    pressed
}

/// Runs the button or row of command `id`: the panel's own through [`run`], the rest as their menu
/// items do.
fn activate(app: &mut VectorcraftApp, id: &str) {
    match run(app, id, &json!({})) {
        Some(Err(e)) => app.status(e),
        Some(Ok(_)) => {}
        None => crate::menus::invoke(app, id, json!({})),
    }
}

/// The panel menu's rows.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    MENU.iter().map(|id| if id.is_empty() { PanelRow::Separator } else { PanelRow::Command(CommandRef::new(*id)) }).collect()
}

/// The titles and enabled states of [`menu_rows`]: the rules the bottom bar follows too.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let rows = app.session.active().map(row_states);
    let locked = rows.as_ref().is_some_and(|s| s.locked);
    for id in MENU.iter().filter(|id| !id.is_empty()) {
        let enabled = rows.as_ref().is_some_and(|s| s.enabled(id));
        states.set(CommandRef::new(*id), CommandState::new().title(title(id, locked)).enabled(enabled));
    }
}

/// Runs the panel's own command `id` (`ui.variables.<row>`); `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    let done = |act: fn(&mut VectorcraftApp), app: &mut VectorcraftApp| {
        act(app);
        Ok(Value::Null)
    };
    Some(match id {
        UNBIND => {
            let ids: Vec<u64> = app.session.active().map(|st| st.selection.objects.iter().map(|id| id.0).collect()).unwrap_or_default();
            app.run("variable.unbind", json!({"ids": ids}))
        }
        DELETE_VARIABLE => done(delete_highlighted, app),
        DELETE_DATA_SET => done(delete_active_dataset, app),
        IMPORT => Ok(import_data_source(app)),
        IMPORT_DATA_SETS => Ok(import_datasets(app)),
        EXPORT_DATA_SETS => Ok(export_datasets(app)),
        LOAD_LIBRARY => Ok(load_library(app)),
        SAVE_LIBRARY => Ok(save_library(app)),
        SELECT_BOUND => done(select_bound_object, app),
        SELECT_ALL_BOUND => {
            let ids: Vec<u64> = app.session.active().map(|st| st.doc.variables.bindings.keys().map(|i| i.0).collect()).unwrap_or_default();
            app.run("select.set", json!({"ids": ids}))
        }
        _ => return None,
    })
}

/// Asks for a file to read with `filters` and runs `command` on it; a cancelled dialog does nothing
/// → what [`file_asks::ask`] returns.
fn ask_open(app: &mut VectorcraftApp, filters: &[(&str, &[&str])], command: &'static str) -> Value {
    let request = filters.iter().fold(PickRequest::open("variables"), |r, (name, exts)| r.filter(*name, exts));
    file_asks::ask(app, request, Owner::Document, move |app, picked| match file_asks::open_params(&picked) {
        Some(mut params) => {
            // The combined importer uses the file name to choose a reader. The dedicated readers already know the format.
            if command != "variable.import" {
                params.remove("name");
            }
            app.run(command, Value::Object(params))
        }
        None => Ok(Value::Null),
    })
}

/// Desktop saves run the path command after the picker, and a question asks before a file that another
/// program put at the picked name meanwhile is replaced ([`save::write_asking_for_source`]); browser saves serialize through the
/// command and give the bytes to the file service for a save or download.
fn ask_save(app: &mut VectorcraftApp, name: &str, filters: &[(&str, &[&str])], command: &'static str, field: &str) -> Value {
    let request = filters.iter().fold(PickRequest::save("variables").file_name(name), |r, (name, exts)| r.filter(*name, exts));
    if !app.files_host().files().browser_saves() {
        return file_asks::ask(app, request, Owner::Document, move |app, picked| {
            let Some(path) = picked.first_path() else { return Ok(Value::Null) };
            let path = path.to_string_lossy().into_owned();
            save::replaces_unasked(app, &path, &path, move |app, path| {
                let drawing = app.session.active().map(|st| (st.uid, st.reverts));
                let source = app.session.active().and_then(|st| lossy_source(st, &Value::Null));
                let write = move |app: &mut VectorcraftApp, path: &str| {
                    if let Some(drawing) = drawing {
                        file_asks::return_to(app, drawing).map_err(|why| tl!(&why).to_owned())?;
                    }
                    app.run(command, json!({"path": path}))
                };
                save::write_asking_for_source(app, path, source, write, |_, _, saved| Ok(saved))
            })
        });
    }
    let output = match app.run(command, json!({})) {
        Ok(output) => output,
        Err(error) => {
            app.status(error);
            return Value::Null;
        }
    };
    let Some(text) = output.get(field).and_then(Value::as_str) else {
        app.status("The export returned no file contents");
        return Value::Null;
    };
    let bytes = text.as_bytes().to_vec();
    file_asks::save(app, request, bytes, Owner::Document, |_, _| Ok(Value::Null))
}

/// Import…: one file dialog for a CSV, TSV, TXT or XML file, and `variable.import` on the chosen
/// file, which reads it by its extension.
fn import_data_source(app: &mut VectorcraftApp) -> Value {
    ask_open(app, &[("Data sources", &["csv", "tsv", "txt", "xml"]), CSV, XML], "variable.import")
}

/// Import Data Sets…: a comma- or tab-separated file, and `dataset.import` on it.
fn import_datasets(app: &mut VectorcraftApp) -> Value {
    ask_open(app, &[CSV], "dataset.import")
}

/// Export Data Sets…: save or download the CSV from `dataset.export`.
fn export_datasets(app: &mut VectorcraftApp) -> Value {
    ask_save(app, "datasets.csv", &[("CSV", &["csv"])], "dataset.export", "csv")
}

/// Load Variable Library…: an XML file, and `variable.loadLibrary` on it.
fn load_library(app: &mut VectorcraftApp) -> Value {
    ask_open(app, &[XML], "variable.loadLibrary")
}

/// Save Variable Library…: save or download the XML from `variable.saveLibrary`.
fn save_library(app: &mut VectorcraftApp) -> Value {
    ask_save(app, "variables.xml", &[XML], "variable.saveLibrary", "xml")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick_variable_source(command: fn(&mut VectorcraftApp) -> Value, name: &str, bytes: &[u8]) -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let picker = crate::tests::picks::scripted(&mut app);
        assert_eq!(command(&mut app), json!({"pending": "fileDialog"}));
        picker.answer_contents(&[(name, bytes)]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        app
    }

    fn browser_xml() -> String {
        let mut source = vectorcraft_engine::Session::new();
        source.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        source.execute("variable.define", &json!({"name": "Caption", "kind": "text"})).unwrap();
        source.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].as_str().unwrap().to_owned()
    }

    #[test]
    fn browser_variable_import_reads_csv_and_tsv_from_the_file_name() {
        for (name, bytes) in [("rows.CSV", &b"Caption,Other\nHello,World\n"[..]), ("rows.tsv", &b"Caption\tOther\nHello\tWorld\n"[..])] {
            let app = pick_variable_source(import_data_source, name, bytes);
            let data = &app.session.active().unwrap().doc.variables;
            assert_eq!(data.datasets.len(), 1, "{name}");
            assert!(data.variables.iter().any(|v| v.name == "Caption"));
        }
    }

    #[test]
    fn browser_variable_import_reads_xml_from_the_file_name() {
        let app = pick_variable_source(import_data_source, "variables.XML", browser_xml().as_bytes());
        assert!(app.session.active().unwrap().doc.variables.variables.iter().any(|v| v.name == "Caption"));
    }

    #[test]
    fn browser_dedicated_variable_importers_accept_file_bytes() {
        let csv = pick_variable_source(import_datasets, "rows.csv", b"Caption\nHello\n");
        assert_eq!(csv.session.active().unwrap().doc.variables.datasets.len(), 1);
        let xml = pick_variable_source(load_library, "variables.xml", browser_xml().as_bytes());
        assert!(xml.session.active().unwrap().doc.variables.variables.iter().any(|v| v.name == "Caption"));
    }
    use crate::i18n::LangExt;

    #[test]
    fn exports_give_the_file_service_the_csv_and_xml_contents() {
        for (command, path, marker) in [(EXPORT_DATA_SETS, "/datasets.csv", "Alice"), (SAVE_LIBRARY, "/variables.xml", "Alice")] {
            let mut app = app_with_data();
            let revision = app.session.active().unwrap().revision;
            let files = Arc::new(craft::host::ScriptedFiles::held().in_browser());
            // The web shell installs its browser file service in the window's context only.
            crate::tests::picks::install_window_files(&mut app, files.clone());
            run(&mut app, command, &json!({})).unwrap().unwrap();
            files.answer(craft::host::Picked::Saved { path: path.into(), file_type: None });
            crate::file_asks::poll(&mut app);
            let bytes = files.file(std::path::Path::new(path)).expect("the file service saved the serialized export");
            let text = String::from_utf8(bytes).unwrap();
            assert!(text.contains(marker), "the export keeps the captured text value");
            assert_eq!(app.session.active().unwrap().revision, revision, "export does not change the drawing");
            let import = if command == EXPORT_DATA_SETS { "dataset.import" } else { "variable.loadLibrary" };
            let params = if command == EXPORT_DATA_SETS { json!({"csv": text}) } else { json!({"xml": text}) };
            app.run(import, params).unwrap();
            let datasets = app.run("dataset.list", json!({})).unwrap();
            assert_eq!(datasets["datasets"].as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn browser_export_completion_keeps_the_drawing_and_reports_write_failures() {
        use craft::host::{Picked, ScriptedFiles};
        for command in [EXPORT_DATA_SETS, SAVE_LIBRARY] {
            for answer in [Picked::Downloaded("export".into()), Picked::Cancelled, Picked::Failed("save was refused".into())] {
                let mut app = app_with_data();
                let revision = app.session.active().unwrap().revision;
                let datasets = app.run("dataset.list", json!({})).unwrap();
                let files = Arc::new(ScriptedFiles::held().in_browser());
                crate::tests::picks::install_files(&mut app, files.clone());
                run(&mut app, command, &json!({})).unwrap().unwrap();
                let failed = matches!(answer, Picked::Failed(_));
                files.answer(answer);
                crate::file_asks::poll(&mut app);
                assert_eq!(app.session.active().unwrap().revision, revision);
                assert_eq!(app.run("dataset.list", json!({})).unwrap(), datasets);
                if failed {
                    assert_eq!(app.ui.status, "save was refused");
                }
            }
        }
    }

    /// A file that only the writer finds at the picked name is kept until the replace question's OK, which saves from
    /// the drawing the command was chosen in and refuses once that drawing closed.
    #[test]
    fn a_variables_save_asks_about_a_file_that_only_its_writer_finds() {
        use crate::tests::picks::{answer_replace, replace_asked, scripted};

        for (command, name) in [(EXPORT_DATA_SETS, "datasets.csv"), (SAVE_LIBRARY, "variables.xml")] {
            for (proceed, close) in [(false, false), (true, false), (true, true)] {
                let dir = vectorcraft_testkit::TempDir::new("variables-save-writer");
                let path = dir.join(name);
                std::fs::write(&path, b"another program's file").unwrap();
                let mut app = app_with_data();
                let picker = scripted(&mut app);
                // The file is not there yet when the save panel's answer is checked.
                app.services.exists = Some(Arc::new(|_: &str| false));
                run(&mut app, command, &json!({})).unwrap().unwrap();
                picker.answer_saved(&path.to_string_lossy(), None);
                file_asks::poll(&mut app);
                assert_eq!(replace_asked(&app).as_deref(), Some(name), "{}", app.ui.status);
                assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "{name}: kept while the question is open");
                if close {
                    app.session.execute("file.close", &json!({"index": 0})).unwrap();
                }
                // The drawing in front now has no variables, so the command would refuse it.
                app.session.add_document(Document::new(80., 80.), None);
                answer_replace(&mut app, proceed);
                let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
                if proceed && !close {
                    assert!(text.contains("Alice"), "{name}: {}", app.ui.status);
                } else {
                    assert_eq!(text, "another program's file", "{name}");
                }
                if close {
                    assert_eq!(app.ui.status, file_asks::closed(), "{name}");
                }
            }
        }
    }

    #[test]
    fn a_failed_variables_download_reports_its_error_after_the_source_closes() {
        use craft::host::{Picked, ScriptedFiles};

        for command in [EXPORT_DATA_SETS, SAVE_LIBRARY] {
            for answer in [Picked::Failed("downloads are blocked".into()), Picked::Cancelled, Picked::Downloaded("export".into())] {
                let mut app = app_with_data();
                let files = Arc::new(ScriptedFiles::held().in_browser());
                crate::tests::picks::install_files(&mut app, files.clone());
                run(&mut app, command, &json!({})).unwrap().unwrap();
                app.session.execute("file.close", &json!({"index": 0})).unwrap();
                app.run("file.new", json!({"width": 80, "height": 80})).unwrap();
                app.status("another drawing");
                let before = app.session.active().unwrap().doc.clone();
                let expected = match &answer {
                    Picked::Failed(error) => error.as_str(),
                    Picked::Cancelled => "another drawing",
                    _ => file_asks::closed(),
                };
                files.answer(answer.clone());
                file_asks::poll(&mut app);
                assert_eq!(app.ui.status, expected);
                assert_eq!(app.session.active().unwrap().doc, before);
            }
        }
    }

    fn app_with_data() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let t = app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].as_u64().unwrap();
        app.session.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        app.session.execute("variable.bind", &json!({"variable": "Name", "ids": [t]})).unwrap();
        app.session.execute("dataset.capture", &json!({})).unwrap();
        app
    }

    /// Frames of the panel with input events, for typing into its Data Set box and pressing its headers.
    struct Driver {
        ctx: egui::Context,
        time: f64,
    }

    impl Driver {
        fn new() -> Self {
            let ctx = crate::testing::ui_context();
            ctx.enable_accesskit();
            Self { ctx, time: 0.0 }
        }

        fn frame(&mut self, app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
            self.time += 0.1;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 600.0));
            let input = egui::RawInput { events, time: Some(self.time), screen_rect: Some(screen), ..Default::default() };
            let mut out = self.ctx.run_ui(input, |ui| show(app, ui));
            out.textures_delta.clear();
            out
        }

        /// The center of the panel's one text box, the Data Set box.
        fn data_set_box(&mut self, app: &mut VectorcraftApp) -> egui::Pos2 {
            use egui::accesskit::Role;
            let nodes = self.nodes(app);
            let (_, node) = nodes.iter().find(|(_, n)| matches!(n.role(), Role::TextInput | Role::MultilineTextInput)).expect("the Data Set box");
            center(node)
        }

        /// Clicks the Data Set box, replaces its text with `text` and presses Enter.
        fn type_name(&mut self, app: &mut VectorcraftApp, text: &str) {
            use egui::{Event, Key, Modifiers, PointerButton};
            let pos = self.data_set_box(app);
            let (button, none) = (PointerButton::Primary, Modifiers::default());
            self.frame(app, vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed: true, modifiers: none }]);
            self.frame(app, vec![Event::PointerButton { pos, button, pressed: false, modifiers: none }]);
            let all = Modifiers { ctrl: true, command: true, ..Default::default() };
            let select_all = Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: all };
            self.frame(app, vec![select_all, Event::Text(text.into())]);
            self.frame(app, vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: none }]);
            self.frame(app, vec![]);
        }

        /// The panel's accessibility nodes after two frames without input.
        fn nodes(&mut self, app: &mut VectorcraftApp) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
            self.frame(app, vec![]);
            let out = self.frame(app, vec![]);
            out.platform_output.accesskit_update.expect("an accessibility tree").nodes
        }

        /// Clicks the center of `node`.
        fn click(&mut self, app: &mut VectorcraftApp, node: &egui::accesskit::Node) {
            self.click_button(app, node, egui::PointerButton::Primary);
        }

        fn click_button(&mut self, app: &mut VectorcraftApp, node: &egui::accesskit::Node, button: egui::PointerButton) {
            use egui::{Event, Modifiers};
            let b = node.bounds().expect("bounds");
            let pos = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
            let none = Modifiers::default();
            self.frame(app, vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed: true, modifiers: none }]);
            self.frame(app, vec![Event::PointerButton { pos, button, pressed: false, modifiers: none }]);
            self.frame(app, vec![]);
        }
    }

    /// The center of `node`'s bounds.
    fn center(node: &egui::accesskit::Node) -> egui::Pos2 {
        let b = node.bounds().expect("bounds");
        egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5)
    }

    fn open_row_menu(d: &mut Driver, app: &mut VectorcraftApp, name: &str) -> Vec<egui::accesskit::Node> {
        let nodes = d.nodes(app);
        let row = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::ListItem && n.label() == Some(name)).expect("variable row");
        d.click_button(app, &row.1, egui::PointerButton::Secondary);
        d.nodes(app).into_iter().filter(|(id, _)| !nodes.iter().any(|(before, _)| before == id)).map(|(_, n)| n).collect()
    }

    fn menu_button(nodes: &[egui::accesskit::Node], label: &str) -> egui::accesskit::Node {
        nodes.iter().find(|n| n.role() == egui::accesskit::Role::MenuItem && n.label().is_some_and(|s| s.trim() == label)).expect(label).clone()
    }

    #[test]
    fn right_click_highlights_row_and_select_bound_object_uses_it() {
        let mut app = app_with_data();
        app.run("variable.define", json!({"name": "Other", "kind": "visibility"})).unwrap();
        app.run("variable.highlight", json!({"variable": "Other"})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        let st = app.session.active().unwrap();
        assert_eq!(highlighted_row(st).as_deref(), Some("Name"));
        assert!(st.selection.objects.is_empty(), "right click must preserve canvas selection");
        let bound = st.doc.variables.objects_of("Name");
        app.run("variable.highlight", json!({"variable": "Other"})).unwrap();
        d.click(&mut app, &menu_button(&nodes, "Select Bound Object"));
        assert_eq!(app.session.active().unwrap().selection.objects, bound);
    }

    #[test]
    fn keyboard_opens_focused_row_menu_without_changing_canvas_selection() {
        use egui::{Event, Key, Modifiers};
        let mut app = app_with_data();
        let selected = app.session.active().unwrap().selection.objects.clone();
        let mut d = Driver::new();
        let nodes = d.nodes(&mut app);
        let table_id = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Table).unwrap().0;
        let key = |key, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        for _ in 0..20 {
            if d.ctx.memory(|m| m.focused()).is_some_and(|id| id.value() == table_id.0) {
                break;
            }
            d.frame(&mut app, vec![key(Key::Tab, Modifiers::NONE)]);
            d.frame(&mut app, vec![]);
        }
        assert!(d.ctx.memory(|m| m.focused()).is_some_and(|id| id.value() == table_id.0), "Tab must focus the variable table");
        // The table owns keyboard focus; Down establishes its focused row before requesting its menu.
        d.frame(&mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        d.frame(&mut app, vec![key(Key::F10, Modifiers::SHIFT)]);
        let nodes = d.nodes(&mut app).into_iter().map(|(_, n)| n).collect::<Vec<_>>();
        assert!(!menu_button(&nodes, "Select Bound Object").is_disabled());
        assert_eq!(highlighted_row(app.session.active().unwrap()).as_deref(), Some("Name"));
        assert_eq!(app.session.active().unwrap().selection.objects, selected);
        d.frame(&mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(!d.nodes(&mut app).iter().any(|(_, n)| n.role() == egui::accesskit::Role::MenuItem));
    }

    #[test]
    fn context_menu_deletes_clicked_variable_in_one_undo_step() {
        let mut app = app_with_data();
        app.run("variable.define", json!({"name": "Other", "kind": "visibility"})).unwrap();
        app.run("variable.highlight", json!({"variable": "Other"})).unwrap();
        let before = undo_steps(&app);
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        // A command can change the highlight while this row's menu remains open.
        app.run("variable.highlight", json!({"variable": "Other"})).unwrap();
        app.run("variable.sort", json!({"by": "name", "descending": true})).unwrap();
        d.frame(&mut app, vec![]);
        d.click(&mut app, &menu_button(&nodes, "Delete Variable"));
        let st = app.session.active().unwrap();
        assert!(st.doc.variables.variable("Name").is_none());
        assert!(st.doc.variables.variable("Other").is_some());
        assert_eq!(undo_steps(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.active().unwrap().doc.variables.variable("Name").is_some());
        assert!(!app.session.active().unwrap().doc.variables.objects_of("Name").is_empty());
    }

    #[test]
    fn context_menu_unbinds_only_clicked_variable() {
        let mut app = app_with_data();
        let bound = app.session.active().unwrap().doc.variables.objects_of("Name");
        app.run("variable.define", json!({"name": "Visible", "kind": "visibility"})).unwrap();
        app.run("variable.bind", json!({"variable": "Visible", "ids": [bound[0].0]})).unwrap();
        let before = undo_steps(&app);
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        d.click(&mut app, &menu_button(&nodes, "Unbind Variable"));
        let st = app.session.active().unwrap();
        assert!(st.doc.variables.objects_of("Name").is_empty());
        assert_eq!(st.doc.variables.objects_of("Visible"), bound);
        assert_eq!(undo_steps(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Name"), bound);
    }

    #[test]
    fn context_menu_unbinds_both_group_and_nested_object() {
        let mut app = app_with_data();
        let text = app.session.active().unwrap().doc.variables.objects_of("Name")[0];
        let rect = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [text.0, rect]})).unwrap();
        let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("variable.define", json!({"name": "Visible", "kind": "visibility"})).unwrap();
        // Bind separately so both the group and its child have the variable.
        for id in [group, text.0] {
            app.run("variable.bind", json!({"variable": "Visible", "ids": [id]})).unwrap();
        }
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Visible").len(), 2);
        let before = undo_steps(&app);
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Visible");
        d.click(&mut app, &menu_button(&nodes, "Unbind Variable"));
        assert!(app.session.active().unwrap().doc.variables.objects_of("Visible").is_empty());
        assert_eq!(undo_steps(&app), before + 1);
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Name"), vec![text]);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Visible").len(), 2);
    }

    #[test]
    fn context_menu_cannot_act_on_same_named_variable_in_another_document() {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        for label in ["Delete Variable", "Unbind Variable"] {
            let mut app = app_with_data();
            let original = app.session.active().unwrap().doc.variables.clone();
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            let text = app.run("text.create", json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].clone();
            app.run("variable.define", json!({"name": "Name", "kind": "text"})).unwrap();
            app.run("variable.bind", json!({"variable": "Name", "ids": [text]})).unwrap();
            let other = app.session.active().unwrap().doc.variables.clone();
            assert!(app.session.set_active(0));
            let mut d = Driver::new();
            let nodes = open_row_menu(&mut d, &mut app, "Name");
            let action = menu_button(&nodes, label);
            let target_node = d
                .nodes(&mut app)
                .into_iter()
                .find(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == action.label())
                .expect("the open menu action")
                .0;
            assert!(app.session.set_active(1));
            assert!(!d.nodes(&mut app).iter().any(|(id, _)| *id == target_node), "{label}: the old menu carried over");
            // A queued accessibility click must not dispatch the old menu action in the new document.
            d.frame(
                &mut app,
                vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Click,
                    target_node,
                    target_tree: TreeId::ROOT,
                    data: None,
                })],
            );
            assert_eq!(app.session.active().unwrap().doc.variables, other, "{label}: changed the second document");
            assert!(app.session.set_active(0));
            assert_eq!(app.session.active().unwrap().doc.variables, original, "{label}: changed the first document");
        }
    }

    #[test]
    fn context_menu_make_text_dynamic_requires_text_without_a_text_binding() {
        let mut app = app_with_data();
        let text = app.session.active().unwrap().doc.variables.objects_of("Name")[0];
        app.run("select.set", json!({"ids": [text.0]})).unwrap();
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        assert!(menu_button(&nodes, "Make Text Dynamic").is_disabled());
        assert!(!menu_button(&nodes, "Make Visibility Dynamic").is_disabled());
        d.frame(
            &mut app,
            vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
        );
        app.run("variable.unbind", json!({"ids": [text.0], "variable": "Name"})).unwrap();
        app.run("variable.define", json!({"name": "Visible", "kind": "visibility"})).unwrap();
        app.run("variable.bind", json!({"variable": "Visible", "ids": [text.0]})).unwrap();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        assert!(!menu_button(&nodes, "Make Text Dynamic").is_disabled(), "visibility bindings do not prevent a text variable");
        let before = undo_steps(&app);
        d.click(&mut app, &menu_button(&nodes, "Make Text Dynamic"));
        let vars = &app.session.active().unwrap().doc.variables;
        let bound = vars.bindings.get(&text).unwrap();
        assert!(bound.contains("Visible"));
        assert_eq!(vars.variables.iter().filter(|v| v.kind == VariableKind::Text && bound.contains(&v.name)).count(), 1);
        assert_eq!(undo_steps(&app), before + 1);
    }

    #[test]
    fn context_menu_disables_edits_when_locked_and_selection_actions_when_empty() {
        let mut app = app_with_data();
        app.run("variable.lock", json!({})).unwrap();
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        assert!(!menu_button(&nodes, "Select Bound Object").is_disabled());
        for label in [
            "Variable Options…",
            "Unbind Variable",
            "Make Text Dynamic",
            "Make Visibility Dynamic",
            "Make Image Dynamic",
            "Make Graph Dynamic",
            "Delete Variable",
        ] {
            assert!(menu_button(&nodes, label).is_disabled(), "{label}");
        }
        let mut app = app_with_data();
        app.run("variable.define", json!({"name": "Unbound", "kind": "visibility"})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        let nodes = open_row_menu(&mut Driver::new(), &mut app, "Unbound");
        for label in
            ["Select Bound Object", "Unbind Variable", "Make Text Dynamic", "Make Visibility Dynamic", "Make Image Dynamic", "Make Graph Dynamic"]
        {
            assert!(menu_button(&nodes, label).is_disabled(), "{label}");
        }
        assert!(!menu_button(&nodes, "Delete Variable").is_disabled());
    }

    fn set_names(app: &mut VectorcraftApp) -> Vec<String> {
        let sets = app.run("dataset.list", json!({})).unwrap();
        sets["datasets"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap_or_default().to_string()).collect()
    }

    fn undo_steps(app: &VectorcraftApp) -> usize {
        app.session.active().unwrap().history.undo.len()
    }

    /// The same name adds no undo step; an empty name is refused by the box and a taken one by the
    /// engine, whose reason the status bar shows, and the names stay as they were. A new name renames
    /// the current data set in one undo step.
    #[test]
    fn the_data_set_box_refuses_an_empty_or_taken_name() {
        let mut app = app_with_data();
        app.session.execute("dataset.capture", &json!({})).unwrap();
        app.session.execute("dataset.select", &json!({"name": "Data Set 1"})).unwrap();
        let before = undo_steps(&app);
        let mut d = Driver::new();
        d.type_name(&mut app, "Data Set 1");
        assert_eq!(undo_steps(&app), before, "the same name runs nothing");
        for name in ["   ", "Data Set 2"] {
            app.ui.status.clear();
            d.type_name(&mut app, name);
            assert_eq!(set_names(&mut app), ["Data Set 1", "Data Set 2"], "{name:?}");
            assert_eq!(undo_steps(&app), before, "{name:?}");
        }
        assert!(!app.ui.status.is_empty(), "the status bar says why a taken name is refused");
        d.type_name(&mut app, "Spring");
        assert_eq!(set_names(&mut app), ["Spring", "Data Set 2"]);
        assert_eq!(undo_steps(&app), before + 1, "a new name renames in one undo step");
        // Through the helper too: an unchanged or padded name runs nothing.
        rename_active_dataset(&mut app, "Spring", " Spring ");
        assert_eq!(undo_steps(&app), before + 1);
    }

    /// A document whose one data set, "Spring", is current.
    fn add_spring(app: &mut VectorcraftApp) {
        let t = app.run("text.create", json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].as_u64().unwrap();
        app.run("variable.define", json!({"name": "Name", "kind": "text"})).unwrap();
        app.run("variable.bind", json!({"variable": "Name", "ids": [t]})).unwrap();
        app.run("dataset.capture", json!({})).unwrap();
        app.run("dataset.rename", json!({"name": "Data Set 1", "newName": "Spring"})).unwrap();
    }

    /// Clicks the Data Set box and types `text` over its name without pressing Enter.
    fn start_typing(panel: &mut crate::tests::panel_harness::Panel, text: &str) {
        panel.click_role(tl!("Data Set"), craft::ui::contract::Role::TEXT_INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
    }

    /// With no current data set the Data Set box is empty and disabled, and shows no error. A blank
    /// name typed over a data set's shows the error, and Escape takes the error away with the name.
    #[test]
    fn the_data_set_box_shows_its_error_only_for_a_typed_blank_name() {
        use crate::tests::panel_harness::Panel;
        let field = craft::ui::contract::Role::TEXT_INPUT;
        let error = tl!("A data set needs a name");
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(!panel.enabled_role(tl!("Data Set"), field), "there is no data set to rename");
        assert!(panel.painted(error).is_empty(), "no error before any input: {:?}", panel.texts());
        add_spring(&mut panel.app());
        panel.frame();
        panel.frame();
        assert!(panel.painted(error).is_empty(), "a named data set is no error: {:?}", panel.texts());
        start_typing(&mut panel, "  ");
        panel.frame();
        assert!(!panel.painted(error).is_empty(), "a typed blank name shows why it is refused: {:?}", panel.texts());
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.frame();
        assert!(panel.painted(error).is_empty(), "Escape puts the name back: {:?}", panel.texts());
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "nothing was renamed");
    }

    /// A name typed into the Data Set box renames nothing until it is committed, and it is dropped
    /// when another document becomes current, even when that document's current data set has the
    /// same name: Enter there renames neither document's data set.
    #[test]
    fn an_unfinished_data_set_name_does_not_rename_another_documents_data_set() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for _ in 0..2 {
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            add_spring(&mut app);
        }
        app.run("document.activate", json!({"index": 0})).unwrap();
        let steps = undo_steps(&app);
        let mut panel = Panel::new(app, show);
        let names = |panel: &Panel| -> Vec<Vec<String>> {
            panel.app().session.documents().iter().map(|st| st.doc.variables.datasets.iter().map(|d| d.name.clone()).collect()).collect()
        };
        start_typing(&mut panel, "Summer");
        assert_eq!(names(&panel), [["Spring"], ["Spring"]], "typing renames nothing before Enter");
        assert_eq!(undo_steps(&panel.app()), steps, "typing adds no undo step");
        panel.app().run("document.activate", json!({"index": 1})).unwrap();
        panel.frame();
        panel.frame();
        let field = craft::ui::contract::Role::TEXT_INPUT;
        assert!(panel.focused_nth(field, 0), "the box keeps the focus through the switch");
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Spring"), "the box shows the other document's name");
        assert_eq!(names(&panel), [["Spring"], ["Spring"]], "switching documents renames nothing");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(names(&panel), [["Spring"], ["Spring"]], "Enter in the other document renames neither data set");
    }

    /// A name typed into the Data Set box and not yet committed is dropped by File › Revert, which
    /// restores a data set of the same name: Enter afterwards does not rename the restored one.
    #[test]
    fn an_unfinished_data_set_name_does_not_rename_the_data_set_file_revert_restores() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        let dir = vectorcraft_testkit::TempDir::new("variables-revert");
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        // An unsaved edit, so the revert has changes to throw away.
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        let mut panel = Panel::new(app, show);
        start_typing(&mut panel, "Summer");
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "the revert restores the data set");
        let steps = undo_steps(&panel.app());
        panel.frame();
        panel.frame();
        let field = craft::ui::contract::Role::TEXT_INPUT;
        assert!(panel.focused_nth(field, 0), "the box keeps the focus through the revert");
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Spring"), "the box shows the restored name");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "the restored data set keeps its name");
        assert_eq!(undo_steps(&panel.app()), steps, "no rename runs");
    }

    /// A name typed into the Data Set box and not yet committed is dropped when another data set of
    /// the same document becomes current: Enter afterwards renames neither data set. With the same
    /// data set current, Enter renames it.
    #[test]
    fn an_unfinished_data_set_name_does_not_rename_the_next_data_set() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        app.run("dataset.capture", json!({"name": "Autumn"})).unwrap();
        app.run("dataset.select", json!({"name": "Spring"})).unwrap();
        let mut panel = Panel::new(app, show);
        start_typing(&mut panel, "Summer");
        panel.app().run("dataset.next", json!({})).unwrap();
        panel.frame();
        panel.frame();
        let field = craft::ui::contract::Role::TEXT_INPUT;
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Autumn"), "the box shows the next data set's name");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring", "Autumn"], "Enter renames neither data set");
        start_typing(&mut panel, "Winter");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring", "Winter"], "Enter renames the data set the name was typed for");
    }

    /// A name being composed with an input method in the Data Set box is dropped when another data
    /// set becomes current: the composition's commit and Enter rename neither data set.
    #[test]
    fn a_composed_data_set_name_does_not_rename_the_next_data_set() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        app.run("dataset.capture", json!({"name": "Autumn"})).unwrap();
        app.run("dataset.select", json!({"name": "Spring"})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.click_role(tl!("Data Set"), craft::ui::contract::Role::TEXT_INPUT);
        let preedit = |text: &str| egui::Event::Ime(egui::ImeEvent::Preedit { text: text.into(), active_range_chars: Some(0..text.chars().count()) });
        let field = craft::ui::contract::Role::TEXT_INPUT;
        panel.frame_with(vec![preedit("Sum")]);
        assert!(panel.value_role(tl!("Data Set"), field).is_some_and(|name| name.contains("Sum")), "the box shows the composition");
        panel.app().run("dataset.next", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.focused_nth(field, 0), "the box keeps the focus through the switch");
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Autumn"), "the box shows the next data set's name");
        panel.frame_with(vec![egui::Event::Ime(egui::ImeEvent::Commit("Summer".into()))]);
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Autumn"), "the commit does not reach the box");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring", "Autumn"], "the composition renames neither data set");
    }

    /// Leaving the Data Set box with Tab commits the typed name as one undo step, and Escape puts
    /// the current name back without renaming anything.
    #[test]
    fn leaving_the_data_set_box_renames_once_and_escape_renames_nothing() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        let steps = undo_steps(&app);
        let mut panel = Panel::new(app, show);
        let field = craft::ui::contract::Role::TEXT_INPUT;
        start_typing(&mut panel, "Summer");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Spring"), "Escape puts the name back");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "Escape renames nothing");
        assert_eq!(undo_steps(&panel.app()), steps, "Escape adds no undo step");
        start_typing(&mut panel, "Summer");
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "typing renames nothing");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Summer"], "Tab commits the typed name");
        assert_eq!(undo_steps(&panel.app()), steps + 1, "the rename is one undo step");
    }

    /// A press on a column header sorts the list by that column, and a second press on it reverses
    /// the order, as `variable.list` reports it; sorting is not an edit.
    #[test]
    fn a_header_click_sorts_the_list_and_a_second_click_reverses_it() {
        use egui::accesskit::Role;
        let mut app = app_with_data();
        let t = app.session.execute("text.create", &json!({"x": 10, "y": 80, "text": "Bob"})).unwrap()["id"].as_u64().unwrap();
        app.session.execute("layer.setProps", &json!({"id": t, "name": "Aaron"})).unwrap();
        let alice = app.session.doc().unwrap().doc.variables.objects_of("Name")[0];
        app.session.execute("layer.setProps", &json!({"id": alice.0, "name": "Bella"})).unwrap();
        app.session.execute("variable.define", &json!({"name": "age", "kind": "visibility"})).unwrap();
        app.session.execute("variable.bind", &json!({"variable": "age", "ids": [t]})).unwrap();
        let listed = |app: &mut VectorcraftApp| -> Vec<String> {
            let list = app.run("variable.list", json!({})).unwrap();
            list["variables"].as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap().to_string()).collect()
        };
        let sort = |app: &VectorcraftApp| {
            let s = app.session.doc().unwrap().variables_sort;
            (s.by, s.descending)
        };
        let steps = undo_steps(&app);
        let mut d = Driver::new();
        // Objects: Aaron (age's type) before Bella (Name's); Type: text before visibility.
        for (header, key, ascending) in [
            ("Variables", VariableSortKey::Name, ["age", "Name"]),
            ("Objects", VariableSortKey::Object, ["age", "Name"]),
            ("Type", VariableSortKey::Type, ["Name", "age"]),
        ] {
            for descending in [false, true] {
                let nodes = d.nodes(&mut app);
                let (_, cell) = nodes.iter().find(|(_, n)| n.role() == Role::ColumnHeader && n.label() == Some(header)).expect("the header");
                let cell = cell.clone();
                d.click(&mut app, &cell);
                assert_eq!(sort(&app), (key, descending), "{header}");
                let mut want = ascending.map(str::to_string).to_vec();
                if descending {
                    want.reverse();
                }
                assert_eq!(listed(&mut app), want, "{header}");
            }
        }
        assert_eq!(undo_steps(&app), steps, "no undo step");
    }

    /// The panel menu's rows each have a state, and the rows that act on the selection, the highlight,
    /// the bindings or the variables follow them and the lock, as the bottom bar's buttons do; the
    /// Lock row reads Unlock Variables once they are locked.
    #[test]
    fn the_variables_menu_rows_follow_the_row_states() {
        let states = |app: &VectorcraftApp| {
            let mut states = CommandStates::default();
            menu_states(app, &mut states);
            states
        };
        let on = |app: &VectorcraftApp, id: &str| states(app).get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled);
        let check = |app: &VectorcraftApp, rows: &[(&str, bool)], when: &str| {
            for (id, want) in rows {
                assert_eq!(on(app, id), *want, "{id} {when}");
            }
        };
        let mut app = app_with_data();
        let listed = states(&app);
        for row in menu_rows(&app) {
            if let PanelRow::Command(c) = row {
                assert!(listed.get(&c).is_some(), "{} has no state", c.id);
            }
        }
        let t = app.session.doc().unwrap().doc.variables.objects_of("Name")[0].0;
        // The text just made is selected.
        app.run("select.none", json!({})).unwrap();
        let nothing_picked =
            [("variable.makeTextDynamic", false), (UNBIND, false), (DELETE_VARIABLE, false), (SELECT_BOUND, false), (SELECT_ALL_BOUND, true)];
        check(&app, &nothing_picked, "with nothing selected or highlighted");
        app.run("select.set", json!({"ids": [t]})).unwrap();
        app.run("variable.highlight", json!({"variable": "Name"})).unwrap();
        check(&app, &[("variable.makeTextDynamic", false), (UNBIND, true), (DELETE_VARIABLE, true), (SELECT_BOUND, true)], "on the bound text");
        app.run("variable.lock", json!({})).unwrap();
        let locked =
            [("variable.makeTextDynamic", false), ("variable.define", false), ("variable.rename", false), (DELETE_VARIABLE, false), (UNBIND, true)];
        check(&app, &locked, "while locked");
        assert_eq!(states(&app).get(&CommandRef::new(LOCK)), Some(&CommandState::new().title(tl!("Unlock Variables")).enabled(true)));
        let none = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        check(&none, &[("variable.define", false), ("dataset.capture", false)], "without a document");
    }

    /// What the panel acts on is the highlight, and only while it names a variable: a stale one
    /// (deleted elsewhere, undone) highlights nothing, so Delete and Options… stay disabled.
    #[test]
    fn a_highlight_of_a_deleted_variable_highlights_nothing() {
        let mut app = app_with_data();
        app.session.execute("variable.highlight", &json!({"variable": "Name"})).unwrap();
        assert_eq!(highlighted_row(app.session.doc().unwrap()).as_deref(), Some("Name"));
        assert_eq!(bound_objects(app.session.doc().unwrap(), "Name").len(), 1);
        app.session.execute("variable.delete", &json!({"names": ["Name"]})).unwrap();
        assert!(highlighted_row(app.session.doc().unwrap()).is_none());
    }

    /// The reviewer's regression case, through the calls the panel and its menu make: highlight
    /// a variable, Select Bound Object, then delete one variable and the current dataset. The
    /// selection lands on what the row drives with the binding intact, and the others remain.
    #[test]
    fn selecting_and_deleting_act_on_the_highlighted_row_only() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let a = app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].as_u64().unwrap();
        let b = app.session.execute("text.create", &json!({"x": 10, "y": 80, "text": "Bob"})).unwrap()["id"].as_u64().unwrap();
        for (name, id) in [("Name", a), ("Other", b)] {
            app.session.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
            app.session.execute("variable.bind", &json!({"variable": name, "ids": [id]})).unwrap();
        }
        app.session.execute("dataset.capture", &json!({})).unwrap();
        app.session.execute("dataset.capture", &json!({})).unwrap();
        app.session.execute("dataset.select", &json!({"name": "Data Set 1"})).unwrap();

        // A row click highlights; Select Bound Object selects what it drives, binding intact.
        click_row(&mut app, "Name", &[a]);
        assert_eq!(app.session.doc().unwrap().selection.objects, vec![NodeId(a)]);
        assert!(!app.session.doc().unwrap().doc.variables.objects_of("Name").is_empty());
        select_bound_object(&mut app);
        assert_eq!(app.session.doc().unwrap().selection.objects, vec![NodeId(a)]);
        assert!(!app.session.doc().unwrap().doc.variables.objects_of("Name").is_empty());

        // Delete Variable deletes the highlighted one; Delete Data Set the current one.
        delete_highlighted(&mut app);
        delete_active_dataset(&mut app);
        let vars = app.run("variable.list", json!({})).unwrap();
        assert_eq!(vars["variables"].as_array().unwrap().len(), 1);
        assert_eq!(vars["variables"][0]["name"], "Other");
        let sets = app.run("dataset.list", json!({})).unwrap();
        assert_eq!(sets["datasets"].as_array().unwrap().len(), 1);
        assert_eq!(sets["datasets"][0]["name"], "Data Set 2");
    }

    /// A click on the highlighted row selects what it drives again, as a click on any other row
    /// does: after the art is deselected on the canvas, the row stays highlighted, and a second
    /// click on it selects the bound object.
    #[test]
    fn a_click_on_the_highlighted_row_selects_its_bound_object_again() {
        use crate::tests::panel_harness::Panel;
        let mut app = app_with_data();
        let bound = app.session.doc().unwrap().doc.variables.objects_of("Name")[0];
        app.session.execute("select.set", &json!({"ids": []})).unwrap();
        let mut p = Panel::new(app, show);
        let selected = |p: &Panel| p.app().session.doc().unwrap().selection.objects.clone();
        let highlighted = |p: &Panel| highlighted_row(p.app().session.doc().unwrap());
        p.click("Name");
        assert_eq!(highlighted(&p).as_deref(), Some("Name"));
        assert_eq!(selected(&p), vec![bound], "the first click selects the bound object");
        p.app().session.execute("select.set", &json!({"ids": []})).unwrap();
        assert!(selected(&p).is_empty());
        // A second later, so the two clicks are not a double click.
        p.advance(1.0);
        p.click("Name");
        assert_eq!(highlighted(&p).as_deref(), Some("Name"));
        assert_eq!(selected(&p), vec![bound], "a click on the highlighted row selects the bound object again");
    }

    /// The rows as the panel built them on every frame before [`cached_rows`] kept them: the
    /// identity checks compare against it.
    fn old_rows(st: &DocState, xml_id: bool) -> Rows {
        let all = &st.doc.variables.variables;
        let vars: Vec<VarRow> = variable_order(st, xml_id)
            .into_iter()
            .filter_map(|i| all.get(i))
            .map(|v| {
                let bound: Vec<u64> = st.doc.variables.objects_of(&v.name).iter().map(|i| i.0).collect();
                let object = match bound.as_slice() {
                    [] => String::new(),
                    [one] => st.doc.node(NodeId(*one)).map(|n| n.identify_label(xml_id)).unwrap_or_default(),
                    _ => tl!("Multiple objects").to_string(),
                };
                VarRow { name: v.name.clone(), kind: v.kind, bound, object }
            })
            .collect();
        let current = st.doc.captured_values();
        let sets: Vec<SetRow> = st
            .doc
            .variables
            .datasets
            .iter()
            .map(|d| SetRow {
                name: d.name.clone(),
                values: d.values.len(),
                active: st.doc.variables.active_dataset.as_deref() == Some(d.name.as_str()),
                matches: d.matches(&current),
            })
            .collect();
        Rows { vars, sets }
    }

    fn built() -> u64 {
        BUILT.with(|n| n.get())
    }

    /// Frames drawn while nothing changes build the rows once and draw the same rows after that.
    #[test]
    fn frames_without_a_change_build_the_rows_once() {
        let mut app = app_with_data();
        let mut d = Driver::new();
        d.frame(&mut app, vec![]);
        let before = built();
        for _ in 0..5 {
            d.frame(&mut app, vec![]);
        }
        assert_eq!(built(), before, "frames of an unchanged document built the rows again");
        let st = app.session.active().unwrap();
        assert!(Rc::ptr_eq(&cached_rows(&mut app.canvas, st, false), &cached_rows(&mut app.canvas, st, false)));
        assert_eq!(*cached_rows(&mut app.canvas, st, false), old_rows(st, false));
    }

    /// Draws a frame after `what` changed one of the rows' inputs, checks that the frame built the
    /// rows again and that they equal the rows the old per-frame build gives, and returns them.
    fn rebuilt(d: &mut Driver, app: &mut VectorcraftApp, what: &str) -> Rc<Rows> {
        let before = built();
        d.frame(app, vec![]);
        assert!(built() > before, "{what}: the frame drew the rows it kept");
        let xml_id = app.session.prefs.identify_objects_by == "xmlId";
        let st = app.session.active().unwrap();
        let rows = cached_rows(&mut app.canvas, st, xml_id);
        assert_eq!(*rows, old_rows(st, xml_id), "{what}");
        rows
    }

    fn matches(rows: &Rows, set: &str) -> bool {
        rows.sets.iter().find(|s| s.name == set).unwrap_or_else(|| panic!("no data set {set}")).matches
    }

    /// Each input of the rows builds them again: an edit, the list's order, Identify Objects By,
    /// the interface language, new art on a locked artboard selected or deselected without a new
    /// revision, Undo, Redo and another document.
    #[test]
    fn each_input_of_the_rows_builds_them_again() {
        let mut app = app_with_data();
        let mut d = Driver::new();
        d.frame(&mut app, vec![]);
        let t = app.session.active().unwrap().doc.variables.objects_of("Name")[0].0;

        app.session.execute("variable.define", &json!({"name": "Shown", "kind": "visibility"})).unwrap();
        assert_eq!(rebuilt(&mut d, &mut app, "variable.define").vars.len(), 2);
        let r = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.session.execute("variable.bind", &json!({"variable": "Shown", "ids": [r]})).unwrap();
        let rows = rebuilt(&mut d, &mut app, "variable.bind");
        assert_eq!(rows.vars.iter().find(|v| v.name == "Shown").map(|v| v.bound.clone()), Some(vec![r]));
        app.session.execute("dataset.capture", &json!({})).unwrap();
        assert_eq!(rebuilt(&mut d, &mut app, "dataset.capture").sets.len(), 2);
        app.session.execute("text.editRange", &json!({"id": t, "insert": "Bob"})).unwrap();
        assert!(!matches(&rebuilt(&mut d, &mut app, "an edit of bound text"), "Data Set 1"));

        // On a locked artboard the text is not read, so the data set no longer differs from it.
        app.session.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        assert!(matches(&rebuilt(&mut d, &mut app, "artboard lock"), "Data Set 1"));
        // New art there is read again; selecting or deselecting it keeps the revision.
        let revision = app.session.active().unwrap().revision;
        app.session.active().unwrap().doc.new_art.set(Arc::new(HashSet::from([NodeId(t)])));
        assert!(!matches(&rebuilt(&mut d, &mut app, "new art selected"), "Data Set 1"));
        app.session.active().unwrap().doc.new_art.set(Arc::default());
        assert!(matches(&rebuilt(&mut d, &mut app, "new art deselected"), "Data Set 1"));
        assert_eq!(app.session.active().unwrap().revision, revision, "new art moved the revision");
        app.session.execute("artboard.setProps", &json!({"index": 0, "locked": false})).unwrap();
        assert!(!matches(&rebuilt(&mut d, &mut app, "artboard unlock"), "Data Set 1"));

        app.session.execute("variable.sort", &json!({"by": "name", "descending": true})).unwrap();
        let names: Vec<String> = rebuilt(&mut d, &mut app, "variable.sort").vars.iter().map(|v| v.name.clone()).collect();
        assert_eq!(names, ["Shown", "Name"]);

        // Identify Objects By names the one object by its XML id; the preference is not an edit.
        app.session.execute("layer.setProps", &json!({"id": r, "name": "My Rect #2"})).unwrap();
        rebuilt(&mut d, &mut app, "layer.setProps");
        app.session.prefs.identify_objects_by = "xmlId".into();
        let rows = rebuilt(&mut d, &mut app, "Identify Objects By");
        assert_eq!(rows.vars.iter().find(|v| v.name == "Shown").map(|v| v.object.as_str()), Some("My_Rect__x23_2"));
        app.session.prefs.identify_objects_by = "objectName".into();
        rebuilt(&mut d, &mut app, "Identify Objects By back");

        // A variable bound to more than one object says so in the interface language.
        app.session.execute("variable.bind", &json!({"variable": "Shown", "ids": [t]})).unwrap();
        rebuilt(&mut d, &mut app, "a second binding");
        crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
        let rows = rebuilt(&mut d, &mut app, "the language");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(rows.vars.iter().find(|v| v.name == "Shown").map(|v| v.object.as_str()), Some("Mehrere Objekte"));
        let rows = rebuilt(&mut d, &mut app, "the language back");
        assert_eq!(rows.vars.iter().find(|v| v.name == "Shown").map(|v| v.object.as_str()), Some("Multiple objects"));

        app.session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(rebuilt(&mut d, &mut app, "edit.undo").vars.iter().find(|v| v.name == "Shown").map(|v| v.bound.len()), Some(1));
        app.session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(rebuilt(&mut d, &mut app, "edit.redo").vars.iter().find(|v| v.name == "Shown").map(|v| v.bound.len()), Some(2));

        // Another document, and back.
        app.session.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        assert!(rebuilt(&mut d, &mut app, "another document").vars.is_empty());
        assert!(app.session.set_active(0));
        assert_eq!(rebuilt(&mut d, &mut app, "the first document again").vars.len(), 2);
    }

    /// A menu item that needs a name opens the dialog rather than running the command with
    /// empty params, which would only say "missing `name`".
    #[test]
    fn the_menu_dialogs_open_instead_of_failing() {
        let mut app = app_with_data();
        let ctx = crate::testing::ui_context();
        app.ui_ctx = Some(ctx.clone());
        for (cmd, field) in [
            ("variable.define", "kind"),
            ("variable.rename", "newName"),
            ("variable.bind", "variable"),
            ("dataset.new", "name"),
            ("dataset.rename", "newName"),
            ("dataset.select", "name"),
        ] {
            crate::menus::invoke(&mut app, cmd, json!({}));
            let open = crate::tests::picks::open_dialogs(&app).pop().unwrap_or_else(|| panic!("{cmd} opened no dialog"));
            assert_eq!(open.key.as_deref(), Some(crate::dialogs::variables::KEY), "{cmd}");
            assert!(open.fields.as_ref().is_some_and(|f| f.get(field).is_some()), "{cmd}: no `{field}` field");
            app.dialogs().expect("the window's dialog host").with(|host| host.cancel_by_id(&ctx, open.id));
        }
    }

    /// The Type column's header shows its whole word, with room for its sort mark, in a panel as
    /// narrow as an icon-column flyout.
    #[test]
    fn the_type_column_header_shows_its_whole_word() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("variable.define", json!({"name": "Caption", "kind": "text"})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(310.0, 300.0));
        panel.frame();
        panel.frame();
        let header = tl!("Type");
        let drawn = panel.painted(header);
        assert_eq!(drawn.len(), 1, "the header is drawn: {:?}", panel.texts());
        assert!(!panel.elided(header), "the header shows its whole word at {:?}", drawn[0]);
        panel.click_at(drawn[0].center());
        panel.frame();
        panel.frame();
        assert_eq!(panel.app().session.doc().unwrap().variables_sort.by, VariableSortKey::Type, "the click sorts by type");
        assert!(!panel.elided(header), "the sorted header shows its whole word beside its sort mark");
    }

    /// In a group shorter than its content, the body scrolls above the pinned footer: what the body draws shows only
    /// above the footer's first row, and the wheel brings the Data Sets heading into view there.
    /// Rendering the tall and short panels and driving wheel input requires several frames.
    #[test]
    fn a_short_panel_scrolls_its_body_above_the_footer() {
        use crate::tests::panel_harness::Panel;
        let mut panel = Panel::new(app_with_data(), show);
        let heading = tl!("Data Sets");
        let whole = |panel: &Panel| {
            panel.painted(heading).into_iter().zip(panel.painted_clips(heading)).any(|(rect, clip)| clip.expand(0.5).contains_rect(rect))
        };
        assert!(whole(&panel), "a tall panel shows the heading without scrolling");
        panel.room(egui::vec2(300.0, 100.0));
        panel.frame();
        panel.frame();
        let footer_top = panel.rect(tl!("Make Text Dynamic")).top();
        // The part of each run of the heading its clip lets through, and whether all of it is above the footer.
        let seen = |panel: &Panel| -> Vec<egui::Rect> {
            panel.painted(heading).into_iter().zip(panel.painted_clips(heading)).map(|(rect, clip)| rect.intersect(clip)).collect()
        };
        let clear = |shown: &[egui::Rect]| shown.iter().all(|r| !r.is_positive() || r.bottom() <= footer_top + 0.5);
        let before = seen(&panel);
        assert!(clear(&before), "the heading shows past the footer's top at {footer_top}: {before:?}");
        assert!(!whole(&panel), "the short body needs scrolling to show the whole heading");
        let body = egui::pos2(150.0, (footer_top / 2.0).max(1.0));
        for _ in 0..20 {
            if whole(&panel) {
                break;
            }
            panel.scroll_at(body, -10.0);
        }
        let after = seen(&panel);
        assert!(whole(&panel), "the wheel brings the whole heading into view: {after:?} with {:?}", panel.texts());
        assert!(clear(&after), "the scrolled heading shows above the footer's top at {footer_top}: {after:?}");
        assert!((panel.rect(tl!("Make Text Dynamic")).top() - footer_top).abs() < 0.5, "scrolling the body keeps the footer pinned");
    }
}
