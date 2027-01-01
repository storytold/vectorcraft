//! Object › Graph › Data…: the Graph Data window, a worksheet of the graph's data.
//!
//! The first row holds the series labels (the legend), the first column the category labels, the
//! top-left cell stays blank; the other cells are values (a blank cell has none). A cell is picked
//! with a click and edited in the entry box above the sheet: Enter writes the text into the cell and
//! moves down, Tab off the box moves right, Shift with either the other way, and the arrow keys move
//! between the sheet's cells. Pasting tab- or line-separated text into the sheet fills the cells from
//! the picked one. Import Data reads a text file separated by tabs, semicolons or commas, Transpose row/column swaps rows and
//! columns, Switch x/y swaps a scatter graph's y and x columns, Cell Style sets the number of
//! decimals the sheet shows and the width of every column, dragging a column's right edge sets that
//! column's width (in whole digits, 0 to 20, as Cell Style), and Revert reads the graph's data
//! again. Apply (`graph.setData` with its series, categories and rows) redraws the graph and leaves
//! the window open. When the graph's data changes in the document, the first Apply reports the change and keeps
//! the sheet. The next Apply replaces the data if the graph has not changed again. Revert loads the graph's data
//! into the sheet and clears the refusal. A failed Apply shows the command error in the window and keeps the sheet.
//!
//! Fields (`ui.inspect`, `ui.dialog.set`): `grid` (rows of cell texts), `sel` ([row, column]),
//! `entry` (the picked cell's text being edited), `decimals` (null: as typed), `width` (digits) and
//! `widths` (a column's own width in digits by its index, null or missing: `width`; setting `width`
//! empties it).

use std::collections::BTreeMap;
use std::sync::Arc;

use craft::behavior::{CancelReason, EditEvent, NumberCodec};
use craft::host::{PickRequest, Picked};
use craft::table::ui::{
    CellAt, CellDirection, CellEdit, CellGrid, CellSelection, CellSpace, ColumnEdges, GridEdit, GridModel, GridState, LineIndex, Positions,
};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, PaintUi, Politeness, Props as _, Show as _, ShowContainer as _, WrapWidth};
use craft::ui::dialog::{
    DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id, serde_fields, set_serde_field,
};
use craft::ui::display::Text;
use craft::ui::layout_components::Row;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::FormDialog;
use craft::ui::primitives::TextRun;
use craft::ui::runtime::env::{Env, Label, Units};
use craft::ui::runtime::focus::Initial;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, TextField};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{MAX_GRAPH_CATEGORIES, MAX_GRAPH_SERIES, Node, NodeId};

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

/// The dialog kind of Graph Data, the key of its dialog on the host.
pub const KIND: &str = "graphData";
const WRONG_DOCUMENT: &str = "Graph Data belongs to the document that opened this sheet.";
const REVERTED_DOCUMENT: &str = "Reopen Graph Data after reverting the drawing.";
const CHANGED_DATA: &str = tl_later!("The graph's data changed in the document. Click Revert to read it again, or Apply to replace it.");

/// The sheet's size: a row of labels over a graph's categories, a column of labels before its
/// series; the least rows it shows.
const MAX_ROWS: usize = MAX_GRAPH_CATEGORIES + 1;
const MAX_COLS: usize = MAX_GRAPH_SERIES + 1;
const MIN_ROWS: usize = 8;
/// The largest file Import Data reads, 1 MB (1,048,576 bytes), the same as Import Data Sets'.
const MAX_IMPORT_BYTES: usize = vectorcraft_engine::cmd::MAX_GRAPH_DATA_FILE;
/// The Cell Style limits (Adjust column width and decimal digits), and what they start at.
const MAX_DECIMALS: u64 = 10;
const MAX_WIDTH: u64 = 20;
const DEFAULT_DECIMALS: u64 = 2;
const DEFAULT_WIDTH: u64 = 7;
/// A cell's height on the sheet.
const ROW_H: f32 = 19.0;
/// A digit's width on the sheet at 100% zoom.
const DIGIT_W: f32 = 7.0;
/// The room between a cell's text and each side of its column at 100% zoom.
const CELL_PAD: f32 = 5.0;

/// Open Graph Data for the selected graph.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    // The query fails without a graph selected, with the engine's own message.
    let v = app.session.execute("graph.setData", &json!({})).map_err(|e| e.to_string())?;
    let st = app.session.active().ok_or("no document open")?;
    let graph = st.selection.objects.iter().find_map(|id| graph_of(&st.doc, *id));
    let source = graph.and_then(|id| st.doc.node_arc(id)).cloned();
    let dialog = GraphDataDialog::new(&v, st.uid, st.reverts, graph.map(|id| id.0), source, can_import(app));
    let dialogs = app.dialogs().ok_or("no window to show the dialog in")?;
    dialogs.with(|host| host.open(dialog));
    Ok(Value::Null)
}

/// The graph `id` belongs to (itself, or the graph its parts are in).
fn graph_of(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> Option<vectorcraft_doc::NodeId> {
    let mut cur = Some(id);
    while let Some(c) = cur {
        if doc.node(c).is_some_and(|n| n.extras().graph.is_some()) {
            return Some(c);
        }
        cur = doc.parent_of(c);
    }
    None
}

// ---------- the worksheet ----------

type Grid = Vec<Vec<String>>;

/// The values the window edits: the cells and Cell Style. What `FormDialog` binds and what Apply sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sheet {
    /// The cells by row; a row or cell past them is blank.
    grid: Grid,
    /// The decimals a number cell shows; `None` shows the text as typed.
    decimals: Option<u64>,
    /// Cell Style's Column Width in digits.
    width: u64,
    /// A column's own width in digits by its index; `None` takes `width`.
    widths: Vec<Option<u64>>,
}

impl Default for Sheet {
    fn default() -> Self {
        Sheet { grid: Grid::new(), decimals: None, width: DEFAULT_WIDTH, widths: Vec::new() }
    }
}

/// A button's work that needs the app, done by [`pump`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Import Data…: ask for a file.
    Import,
    /// Revert: read the graph's data again.
    Revert,
}

/// The entry box: the text of the cell `at`, which it writes into the sheet when the cell is left.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    text: String,
    at: (usize, usize),
}

/// The row and column lines the grid lays out, rebuilt only when the rows shown or the column widths change.
struct Lines {
    key: Option<(usize, u64, Vec<Option<u64>>)>,
    rows: LineIndex,
    columns: LineIndex,
    /// The own width of the column whose edge a drag holds, as it was when the drag began.
    resize_from: Option<Option<u64>>,
    /// Cell Style's Column Width and the columns' own widths, as they were when typing a Column Width began.
    width_from: Option<(u64, Vec<Option<u64>>)>,
}

impl Lines {
    fn new() -> Self {
        Lines {
            key: None,
            rows: LineIndex::uniform(ROW_H, 0),
            columns: LineIndex::uniform(digits_px(DEFAULT_WIDTH), MAX_COLS as u32),
            resize_from: None,
            width_from: None,
        }
    }

    /// Lays out `rows` rows and every column of `sheet` at its width.
    fn sync(&mut self, rows: usize, sheet: &Sheet) {
        if self.key.as_ref().is_some_and(|(r, w, ws)| *r == rows && *w == sheet.width && *ws == sheet.widths) {
            return;
        }
        let own: BTreeMap<u32, f32> = sheet.widths.iter().enumerate().filter_map(|(c, w)| Some((u32::try_from(c).ok()?, digits_px((*w)?)))).collect();
        self.rows = LineIndex::uniform(ROW_H, u32::try_from(rows).unwrap_or(u32::MAX));
        self.columns = LineIndex::new(&own, digits_px(width(sheet)), MAX_COLS as u32);
        self.key = Some((rows, sheet.width, sheet.widths.clone()));
    }
}

/// The sheet as the grid reads it.
struct SheetModel<'a> {
    sheet: &'a Sheet,
    rows: &'a LineIndex,
    columns: &'a LineIndex,
}

impl GridModel for SheetModel<'_> {
    fn rows(&self) -> &LineIndex {
        self.rows
    }

    fn columns(&self) -> &LineIndex {
        self.columns
    }

    fn selectable(&self, cell: CellAt<u32>) -> bool {
        selectable(cell)
    }

    fn last_used(&self) -> CellAt<u32> {
        let column = self.sheet.grid.iter().filter_map(|r| r.iter().rposition(|c| !c.trim().is_empty())).max().unwrap_or(0);
        CellAt::new(data_rows(self.sheet) as u32, column as u32)
    }

    fn paint_cell(&self, ui: &mut PaintUi<'_>, rect: egui::Rect, cell: CellAt<u32>, zoom: f32) {
        let text = shown(&self.cell_text(cell), self.sheet.decimals);
        // A column too narrow for the full padding keeps room for one digit.
        let pad = (CELL_PAD * zoom).min((rect.width() - DIGIT_W * zoom) / 2.0).max(0.0);
        ui.draw().text(rect.shrink2(egui::vec2(pad, 0.0)), &TextRun::new(text).role(TypeRole::Mono).size_scale(zoom).elide());
    }

    fn cell_text(&self, cell: CellAt<u32>) -> String {
        cell_of(&self.sheet.grid, cell.row as usize, cell.column as usize)
    }
}

/// The top-left cell stays blank: no pick lands on it.
fn selectable(cell: CellAt<u32>) -> bool {
    (cell.row, cell.column) != (0, 0)
}

/// Runs `f` with the rules the picked cell moves by: the sheet's full size, whatever it shows.
fn with_space<R>(f: impl FnOnce(&CellSpace<'_, u32>) -> R) -> R {
    let rows = Positions::new(MAX_ROWS as u32);
    f(&CellSpace::new(&rows, MAX_COLS as u32).selectable(&selectable))
}

/// The cells' text of a grid, or an empty text past it.
fn cell_of(grid: &[Vec<String>], r: usize, c: usize) -> String {
    grid.get(r).and_then(|row| row.get(c)).cloned().unwrap_or_default()
}

/// The picked cell of the sheet view ([row, column]).
fn active(state: &GridState) -> (usize, usize) {
    state.selection.active().map_or((0, 1), |c| (c.row as usize, c.column as usize))
}

/// Picks cell `to`; `false` when the sheet has no such cell or it is the blank one.
fn select(state: &mut GridState, to: (usize, usize)) -> bool {
    let (Ok(row), Ok(column)) = (u32::try_from(to.0), u32::try_from(to.1)) else { return false };
    with_space(|space| state.selection.select(CellAt::new(row, column), space))
}

/// The sheet's cells from the `graph.setData` query: the series in the first row, each category's
/// label then values below (the label column is there, blank, when the graph has no labels). A label
/// past the last row of values has a row too, since Apply sends only the labels in the sheet.
pub(crate) fn grid_from_data(v: &Value) -> Grid {
    let strings = |k: &str| -> Vec<String> {
        v[k].as_array().map(|a| a.iter().map(|s| s.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default()
    };
    let (series, categories) = (strings("series"), strings("categories"));
    let rows: Vec<Vec<Value>> =
        v["rows"].as_array().map(|a| a.iter().map(|r| r.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default();
    let mut grid: Grid = vec![std::iter::once(String::new()).chain(series).collect()];
    for c in 0..rows.len().max(categories.len().min(MAX_GRAPH_CATEGORIES)) {
        let label = categories.get(c).cloned().unwrap_or_default();
        let values = rows.get(c).into_iter().flatten().map(|x| x.as_f64().map(|f| f.to_string()).unwrap_or_default());
        grid.push(std::iter::once(label).chain(values).collect());
    }
    grid
}

/// The sheet as `graph.setData` takes it ([`vectorcraft_engine::cmd::graph_data_from_grid`]),
/// which Import Data Sets' `%` columns also use.
pub(crate) fn data_from_grid(grid: &Grid) -> Value {
    vectorcraft_engine::cmd::graph_data_from_grid(grid)
}

/// Text from a file as cells ([`vectorcraft_engine::cmd::graph_grid_from_text`]).
pub(crate) fn grid_from_text(text: &str) -> Grid {
    vectorcraft_engine::cmd::graph_grid_from_text(text)
}

/// A text file's bytes as text ([`vectorcraft_engine::cmd::graph_data_text`]).
pub(crate) fn decode(bytes: &[u8]) -> String {
    vectorcraft_engine::cmd::graph_data_text(bytes)
}

/// A cell's text ([`vectorcraft_engine::cmd::graph_cell_text`]).
fn clean(s: &str) -> String {
    vectorcraft_engine::cmd::graph_cell_text(s)
}

/// Set cell `(r, c)` of the sheet, growing it as needed (within the sheet's size).
fn set_cell_at(sheet: &mut Sheet, r: usize, c: usize, text: &str) {
    if r >= MAX_ROWS || c >= MAX_COLS {
        return;
    }
    if sheet.grid.len() <= r {
        sheet.grid.resize(r + 1, Vec::new());
    }
    let Some(row) = sheet.grid.get_mut(r) else { return };
    if row.len() <= c {
        row.resize(c + 1, String::new());
    }
    if let Some(cell) = row.get_mut(c) {
        *cell = clean(text);
    }
}

/// Transpose row/column: the sheet's rows become its columns.
pub(crate) fn transpose(grid: &Grid) -> Grid {
    let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
    (0..cols).map(|c| grid.iter().map(|r| r.get(c).cloned().unwrap_or_default()).collect()).collect()
}

/// Switch x/y: each scatter series' y and x columns (1 and 2, 3 and 4…) trade places, labels too; a
/// last y column without its x stays where it is.
pub(crate) fn switch_xy(grid: &Grid) -> Grid {
    // Every row as wide as the widest, so a label row shorter than the data swaps with it.
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    grid.iter()
        .map(|r| {
            let mut r = r.clone();
            r.resize(width, String::new());
            let mut c = 1;
            while c + 1 < r.len() {
                r.swap(c, c + 1);
                c += 2;
            }
            r
        })
        .collect()
}

/// How many rows of the sheet hold data (below the labels' row).
fn data_rows(sheet: &Sheet) -> usize {
    sheet.grid.iter().rposition(|r| r.iter().any(|c| !c.trim().is_empty())).unwrap_or(0)
}

/// How many rows the sheet draws: the data, a spare row, the picked cell's, and at least MIN_ROWS.
fn extent(sheet: &Sheet, sel: (usize, usize)) -> usize {
    (sheet.grid.len() + 1).max(MIN_ROWS).max(sel.0 + 2).min(MAX_ROWS)
}

/// A cell as the sheet shows it: a number with `decimals` places when Cell Style sets them, else as
/// typed (the number Apply sends is as typed either way).
pub(crate) fn shown(text: &str, decimals: Option<u64>) -> String {
    match (decimals, text.trim().parse::<f64>()) {
        (Some(d), Ok(v)) if v.is_finite() && !text.trim().starts_with('"') => format!("{v:.*}", d.min(MAX_DECIMALS) as usize),
        _ => text.to_string(),
    }
}

/// The sheet's cells replaced by `g`.
fn replace_grid(sheet: &mut Sheet, g: Grid) {
    sheet.grid = g;
}

/// Paste: text with tabs or line breaks fills the cells from the cell `at`
/// ([`vectorcraft_engine::cmd::graph_block_from_text`]).
fn paste_block(sheet: &mut Sheet, at: (usize, usize), text: &str) {
    for (r, row) in vectorcraft_engine::cmd::graph_block_from_text(text, at).into_iter().enumerate() {
        for (c, t) in row.into_iter().enumerate() {
            set_cell_at(sheet, at.0 + r, at.1 + c, &t);
        }
    }
}

/// Keeps what a field set on the sheet may hold within the sheet's size.
fn limit(sheet: &mut Sheet) {
    sheet.grid.truncate(MAX_ROWS);
    for row in &mut sheet.grid {
        row.truncate(MAX_COLS);
    }
    sheet.widths.truncate(MAX_COLS);
    sheet.width = sheet.width.min(MAX_WIDTH);
    sheet.decimals = sheet.decimals.map(|d| d.min(MAX_DECIMALS));
}

/// The entry box's text into its cell.
fn commit_text(sheet: &mut Sheet, entry: &Entry) {
    if cell_of(&sheet.grid, entry.at.0, entry.at.1) != entry.text {
        set_cell_at(sheet, entry.at.0, entry.at.1, &entry.text);
    }
}

/// The entry box shows the picked cell's text.
fn load(sheet: &Sheet, state: &GridState, entry: &mut Entry) {
    entry.at = active(state);
    entry.text = cell_of(&sheet.grid, entry.at.0, entry.at.1);
}

/// The picked cell moved since the entry box loaded: the box's text goes into the cell it left and
/// the box loads the new one.
fn follow(sheet: &mut Sheet, state: &GridState, entry: &mut Entry) {
    if active(state) != entry.at {
        commit_text(sheet, entry);
        load(sheet, state, entry);
    }
}

/// Enter, Tab or Shift with either in the entry box: its text into the picked cell, then the pick moves
/// one cell toward `step` (it stays at the sheet's edge and off the blank cell) and the box loads that cell.
fn commit_entry(sheet: &mut Sheet, state: &mut GridState, entry: &mut Entry, step: CellDirection) {
    commit_text(sheet, entry);
    with_space(|space| state.selection.step(step, space));
    load(sheet, state, entry);
}

/// Apply: the sheet's data to the graph.
fn apply(app: &mut VectorcraftApp, sheet: &Sheet, graph: Option<u64>) -> Result<Value, String> {
    // The graph the sheet opened on (else the selected one).
    let mut p = data_from_grid(&sheet.grid);
    p["id"] = json!(graph);
    app.run("graph.setData", p)
}

/// The graph's data, as the `graph.setData` query gives them.
fn graph_data(app: &mut VectorcraftApp, graph: Option<u64>) -> Result<Value, String> {
    app.session.execute("graph.setData", &json!({ "id": graph })).map_err(|e| e.to_string())
}

/// Shares the node of the graph the sheet opened on.
fn graph_node(app: &VectorcraftApp, graph: Option<u64>) -> Option<Arc<Node>> {
    app.session.active()?.doc.node_arc(NodeId(graph?)).cloned()
}

/// Compares the data of the two graph nodes. A missing graph leaves Apply to report the command's error.
fn data_changed(source: Option<&Arc<Node>>, current: Option<&Arc<Node>>) -> bool {
    let (Some(source), Some(current)) = (source, current) else { return false };
    !Arc::ptr_eq(source, current)
        && source.extras().graph.as_deref().zip(current.extras().graph.as_deref()).is_some_and(|(source, current)| !source.has_same_data(current))
}

/// Applies the filed sheet and reports any refusal or command error to the window.
fn answer_apply(app: &mut VectorcraftApp, sheet: &Sheet, graph: Option<u64>, refusal: Option<&'static str>) {
    let Some(dialogs) = app.dialogs() else { return };
    let (answer, source) = if let Some(reason) = refusal {
        (Err(Label::from(reason)), None)
    } else {
        let current = graph_node(app, graph);
        let changed = dialogs.with(|host| host.get::<GraphDataDialog>().is_some_and(|dialog| data_changed(dialog.source.as_ref(), current.as_ref())));
        if changed {
            (Err(Label::from(tl!(CHANGED_DATA))), current)
        } else {
            match apply(app, sheet, graph) {
                Ok(_) => (Ok(()), graph_node(app, graph)),
                Err(e) => (Err(Label::from(e)), None),
            }
        }
    };
    dialogs.with(|host| host.get_mut::<GraphDataDialog>().map(|dialog| dialog.applied(answer, source)));
}

/// Browser picks carry their contents; native picks need a path reader.
fn can_import(app: &VectorcraftApp) -> bool {
    file_asks::can(app, craft::host::PickKind::Open)
        && (app.files_host().files().browser_saves() || app.services.read_head.is_some() || app.services.read.is_some())
}

/// Import Data's answer: a tab-separated text file's rows into the sheet that asked for it.
fn import(app: &mut VectorcraftApp, owner: &Arc<()>, picked: Picked) -> Result<Value, String> {
    let Some(dialogs) = app.dialogs() else { return Ok(Value::Null) };
    if !dialogs.with(|host| host.get::<GraphDataDialog>().is_some_and(|d| Arc::ptr_eq(&d.import_owner, owner))) {
        return Ok(Value::Null);
    }
    let bytes = match picked {
        Picked::Paths(paths) => {
            let Some(path) = paths.first().map(|p| p.to_string_lossy().into_owned()) else { return Ok(Value::Null) };
            // One byte past the limit tells a larger file apart without reading all of it.
            match (&app.services.read_head, &app.services.read) {
                (Some(read_head), _) => read_head(&path, MAX_IMPORT_BYTES + 1)?,
                (None, Some(read)) => read(&path)?,
                // The button is off where files can't be read.
                (None, None) => return Ok(Value::Null),
            }
        }
        // The web build answers with the file's bytes.
        Picked::Contents(files) => match files.into_iter().next() {
            Some((_, bytes)) => bytes,
            None => return Ok(Value::Null),
        },
        // Cancelled, or no picker could be shown: nothing to say.
        _ => return Ok(Value::Null),
    };
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err("the file is larger than 1 MB".into());
    }
    let grid = grid_from_text(&decode(&bytes));
    dialogs.with(|host| host.get_mut::<GraphDataDialog>().filter(|d| Arc::ptr_eq(&d.import_owner, owner)).map(|d| d.replace(grid)));
    Ok(Value::Null)
}

/// Makes Apply ready again once the graph has the sheet's data. Called after the accepted Apply is reported to the
/// `ui.dialog.confirm` that gave it, so the next request reaches the window.
pub(crate) fn end_apply(app: &VectorcraftApp) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.get_mut::<GraphDataDialog>().map(|dialog| dialog.held.finish()));
    }
}

/// What the window asked of the app since the last [`pump`].
struct Asks {
    document: u64,
    reverts: u64,
    graph: Option<u64>,
    import_owner: Arc<()>,
    apply: Option<Sheet>,
    actions: Vec<Action>,
}

/// Runs once per frame after the shell: answers what the open Graph Data window asked (Apply, Import,
/// Revert) and tells it whether Import can ask for a file.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let can = can_import(app);
    let active = app.session.active().map(|doc| (doc.uid, doc.reverts));
    let asked = dialogs.with(|host| {
        host.get_mut::<GraphDataDialog>().map(|d| {
            d.can_import = can;
            if active == Some((d.document, d.reverts)) {
                d.clear_drawing_refusal();
            }
            d.take_asks()
        })
    });
    let Some(Asks { document, reverts, graph, import_owner, apply: filed, actions }) = asked else { return };
    let refusal = match active {
        Some((uid, current_reverts)) if uid == document => (current_reverts != reverts).then_some(tl!(REVERTED_DOCUMENT)),
        _ => Some(tl!(WRONG_DOCUMENT)),
    };
    if let Some(sheet) = filed {
        answer_apply(app, &sheet, graph, refusal);
    }
    for action in actions {
        match action {
            Action::Import => {
                let request = PickRequest::open("document").filter("Text", &["txt", "tsv", "csv"]);
                let owner = import_owner.clone();
                let current = import_owner.clone();
                file_asks::ask_while(
                    app,
                    request,
                    Owner::Document,
                    move |app| {
                        app.dialogs().is_some_and(|dialogs| {
                            dialogs.with(|host| host.get::<GraphDataDialog>().is_some_and(|d| Arc::ptr_eq(&d.import_owner, &current)))
                        })
                    },
                    move |app, picked| import(app, &owner, picked),
                );
            }
            Action::Revert => {
                if let Some(reason) = refusal {
                    app.status(reason.to_owned());
                } else {
                    match graph_data(app, graph) {
                        Ok(data) => {
                            let source = graph_node(app, graph);
                            dialogs.with(|host| host.get_mut::<GraphDataDialog>().map(|d| d.reread(&data, source)));
                        }
                        Err(e) => app.status(e),
                    }
                }
            }
        }
    }
}

// ---------- Cell Style ----------

/// Cell Style's Column Width in digits.
fn width(sheet: &Sheet) -> u64 {
    sheet.width.min(MAX_WIDTH)
}

/// A column's width in digits: its own when its edge was dragged, else Cell Style's.
fn col_digits(sheet: &Sheet, c: usize) -> u64 {
    sheet.widths.get(c).copied().flatten().unwrap_or_else(|| width(sheet)).min(MAX_WIDTH)
}

/// Cell Style's Column Width: every column `n` digits wide, the ones given their own width too.
fn set_width(sheet: &mut Sheet, n: u64) {
    sheet.width = n.min(MAX_WIDTH);
    sheet.widths.clear();
}

/// Set column `c`'s own width in digits (at most MAX_WIDTH).
fn set_col_digits(sheet: &mut Sheet, c: usize, n: u64) {
    if c >= MAX_COLS {
        return;
    }
    if sheet.widths.len() <= c {
        sheet.widths.resize(c + 1, None);
    }
    if let Some(w) = sheet.widths.get_mut(c) {
        *w = Some(n.min(MAX_WIDTH));
    }
}

/// A column `n` digits wide, in points on the sheet.
fn digits_px(n: u64) -> f32 {
    (n.min(MAX_WIDTH) as f32 * DIGIT_W + 2.0 * CELL_PAD).max(12.0)
}

/// The width in digits nearest to `px` points, within Cell Style's 0 to MAX_WIDTH.
fn px_digits(px: f32) -> u64 {
    if px.is_finite() { ((px - 2.0 * CELL_PAD) / DIGIT_W).round().clamp(0.0, MAX_WIDTH as f32) as u64 } else { 0 }
}

/// A column's edge dragged: the width the drag gives it in whole digits, on every update and at the commit; a
/// cancel gives back the width it began with (`began`, kept at the begin). A drag that stays where it began changes
/// nothing.
fn handle_edit(sheet: &mut Sheet, began: &mut Option<Option<u64>>, column: u32, width: &EditEvent<f32>) {
    let c = column as usize;
    match width {
        EditEvent::Begin { .. } => *began = Some(sheet.widths.get(c).copied().flatten()),
        // The grid's cancel carries no starting width: the one kept at the begin goes back.
        EditEvent::Cancel { .. } => {
            if let (Some(own), Some(w)) = (began.take(), sheet.widths.get_mut(c)) {
                *w = own;
            }
            return;
        }
        _ => {}
    }
    let Some(px) = width.landed() else { return };
    let n = px_digits(*px);
    if n != col_digits(sheet, c) {
        set_col_digits(sheet, c, n);
    }
}

// ---------- the window ----------

/// What the body edits besides the sheet.
struct Pane<'a> {
    state: &'a mut GridState,
    entry: &'a mut Entry,
    lines: &'a mut Lines,
    actions: &'a mut Vec<Action>,
    scatter: bool,
    can_import: bool,
}

/// A whole number field of `units` named `label`, from 0 to `max`.
fn whole(units: &Units, label: impl Into<Label>, value: u64, max: u64) -> NumberField<'static> {
    NumberField::new(label, Bind::given(Some(value as f64))).codec(NumberCodec::new(units.reader(None), 0)).step(1.0).range(0.0..=max as f64)
}

/// The whole number a field reported, within 0 to `max`.
fn digits(typed: Option<f64>, max: u64) -> Option<u64> {
    typed.filter(|n| n.is_finite()).map(|n| n.round().clamp(0.0, max as f64) as u64)
}

/// The Column Width caption and its field, which sets the width of every column.
fn column_width(ui: &mut egui::Ui, units: &Units, values: &mut Sheet, lines: &mut Lines) {
    Text::new(tl!("Column Width:")).show(ui);
    let field = whole(units, tl!("Column Width"), width(values), MAX_WIDTH).show(ui);
    let events = &field.edit.events;
    if events.began() {
        lines.width_from = Some((values.width, values.widths.clone()));
    }
    if let Some(reason) = events.cancel_reason() {
        // A user rollback restores Cell Style's width and the columns' own widths; other cancels keep the host's values.
        if let Some((shown, own)) = lines.width_from.take().filter(|_| matches!(reason, CancelReason::Escape | CancelReason::Blur)) {
            values.width = shown;
            values.widths = own;
        }
    } else {
        // A value entered with Enter sets every column, also when it is the width shown. Leaving the
        // field without a new value keeps the columns' own widths.
        let typed = digits(events.value().copied().flatten(), MAX_WIDTH);
        if typed.is_some() || field.edit.submitted {
            set_width(values, typed.unwrap_or_else(|| width(values)));
        }
        if events.ended().is_some() {
            lines.width_from = None;
        }
    }
}

/// Draws the entry box with the sheet's buttons, Cell Style and the sheet itself. The controls above the sheet take more
/// lines in a window too narrow for them.
fn body(ui: &mut egui::Ui, values: &mut Sheet, pane: &mut Pane<'_>) -> bool {
    let Pane { state, entry, lines, actions, scatter, can_import } = pane;
    let units = Env::of(ui).units();
    Row::new().wrap(true).wrap_width(WrapWidth::Room).show(ui, |ui, _| {
        let edit = TextField::new(tl!("Cell Value"), Bind::bound(&mut entry.text)).submits().show(ui);
        if edit.submitted {
            let step = if edit.submit_mods.shift { CellDirection::Up } else { CellDirection::Down };
            commit_entry(values, state, entry, step);
        } else if let Some(forward) = edit.left_by_tab {
            commit_entry(values, state, entry, if forward { CellDirection::Right } else { CellDirection::Left });
        }
        if Button::new(tl!("Import Data…")).enabled(*can_import).show(ui).clicked() {
            actions.push(Action::Import);
        }
        // Transposed, the categories become series: at most as many as a graph has.
        if Button::new(tl!("Transpose")).enabled(data_rows(values) <= MAX_GRAPH_SERIES).show(ui).clicked() {
            commit_text(values, entry);
            replace_grid(values, transpose(&values.grid));
            load(values, state, entry);
        }
        if Button::new(tl!("Switch x/y")).enabled(*scatter).show(ui).clicked() {
            commit_text(values, entry);
            replace_grid(values, switch_xy(&values.grid));
            load(values, state, entry);
        }
        if Button::new(tl!("Revert")).show(ui).clicked() {
            actions.push(Action::Revert);
        }
    });
    // Cell Style: decimals shown and the columns' width in digits.
    Row::new().wrap(true).wrap_width(WrapWidth::Room).show(ui, |ui, _| {
        // Each caption and its field go to the next line together.
        Row::new().show(ui, |ui, _| {
            let on = Checkbox::new(Bind::given(values.decimals.is_some())).label(tl!("Number of Decimals:")).show(ui).value().copied();
            if let Some(on) = on {
                values.decimals = on.then_some(DEFAULT_DECIMALS);
            }
            let field = whole(&units, tl!("Number of Decimals"), values.decimals.unwrap_or(DEFAULT_DECIMALS), MAX_DECIMALS)
                .enabled(values.decimals.is_some())
                .show(ui);
            if let Some(n) = digits(field.edit.events.landed().copied().flatten(), MAX_DECIMALS) {
                values.decimals = Some(n);
            }
        });
        Row::new().show(ui, |ui, _| column_width(ui, &units, values, lines));
    });
    lines.sync(extent(values, active(state)), values);
    let model = SheetModel { sheet: values, rows: &lines.rows, columns: &lines.columns };
    let out = CellGrid::new(tl!("Graph Data"), &model, state).headings(false).column_edges(ColumnEdges::Cells).default_stop().show_sheet(ui);
    if let Some(CellEdit { cell, text, .. }) = out.committed {
        let (r, c) = (cell.row as usize, cell.column as usize);
        set_cell_at(values, r, c, &text);
        if entry.at == (r, c) {
            entry.text = cell_of(&values.grid, r, c);
        }
    }
    for edit in out.edits {
        match edit {
            GridEdit::Paste(text) => {
                paste_block(values, active(state), &text);
                load(values, state, entry);
            }
            GridEdit::ResizeColumn { column, width, .. } => handle_edit(values, &mut lines.resize_from, column, &width),
            _ => {}
        }
    }
    // The box mirrors the cell being edited in place, else follows the picked cell.
    match out.draft {
        Some(draft) => entry.text = draft,
        None => follow(values, state, entry),
    }
    true
}

/// The Graph Data window: a [`StackDialog`] on the window's host, over the sheet it edits. Apply files the
/// sheet for [`pump`], which sends it to the graph and keeps the window open.
pub(crate) struct GraphDataDialog {
    id: DialogId,
    /// Identifies this opening even when another Graph Data dialog reuses `id`.
    import_owner: Arc<()>,
    sheet: Sheet,
    state: GridState,
    entry: Entry,
    document: u64,
    reverts: u64,
    /// The graph the sheet opened on.
    graph: Option<u64>,
    /// The graph node last read, updated by Apply or seen at a data change refusal.
    source: Option<Arc<Node>>,
    scatter: bool,
    can_import: bool,
    lines: Lines,
    actions: Vec<Action>,
    /// Apply's sheet, until the pump has sent it.
    held: HeldAnswer<Sheet>,
}

impl GraphDataDialog {
    /// Opens the sheet with the graph's data and enables Switch x/y for a scatter graph.
    fn new(data: &Value, document: u64, reverts: u64, graph: Option<u64>, source: Option<Arc<Node>>, can_import: bool) -> Self {
        let sheet = Sheet { grid: grid_from_data(data), ..Sheet::default() };
        let scatter = source.as_ref().and_then(|node| node.extras().graph.as_deref()).is_some_and(|g| g.kind == vectorcraft_doc::GraphKind::Scatter);
        let state = GridState::new(CellSelection::cell(CellAt::new(0, 1)), 1.0);
        let mut entry = Entry { text: String::new(), at: (0, 1) };
        load(&sheet, &state, &mut entry);
        GraphDataDialog {
            id: dialog_id(KIND),
            import_owner: Arc::new(()),
            sheet,
            state,
            entry,
            document,
            reverts,
            graph,
            source,
            scatter,
            can_import,
            lines: Lines::new(),
            actions: Vec::new(),
            held: HeldAnswer::new(),
        }
    }

    /// Everything the window asked since the last call, once.
    fn take_asks(&mut self) -> Asks {
        Asks {
            document: self.document,
            reverts: self.reverts,
            graph: self.graph,
            import_owner: self.import_owner.clone(),
            apply: self.held.take(),
            actions: std::mem::take(&mut self.actions),
        }
    }

    /// Answers Apply and keeps the sheet open. A successful Apply or a data change refusal updates the source.
    fn applied(&mut self, answer: Result<(), Label>, source: Option<Arc<Node>>) {
        if source.is_some() {
            self.source = source;
        }
        self.held.answer(answer);
    }

    /// Clears drawing refusals when the sheet's drawing is in front. Keeps data change and command refusals visible.
    fn clear_drawing_refusal(&mut self) {
        if self.held.refusal().is_some_and(|(reason, _)| reason.as_str() == tl!(WRONG_DOCUMENT) || reason.as_str() == tl!(REVERTED_DOCUMENT)) {
            self.held.clear_refusal();
        }
    }

    /// The cells replaced by `grid` (Import, Revert); the box loads the picked cell.
    fn replace(&mut self, grid: Grid) {
        replace_grid(&mut self.sheet, grid);
        load(&self.sheet, &self.state, &mut self.entry);
    }

    /// Replaces the sheet with the graph's data, updates the source and clears the refusal.
    fn reread(&mut self, data: &Value, source: Option<Arc<Node>>) {
        self.held.clear_refusal();
        self.replace(grid_from_data(data));
        self.source = source;
    }

    /// Files Apply: the box's text into its cell, then the sheet for the pump.
    fn file_apply(&mut self) {
        commit_text(&mut self.sheet, &self.entry);
        self.held.file(self.sheet.clone());
    }
}

impl StackDialog for GraphDataDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let GraphDataDialog { sheet, state, entry, scatter, can_import, lines, actions, held, .. } = self;
        let mut pane = Pane { state, entry, lines, actions, scatter: *scatter, can_import: *can_import };
        let refusal = held.refusal().map(|(reason, _)| reason.clone());
        let shown = FormDialog::new(tl!("Graph Data"), Bind::bound(&mut *sheet))
            .ok_label(tl!("Apply"))
            .ok_enabled(!held.is_waiting())
            .accept_stays_open(true)
            // The sheet owns the scroll; the controls above it stay in view.
            .collection_body(true)
            .shaped(|dialog| dialog.initial_focus(Initial::Default))
            .show(ui, |ui, _, values| {
                if let Some(reason) = refusal.clone() {
                    Notice::new(Tone::Bad, reason).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
                }
                body(ui, values, &mut pane)
            });
        // The pass reports a press only in the pass that took the input, so a second pass of the frame files nothing.
        if shown.picked == Some(0) && !held.is_waiting() {
            commit_text(sheet, pane.entry);
            held.file(sheet.clone());
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }

    /// OK as the button: Apply files the sheet for the pump and answers none, so the window stays open.
    fn confirm(&mut self, _: &egui::Context) -> Option<()> {
        if !self.held.is_waiting() {
            self.file_apply();
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields = serde_fields(&self.sheet)?;
        if let Value::Object(map) = &mut fields {
            let (r, c) = active(&self.state);
            map.insert("sel".to_owned(), json!([r, c]));
            map.insert("entry".to_owned(), json!(self.entry.text));
        }
        Some(fields)
    }

    super::batch::sets_all_or_none!(sheet, state, entry, lines.width_from);

    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let rejected = |value: &Value| FieldRefusal::Rejects(value).message(field);
        match field {
            "sel" => {
                let at = value.as_array().and_then(|a| match a.as_slice() {
                    [r, c] => Some((usize::try_from(r.as_u64()?).ok()?, usize::try_from(c.as_u64()?).ok()?)),
                    _ => None,
                });
                let at = at.ok_or_else(|| rejected(&value))?;
                if !select(&mut self.state, at) {
                    return Err(rejected(&value));
                }
                commit_text(&mut self.sheet, &self.entry);
                load(&self.sheet, &self.state, &mut self.entry);
            }
            "entry" => self.entry.text = clean(value.as_str().ok_or_else(|| rejected(&value))?),
            "width" => set_width(&mut self.sheet, value.as_u64().ok_or_else(|| rejected(&value))?),
            _ => {
                set_serde_field(&mut self.sheet, field, value)?;
                limit(&mut self.sheet);
                load(&self.sheet, &self.state, &mut self.entry);
            }
        }
        if matches!(field, "width" | "widths") {
            self.lines.width_from = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Arc;

    use craft::host::ScriptedFiles;
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;

    use super::*;

    type Harness = egui_kittest::Harness<'static, VectorcraftApp>;

    fn g(rows: &[&[&str]]) -> Grid {
        rows.iter().map(|r| r.iter().map(|c| c.to_string()).collect()).collect()
    }

    fn app_with(csv: &str, ty: &str) -> (VectorcraftApp, u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id =
            app.run("graph.create", json!({"type": ty, "x": 0, "y": 0, "width": 200, "height": 150, "csv": csv})).unwrap()["id"].as_u64().unwrap();
        (app, id)
    }

    fn data(app: &mut VectorcraftApp, id: u64) -> Value {
        app.session.execute("graph.setData", &json!({"id": id})).unwrap()
    }

    /// Reads the open window.
    fn read<R>(app: &VectorcraftApp, f: impl FnOnce(&GraphDataDialog) -> R) -> R {
        app.dialogs().expect("a window").with(|host| f(host.get::<GraphDataDialog>().expect("Graph Data is open")))
    }

    /// Edits the open window.
    fn edit<R>(app: &VectorcraftApp, f: impl FnOnce(&mut GraphDataDialog) -> R) -> R {
        app.dialogs().expect("a window").with(|host| f(host.get_mut::<GraphDataDialog>().expect("Graph Data is open")))
    }

    fn set_field(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
        let ctx = crate::testing::ui_context();
        app.dialogs().expect("a window").with(|host| host.set_json_field(&ctx, dialog_id(KIND), field, value))
    }

    /// OK through the host, then the pump and the end of the accepted OK: what Apply does in the app's pass.
    fn apply_through_host(app: &mut VectorcraftApp) {
        let ctx = crate::testing::ui_context();
        let closed = app.dialogs().expect("a window").with(|host| host.confirm::<GraphDataDialog>(&ctx));
        assert!(!closed, "Apply leaves the window open");
        pump(app, &ctx);
        app.poll_held();
    }

    fn sheet_with_matching_graphs() -> (VectorcraftApp, u64) {
        let (mut app, id) = app_with("1,2\n3,4", "column");
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let other = app.run("graph.create", json!({"type": "column", "x": 0, "y": 0, "width": 200, "height": 150, "csv": "7,8\n9,10"})).unwrap();
        assert_eq!(other["id"], id);
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        open(&mut app).unwrap();
        set_field(&app, "grid", json!([[""], ["", "5", "6"]])).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
        (app, id)
    }

    /// Graph Data on a two by two sheet, with text typed over the selected cell and not entered yet.
    fn sheet_with_typed_text() -> VectorcraftApp {
        let (mut app, id) = app_with("1,2\n3,4", "column");
        app.run("select.set", json!({"ids": [id]})).unwrap();
        open(&mut app).unwrap();
        set_field(&app, "entry", json!("typed")).unwrap();
        app
    }

    /// A refused batch keeps the typed text in the entry box and out of the cells.
    #[test]
    fn a_refused_batch_does_not_enter_the_typed_text() {
        let app = sheet_with_typed_text();
        let grid = read(&app, |d| d.sheet.grid.clone());
        crate::dialogs::batch::refused_in::<GraphDataDialog>(&app, &[("sel", json!([1, 1])), ("width", json!("wide"))]);
        assert_eq!(read(&app, |d| (d.entry.text.clone(), d.sheet.grid.clone())), ("typed".to_owned(), grid));
    }

    /// A refused selection keeps the typed text out of the cells.
    #[test]
    fn a_refused_selection_does_not_enter_the_typed_text() {
        let app = sheet_with_typed_text();
        let grid = read(&app, |d| d.sheet.grid.clone());
        assert!(set_field(&app, "sel", json!([4_294_967_296_u64, 0])).is_err());
        assert_eq!(read(&app, |d| (d.entry.text.clone(), d.sheet.grid.clone())), ("typed".to_owned(), grid));
    }

    #[test]
    fn graph_data_apply_cannot_change_the_other_drawings_graph() {
        let (mut app, id) = sheet_with_matching_graphs();
        let other = data(&mut app, id);
        let undo = app.session.active().unwrap().history.undo.len();
        apply_through_host(&mut app);
        assert_eq!(data(&mut app, id), other);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(read(&app, GraphDataDialog::held_state), Some(HeldOk::Refused(_))));

        app.run("document.activate", json!({"index": 0})).unwrap();
        apply_through_host(&mut app);
        assert_eq!(data(&mut app, id)["rows"], json!([[5.0, 6.0]]));
    }

    #[test]
    fn graph_data_revert_keeps_the_draft_in_the_other_drawing() {
        let (mut app, id) = sheet_with_matching_graphs();
        let draft = read(&app, |dialog| dialog.sheet.grid.clone());
        let revert = |app: &mut VectorcraftApp| {
            edit(app, |dialog| dialog.actions.push(Action::Revert));
            pump(app, &crate::testing::ui_context());
        };
        revert(&mut app);
        assert_eq!(read(&app, |dialog| dialog.sheet.grid.clone()), draft);

        app.run("document.activate", json!({"index": 0})).unwrap();
        let expected = grid_from_data(&data(&mut app, id));
        revert(&mut app);
        assert_eq!(read(&app, |dialog| dialog.sheet.grid.clone()), expected);
    }

    fn stale_sheet_after_file_revert(test: &str) -> (VectorcraftApp, u64, Value) {
        struct SavedFile(std::path::PathBuf);
        impl Drop for SavedFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let (mut app, id) = app_with(",Original\nQ1,1", "column");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let path = SavedFile(std::env::temp_dir().join(format!("vc-ui-graph-data-revert-{}-{test}.vectorcraft", std::process::id())));
        app.run("file.saveAs", json!({"path": path.0})).unwrap();
        assert!(path.0.is_file());
        let saved = data(&mut app, id);
        app.run("graph.setData", json!({"id": id, "series": ["Unsaved"], "categories": ["Q2"], "rows": [[3.0]]})).unwrap();
        assert_ne!(data(&mut app, id), saved);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        open(&mut app).unwrap();
        set_field(&app, "grid", json!([["", "Draft"], ["Q2", "9"]])).unwrap();
        let state = app.session.active().unwrap();
        let (uid, reverts) = (state.uid, state.reverts);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let state = app.session.active().unwrap();
        assert_eq!((state.uid, state.reverts), (uid, reverts + 1));
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(data(&mut app, id), saved, "the restored graph uses the same ID");
        (app, id, saved)
    }

    #[test]
    fn graph_data_after_file_revert_cannot_apply_the_old_draft() {
        let (mut app, id, saved) = stale_sheet_after_file_revert("apply");
        let undo = app.session.active().unwrap().history.undo.len();
        apply_through_host(&mut app);
        assert_eq!(data(&mut app, id), saved);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(read(&app, GraphDataDialog::held_state), Some(HeldOk::Refused(_))));

        app.run("select.set", json!({"ids": [id]})).unwrap();
        open(&mut app).unwrap();
        set_field(&app, "grid", json!([["", "Fresh"], ["Q3", "7"]])).unwrap();
        apply_through_host(&mut app);
        assert_eq!(data(&mut app, id)["rows"], json!([[7.0]]));
    }

    /// Applying to a deleted graph reports the command error and keeps the draft and history.
    #[test]
    fn applying_to_a_deleted_graph_keeps_the_sheet_and_refusal() {
        let (mut app, id) = app_with(",a,b\nQ1,1,2", "column");
        open(&mut app).unwrap();
        set_field(&app, "grid", json!([["", "a", "b"], ["Q1", "1", "7"]])).unwrap();
        let (draft, source) = read(&app, |dialog| (dialog.sheet.clone(), dialog.source.clone().unwrap()));
        app.run("edit.clear", json!({"ids": [id]})).unwrap();
        let history = |app: &VectorcraftApp| {
            let st = app.session.active().unwrap();
            (st.history.undo.len(), st.history.redo.len())
        };
        let before = history(&app);
        let error = app.run("graph.setData", json!({"id": id, "rows": [[1, 7]]})).unwrap_err();
        apply_through_host(&mut app);
        pump(&mut app, &crate::testing::ui_context());

        read(&app, |dialog| {
            assert_eq!(dialog.held_state(), Some(HeldOk::Refused(Label::from(error))));
            assert_eq!(dialog.sheet, draft);
            assert!(Arc::ptr_eq(dialog.source.as_ref().unwrap(), &source));
        });
        assert_eq!(history(&app), before);
    }

    /// Apply reports a change to values or a label without values once and keeps the draft. Revert reads the changed
    /// data into the sheet. Undoing an Apply counts as a change to the graph.
    #[test]
    fn apply_is_refused_once_for_data_changed_in_the_document() {
        let (mut app, id) = app_with(",a,b\nQ1,1,2", "column");
        open(&mut app).unwrap();
        let type_values = |app: &VectorcraftApp, a: &str, b: &str| set_field(app, "grid", json!([["", "a", "b"], ["Q1", a, b]])).unwrap();
        let undo_steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
        let expect_refusal = |app: &mut VectorcraftApp, change: &str| {
            let (outside, undo) = (data(app, id), undo_steps(app));
            let draft = read(app, |dialog| dialog.sheet.grid.clone());
            apply_through_host(app);
            pump(app, &crate::testing::ui_context());
            assert_eq!(read(app, GraphDataDialog::held_state), Some(HeldOk::Refused(Label::from(CHANGED_DATA))), "{change}");
            assert_eq!((data(app, id), undo_steps(app)), (outside.clone(), undo), "{change}: the document and history stay as they were");
            assert_eq!(read(app, |dialog| dialog.sheet.grid.clone()), draft, "{change}: the draft stays in the sheet");
            (outside, undo)
        };
        for b in ["5", "6"] {
            type_values(&app, "1", b);
            apply_through_host(&mut app);
            assert_eq!(read(&app, GraphDataDialog::held_state), None, "own Apply with {b}");
        }
        assert_eq!(data(&mut app, id)["rows"], json!([[1.0, 6.0]]));

        app.run("graph.setData", json!({"id": id, "rows": [[8.0, 6.0]]})).unwrap();
        type_values(&app, "1", "7");
        let (_, undo) = expect_refusal(&mut app, "outside values");
        apply_through_host(&mut app);
        assert_eq!((data(&mut app, id)["rows"].clone(), undo_steps(&app)), (json!([[1.0, 7.0]]), undo + 1));

        app.run("graph.setData", json!({"id": id, "categories": ["Q1", "Q2"]})).unwrap();
        let (outside, undo) = expect_refusal(&mut app, "outside category label without values");
        edit(&app, |dialog| dialog.actions.push(Action::Revert));
        pump(&mut app, &crate::testing::ui_context());
        assert_eq!(read(&app, |dialog| (dialog.held_state(), dialog.sheet.grid.clone())), (None, grid_from_data(&outside)));
        type_values(&app, "8", "7");
        apply_through_host(&mut app);
        let applied = data(&mut app, id);
        assert_eq!(applied["rows"], json!([[8.0, 7.0]]));

        app.run("edit.undo", json!({})).unwrap();
        assert_eq!((data(&mut app, id), undo_steps(&app)), (outside, undo));
        expect_refusal(&mut app, "undo of the window's Apply");
        apply_through_host(&mut app);
        assert_eq!((data(&mut app, id), undo_steps(&app)), (applied, undo + 1));
    }

    /// A category label past the last row of values has a row of its own in the sheet, and Apply keeps it.
    #[test]
    fn a_category_label_without_values_has_a_row_in_the_sheet() {
        let (mut app, id) = app_with(",a\nQ1,1", "column");
        app.run("graph.setData", json!({"id": id, "categories": ["Q1", "Q2"]})).unwrap();
        open(&mut app).unwrap();
        assert_eq!(read(&app, |dialog| dialog.sheet.grid.clone()), g(&[&["", "a"], &["Q1", "1"], &["Q2"]]));
        apply_through_host(&mut app);
        let applied = data(&mut app, id);
        assert_eq!((&applied["categories"], &applied["rows"]), (&json!(["Q1", "Q2"]), &json!([[1.0], [null]])));
    }

    #[test]
    fn graph_data_after_file_revert_keeps_the_old_sheet_on_worksheet_revert() {
        let (mut app, id, saved) = stale_sheet_after_file_revert("worksheet");
        let draft = read(&app, |dialog| dialog.sheet.grid.clone());
        edit(&app, |dialog| dialog.actions.push(Action::Revert));
        pump(&mut app, &crate::testing::ui_context());
        assert_eq!(read(&app, |dialog| dialog.sheet.grid.clone()), draft);
        assert_eq!(data(&mut app, id), saved);
    }

    /// The app with the window drawn each frame as the shell draws it.
    // PLAN: the shell's own frame (hub-w2) replaces `host.run` here, and runs `file_asks::poll` (files-w7) itself.
    fn harness(app: VectorcraftApp) -> Harness {
        let mut fonts = false;
        egui_kittest::Harness::builder().with_size(egui::vec2(1100.0, 900.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut fonts, true) {
                    crate::testing::install(ui.ctx());
                    return;
                }
                if let Some(dialogs) = app.dialogs() {
                    dialogs.with(|host| host.run(ui));
                }
                pump(app, ui.ctx());
                app.poll_held();
                file_asks::poll(app);
            },
            app,
        )
    }

    #[test]
    fn opening_and_applying_unchanged_keeps_the_data() {
        for (csv, ty) in [
            ("\tSales, EU\tb|c\nQ1, early\t1\t\n\"2013\"\t3\t4", "column"),
            ("1,2\n3,4", "column"),
            ("y,x\n1,10\n2,20", "scatter"),
            (",,\nQ1,1,2\n,3,4", "column"),
        ] {
            let (mut app, id) = app_with(csv, ty);
            let before = data(&mut app, id);
            open(&mut app).unwrap();
            apply_through_host(&mut app);
            assert_eq!(data(&mut app, id), before, "{csv}");
        }
    }

    #[test]
    fn the_sheet_holds_labels_in_the_first_row_and_column() {
        let (mut app, id) = app_with("1,2\n3,4", "column");
        assert_eq!(grid_from_data(&data(&mut app, id)), g(&[&[""], &["", "1", "2"], &["", "3", "4"]]));
        let p = data_from_grid(&g(&[&["", "a", "", ""], &["Q1", "1", "", ""], &["\"2013\"", "x", "2"], &[], &[""]]));
        assert_eq!(p, json!({"series": ["a"], "categories": ["Q1", "2013"], "rows": [[1.0, null], [null, 2.0]]}));
        assert_eq!(grid_from_text("\tA, B\tC\r\nx\t1\t2\n"), g(&[&["", "A, B", "C"], &["x", "1", "2"]]));
        assert_eq!(decode(b"\xEF\xBB\xBFa\tb"), "a\tb");
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a\tb".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode(&utf16), "a\tb");
        let wide = vec!["x"; 400].join("\t");
        assert_eq!(grid_from_text(&wide)[0].len(), MAX_COLS);
    }

    #[test]
    fn utf16_without_a_byte_order_mark_reads_by_its_line_breaks() {
        let text = "\tSales é\r\nQ1\t1\n";
        let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(decode(&le), text, "little-endian");
        assert_eq!(decode(&be), text, "big-endian");
        assert_eq!(grid_from_text(&decode(&le)), g(&[&["", "Sales é"], &["Q1", "1"]]));
        // One row has no line break: the side of each unit that holds the NUL byte gives the order.
        for (bytes, order) in [(b"\0Q\x001\0\t\x002".to_vec(), "big-endian"), (b"Q\x001\0\t\x002\0".to_vec(), "little-endian")] {
            assert_eq!(decode(&bytes), "Q1\t2", "one line, {order}");
        }
        // A file cut short by one byte, or with an unpaired surrogate, reads as it would after a
        // byte-order mark.
        assert_eq!(decode(&[le.as_slice(), &[0x0A]].concat()), text, "odd length");
        assert_eq!(decode(&[le.as_slice(), &[0x00, 0xD8]].concat()), format!("{text}\u{FFFD}"), "unpaired surrogate");
        // A line break in both byte orders leaves the order unknown, and UTF-8 with a stray NUL
        // byte isn't UTF-16: both read as UTF-8, as before.
        assert_eq!(decode(&[0x0A, 0, 0, 0x0A]), "\n\0\0\n");
        assert_eq!(decode(b"a,b\n1,2\0"), "a,b\n1,2\0");
    }

    #[test]
    fn a_sheet_sent_wider_and_taller_than_a_graph_is_cut_to_one() {
        // One long row and one long column: their product would be ten billion cells.
        let mut grid: Grid = vec![vec!["1".to_string(); 100_000]];
        grid.extend((0..100_000).map(|_| vec!["2".to_string()]));
        let p = data_from_grid(&grid);
        assert_eq!(p["rows"].as_array().unwrap().len(), MAX_ROWS - 1);
        assert_eq!(p["series"].as_array().unwrap().len(), MAX_COLS - 1);
    }

    /// Import Data reads a file no further than one byte past 1 MB where the host can read part of
    /// a file: a larger file is refused with the sheet left as it was, and a file at the limit is
    /// read. Where the host only reads whole files, a larger file is refused too, and so is a file
    /// the web build answers with that is over the limit.
    #[test]
    fn import_data_refuses_a_file_larger_than_its_limit() {
        let (mut app, _) = app_with(",a\nQ1,1", "column");
        open(&mut app).unwrap();
        let at_limit = [b"\tb\nQ2\t2\n".as_slice(), &vec![b' '; MAX_IMPORT_BYTES - 8]].concat();
        let files: HashMap<String, Vec<u8>> =
            [("/big.txt".to_string(), vec![b'1'; MAX_IMPORT_BYTES + 1]), ("/limit.txt".to_string(), at_limit.clone())].into();
        let files = Rc::new(files);
        app.services.read = Some(Box::new(|_: &str| Err("the whole file was read".to_string())));
        let asked = Rc::new(RefCell::new(vec![]));
        let (f, a) = (files.clone(), asked.clone());
        app.services.read_head = Some(Box::new(move |path: &str, max: usize| {
            a.borrow_mut().push(max);
            Ok(f.get(path).ok_or("no such file")?.iter().copied().take(max).collect())
        }));
        let scripted = Arc::new(ScriptedFiles::new());
        // The window's host asks for the file, as the hosts install the app's on its context.
        app.host.with_files(scripted.clone()).install(app.ui_ctx.as_ref().expect("a window"));
        app.host = Arc::new(app.host.with_files(scripted.clone()));
        let mut h = harness(app);
        h.run_steps(4);
        let import = |h: &mut Harness, picked: Picked| {
            scripted.queue(picked);
            h.get_by_label("Import Data…").click();
            h.run_steps(5);
        };
        let at = |h: &Harness, r: usize, c: usize| read(h.state(), |d| cell_of(&d.sheet.grid, r, c));
        import(&mut h, Picked::Paths(vec!["/big.txt".into()]));
        assert_eq!(at(&h, 0, 1), "a", "the sheet is left as it was");
        import(&mut h, Picked::Paths(vec!["/limit.txt".into()]));
        assert_eq!((at(&h, 0, 1), at(&h, 1, 0)), ("b".to_string(), "Q2".to_string()));
        assert_eq!(*asked.borrow(), [MAX_IMPORT_BYTES + 1; 2], "each read stops one byte past the limit");
        // A host that reads only whole files.
        let app = h.state_mut();
        app.services.read_head = None;
        let f = files.clone();
        app.services.read = Some(Box::new(move |path: &str| Ok(f.get(path).ok_or("no such file")?.clone())));
        import(&mut h, Picked::Paths(vec!["/big.txt".into()]));
        assert_eq!(at(&h, 0, 1), "b");
        // The web build answers with the bytes.
        import(&mut h, Picked::Contents(vec![("big.txt".into(), vec![b'1'; MAX_IMPORT_BYTES + 1])]));
        assert_eq!(at(&h, 0, 1), "b");
        import(&mut h, Picked::Contents(vec![("small.txt".into(), b"\tc\n".to_vec())]));
        assert_eq!(at(&h, 0, 1), "c");
    }

    #[test]
    fn browser_graph_data_import_reads_picked_bytes_without_a_path_reader() {
        let (mut app, _) = app_with(",original\nQ1,1", "column");
        app.services.read = None;
        app.services.read_head = None;
        let files = Arc::new(ScriptedFiles::held().in_browser());
        // The web shell installs its browser file service in the window's context only.
        app.host.with_files(files.clone()).install(app.ui_ctx.as_ref().unwrap());
        open(&mut app).unwrap();
        let mut h = harness(app);
        h.run_steps(4);
        h.get_by_label("Import Data…").click();
        h.run_steps(3);
        assert_eq!(files.open(), 1, "the browser can open the Import Data picker");
        files.answer(Picked::Contents(vec![("data.txt".into(), b"\timported\nQ2\t8".to_vec())]));
        h.run_steps(4);
        assert_eq!(read(h.state(), |d| cell_of(&d.sheet.grid, 0, 1)), "imported");
        assert_eq!(read(h.state(), |d| cell_of(&d.sheet.grid, 1, 0)), "Q2");
        assert_eq!(read(h.state(), |d| cell_of(&d.sheet.grid, 1, 1)), "8");
    }

    #[test]
    fn graph_data_import_keeps_late_answers_out_of_a_reopened_sheet() {
        let (mut app, _) = app_with(",first\nQ1,1", "column");
        let files = Arc::new(ScriptedFiles::held());
        app.services.read = Some(Box::new(|_| Err("this picker answers with bytes".into())));
        app.host.with_files(files.clone()).install(app.ui_ctx.as_ref().unwrap());
        app.host = Arc::new(app.host.with_files(files.clone()));
        open(&mut app).unwrap();
        let mut h = harness(app);
        h.run_steps(4);
        h.get_by_label("Import Data…").click();
        h.run_steps(3);
        assert_eq!(files.open(), 1);

        let app = h.state_mut();
        let ctx = app.ui_ctx.as_ref().unwrap().clone();
        app.dialogs().unwrap().with(|host| host.cancel::<GraphDataDialog>(&ctx));
        app.run("graph.create", json!({"type": "column", "x": 20, "y": 20, "width": 100, "height": 100, "csv": ",second\nQ2,2"})).unwrap();
        open(app).unwrap();
        let series = |h: &Harness| read(h.state(), |d| cell_of(&d.sheet.grid, 0, 1));
        assert!(files.answer(Picked::Contents(vec![("first.txt".into(), b"\tstale\nQ1\t7".to_vec())])).is_some());
        h.run_steps(4);
        assert_eq!(series(&h), "second");

        h.get_by_label("Import Data…").click();
        h.run_steps(3);
        assert!(files.answer(Picked::Contents(vec![("second.txt".into(), b"\timported\nQ2\t8".to_vec())])).is_some());
        h.run_steps(4);
        assert_eq!(series(&h), "imported");
    }

    #[test]
    fn graph_data_import_does_not_reactivate_the_document_of_a_closed_sheet() {
        let (mut app, _) = app_with(",first\nQ1,1", "column");
        let picker = crate::tests::picks::scripted(&mut app);
        let ctx = app.ui_ctx.as_ref().unwrap().clone();
        let first = app.session.active().unwrap().uid;
        open(&mut app).unwrap();
        edit(&app, |d| d.actions.push(Action::Import));
        pump(&mut app, &ctx);
        assert_eq!(picker.requests().len(), 1);

        app.dialogs().unwrap().with(|host| host.cancel::<GraphDataDialog>(&ctx));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("graph.create", json!({"type": "column", "x": 20, "y": 20, "width": 100, "height": 100, "csv": ",second\nQ2,2"})).unwrap();
        let second = app.session.active().unwrap().uid;
        assert_ne!(first, second);
        assert_eq!(app.session.documents().len(), 2);
        open(&mut app).unwrap();

        picker.answer_contents(&[("first.txt", b"\tstale\nQ1\t7")]);
        file_asks::poll(&mut app);
        assert_eq!(app.session.active().unwrap().uid, second);
        assert_eq!(read(&app, |d| cell_of(&d.sheet.grid, 0, 1)), "second");
    }

    #[test]
    fn transpose_and_switch_xy() {
        assert_eq!(transpose(&g(&[&["", "a", "b"], &["Q1", "1", "2"]])), g(&[&["", "Q1"], &["a", "1"], &["b", "2"]]));
        assert_eq!(shown("3.14159", Some(2)), "3.14");
        assert_eq!(shown("3.14159", None), "3.14159");
        // Switch x/y in the sheet does what the engine's does.
        let (mut app, id) = app_with("y1,x1,y2,x2\n1,10,2,20\n3,30,4,40", "scatter");
        open(&mut app).unwrap();
        let mut h = harness(app);
        h.run_steps(4);
        h.get_by_label("Switch x/y").click();
        h.run_steps(3);
        apply_through_host(h.state_mut());
        let sheet = data(h.state_mut(), id);
        let (mut other, oid) = app_with("y1,x1,y2,x2\n1,10,2,20\n3,30,4,40", "scatter");
        other.run("graph.setData", json!({"id": oid, "switchXY": true})).unwrap();
        assert_eq!(sheet, data(&mut other, oid));
    }

    #[test]
    fn data_opens_the_sheet_and_apply_redraws_the_graph() {
        let (mut app, id) = app_with(",a,b\nQ1,1,2", "column");
        crate::menus::invoke(&mut app, "graph.setData", json!({}));
        assert!(app.dialogs().is_some_and(|d| d.with(|host| host.is_open::<GraphDataDialog>())));
        // Cells picked and typed into through the dialog's fields: the entry box's text goes into the cell it leaves.
        for (at, text) in [([1, 2], "5"), ([2, 0], "Q2"), ([2, 1], "7")] {
            set_field(&app, "sel", json!(at)).unwrap();
            set_field(&app, "entry", json!(text)).unwrap();
        }
        apply_through_host(&mut app);
        assert_eq!(data(&mut app, id)["rows"], json!([[1.0, 5.0], [7.0, null]]));
        assert!(app.dialogs().is_some_and(|d| d.with(|host| host.is_open::<GraphDataDialog>())), "Apply leaves the window open");
        assert_eq!(read(&app, |d| d.held.state()), None, "Apply is ready again");
        // A pasted block fills the cells from the picked one.
        set_field(&app, "sel", json!([1, 1])).unwrap();
        edit(&app, |d| {
            paste_block(&mut d.sheet, active(&d.state), "8\t9\n10\t11\n");
            load(&d.sheet, &d.state, &mut d.entry);
            assert_eq!((cell_of(&d.sheet.grid, 1, 1), cell_of(&d.sheet.grid, 2, 2), d.entry.text.clone()), ("8".into(), "11".into(), "8".into()));
            // Values with a decimal comma get a point, and labels stay as they are, by the cells they go into.
            paste_block(&mut d.sheet, (1, 1), "1,5;2\n3;4,5\n");
            assert_eq!((cell_of(&d.sheet.grid, 1, 1), cell_of(&d.sheet.grid, 2, 2)), ("1.5".into(), "4.5".into()));
            paste_block(&mut d.sheet, (1, 0), "2,5;2\n3,5;4,5\n");
            assert_eq!((cell_of(&d.sheet.grid, 2, 0), cell_of(&d.sheet.grid, 2, 1)), ("3,5".into(), "4.5".into()));
            replace_grid(&mut d.sheet, vec![]);
        });
        // Revert reads the graph again.
        let mut h = harness(app);
        h.run_steps(4);
        h.get_by_label("Revert").click();
        h.run_steps(3);
        assert_eq!(read(h.state(), |d| cell_of(&d.sheet.grid, 0, 1)), "a");
        // The tool's Graph Data after drawing opens the same sheet.
        let app = h.state_mut();
        let ctx = crate::testing::ui_context();
        app.dialogs().expect("a window").with(|host| host.cancel::<GraphDataDialog>(&ctx));
        super::super::tools::open_tool_dialog(app, "graphData", json!({}));
        assert!(app.dialogs().is_some_and(|d| d.with(|host| host.is_open::<GraphDataDialog>())));
    }

    /// Enter in the entry box and in the sheet moves the picked cell down and applies nothing. Enter in a field that
    /// does not use it is Apply: the graph is redrawn and the window stays open.
    #[test]
    fn enter_moves_in_the_entry_box_and_the_sheet_and_applies_elsewhere() {
        let (mut app, id) = app_with(",a,b\nQ1,1,2\nQ2,3,4\nQ3,5,6", "column");
        let before = data(&mut app, id);
        open(&mut app).unwrap();
        set_field(&app, "sel", json!([1, 1])).unwrap();
        let mut h = harness(app);
        h.run_steps(4);
        // The entry box.
        h.get_by_label("Cell Value").click();
        h.run_steps(2);
        edit(h.state(), |d| d.entry.text = "9".into());
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(read(h.state(), |d| (active(&d.state), cell_of(&d.sheet.grid, 1, 1))), ((2, 1), "9".to_string()), "Enter moves down");
        assert_eq!(data(h.state_mut(), id), before, "Enter in the entry box applies nothing");
        // The sheet.
        h.get_by_label("Q1").click();
        h.run_steps(2);
        assert_eq!(read(h.state(), |d| active(&d.state)), (1, 0), "the click picks the cell");
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(read(h.state(), |d| active(&d.state)), (2, 0), "Enter moves down in the sheet");
        assert_eq!(data(h.state_mut(), id), before, "Enter in the sheet applies nothing");
        // A field that does not use Enter.
        h.get_by_label("Column Width").click();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        assert_eq!(data(h.state_mut(), id)["rows"][0][0], json!(9.0), "Enter applies the sheet");
        assert!(h.state().dialogs().is_some_and(|d| d.with(|host| host.is_open::<GraphDataDialog>())), "the window stays open");
    }

    #[test]
    fn the_entry_box_writes_its_text_and_moves_the_picked_cell() {
        let (mut app, id) = app_with(",a,b\nQ1,1,2", "column");
        open(&mut app).unwrap();
        let moves = [(CellDirection::Down, (1, 1)), (CellDirection::Right, (1, 2)), (CellDirection::Left, (1, 1)), (CellDirection::Up, (0, 1))];
        for (step, to) in moves {
            edit(&app, |d| {
                let from = active(&d.state);
                let typed = format!("t{}{}", from.0, from.1);
                d.entry.text = typed.clone();
                commit_entry(&mut d.sheet, &mut d.state, &mut d.entry, step);
                assert_eq!(cell_of(&d.sheet.grid, from.0, from.1), typed, "the typed text went into the cell it left");
                assert_eq!(active(&d.state), to, "{step:?}");
                assert_eq!(d.entry.text, cell_of(&d.sheet.grid, to.0, to.1), "the box loads the cell it moved to");
            });
        }
        // The top-left cell stays blank: a move onto it stays where it was.
        edit(&app, |d| {
            commit_entry(&mut d.sheet, &mut d.state, &mut d.entry, CellDirection::Left);
            assert_eq!(active(&d.state), (0, 1));
        });
        // Entering text does not apply.
        assert_eq!(data(&mut app, id)["series"], json!(["a", "b"]), "not applied");
        // A pick set from outside loads the cell's text into the box.
        set_field(&app, "sel", json!([1, 0])).unwrap();
        assert_eq!(read(&app, |d| d.entry.text.clone()), "Q1");
    }

    /// A column's end edge in the cell rows is dragged with the mouse: the width is the one at the release, in whole
    /// digits; Esc mid-drag gives the width at the start back; entering the width Column Width shows sets every column.
    #[test]
    fn a_column_drag_ends_where_released_and_the_shown_width_entered_sets_every_column() {
        let (mut app, _) = app_with(",a,b\nQ1,1,2", "column");
        open(&mut app).unwrap();
        let mut h = harness(app);
        h.run_steps(5);
        let digits = |h: &Harness, c: usize| read(h.state(), |d| col_digits(&d.sheet, c));
        let grid = h.get_by_role_and_label(egui::accesskit::Role::Grid, "Graph Data").accesskit_node().locate().0;
        // Column `c`'s end edge over the cells, on the second data row: a pointer-only part, found by the rect the last
        // pass sensed. It runs down every row shown, past the part of the sheet in view.
        let edge = |h: &Harness, c: usize| {
            let part = craft::behavior::PartKey::new("column_edge").at(c as u64);
            let rect = craft::ui::testing::pointer::part_rect_of_node(&h.ctx, grid, part).unwrap_or_else(|| panic!("column {c}'s edge is sensed"));
            egui::pos2(rect.center().x, rect.top() + ROW_H * 1.5)
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let drag = |h: &mut Harness, c: usize, dx: f32, release: bool| {
            // The pointer comes over the edge before it presses, as a mouse's does.
            let at = edge(h, c);
            h.event(egui::Event::PointerMoved(at));
            h.step();
            h.event(button(at, true));
            h.step();
            for step in 1..=4 {
                h.event(egui::Event::PointerMoved(at + egui::vec2(dx * step as f32 / 4.0, 0.0)));
                h.step();
            }
            if release {
                h.event(button(at + egui::vec2(dx, 0.0), false));
                h.step();
            }
        };
        // 70 points is 10 digits, on the dragged column only.
        drag(&mut h, 1, 70.0, true);
        assert_eq!((digits(&h, 0), digits(&h, 1), digits(&h, 2)), (7, 17, 7));
        // Esc in the middle of a drag puts the width back.
        drag(&mut h, 2, 70.0, false);
        h.event(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
        h.step();
        h.event(button(edge(&h, 2), false));
        h.step();
        assert_eq!(digits(&h, 2), 7, "Esc restores the width at the start");
        // The last move and the release in one frame.
        let at = edge(&h, 0);
        h.event(egui::Event::PointerMoved(at));
        h.step();
        h.event(button(at, true));
        h.step();
        h.event(egui::Event::PointerMoved(at + egui::vec2(-35.0, 0.0)));
        h.event(button(at + egui::vec2(-35.0, 0.0), false));
        // That frame reports the drag's start, the next one the release.
        h.step();
        h.step();
        assert_eq!(digits(&h, 0), 2, "the width where the drag was released");
        // Column Width still shows 7: entering 7 there sets every column to 7.
        set_field(h.state(), "width", json!(7)).unwrap();
        assert_eq!((digits(&h, 0), digits(&h, 1), digits(&h, 2)), (7, 7, 7), "Column Width sets every column");
    }

    #[test]
    fn a_column_width_in_points_maps_to_whole_digits() {
        assert!((0..=MAX_WIDTH).all(|n| px_digits(digits_px(n)) == n));
        assert_eq!((px_digits(-40.0), px_digits(1e9), px_digits(f32::NAN)), (0, MAX_WIDTH, 0));
        let mut sheet = Sheet::default();
        set_col_digits(&mut sheet, 3, 99);
        set_col_digits(&mut sheet, MAX_COLS, 5);
        assert_eq!((col_digits(&sheet, 2), col_digits(&sheet, 3)), (DEFAULT_WIDTH, MAX_WIDTH));
        assert_eq!(sheet.widths.len(), 4, "a column past the sheet is left alone");
        // `width` set through the dialog's fields sets every column too, also when set back to the width before.
        let (mut app, _) = app_with(",a\nQ1,1", "column");
        open(&mut app).unwrap();
        for w in [12, 7] {
            set_field(&app, "width", json!(w)).unwrap();
            assert_eq!(read(&app, |d| (col_digits(&d.sheet, 2), col_digits(&d.sheet, 3))), (w, w));
            edit(&app, |d| set_col_digits(&mut d.sheet, 1, 4));
            set_field(&app, "width", json!(w)).unwrap();
            assert_eq!(read(&app, |d| col_digits(&d.sheet, 1)), w, "setting width back to the one shown clears a column's own");
        }
        edit(&app, |d| set_col_digits(&mut d.sheet, 1, 4));
        assert_eq!(read(&app, |d| (col_digits(&d.sheet, 1), col_digits(&d.sheet, 3))), (4, 7), "a drag after it gives that column its own width");
    }

    /// A cell's text starts past the gridline before it, clear of the selected cell's border and fill handle. A column
    /// still holds as many digits as Cell Style gives it, and a column of 0 digits still shows one digit whole.
    #[test]
    fn cell_text_stands_clear_of_the_gridlines_and_the_selected_cell() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        let (app, _) = app_with(",Alpha,Beta\nQ1,1,8", "column");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app()).unwrap();
        let twenty = "12345678901234567890";
        // The selected cell is the one before Beta's.
        set_field(&panel.app(), "grid", json!([["", "Alpha", "Beta"], ["Q1", "1234567", "8"], ["Q2", twenty, "9"]])).unwrap();
        panel.frame();
        panel.frame();
        let cell = |panel: &Panel, text: &str| panel.rect_role(text, Role::GRID_CELL);
        // The run painted in the cell: the entry box paints the picked cell's text too.
        let run = |panel: &Panel, text: &str| {
            let cell = cell(panel, text);
            let runs: Vec<_> = panel.painted(text).into_iter().filter(|run| cell.contains(run.center())).collect();
            assert_eq!(runs.len(), 1, "{text:?} is painted once in its cell");
            runs[0]
        };
        for text in ["Alpha", "Beta", "Q1", "Q2", "8", "9"] {
            let (cell, run) = (cell(&panel, text), run(&panel, text));
            assert!(run.left() >= cell.left() + 4.0, "{text:?} at {run:?} starts inside its cell {cell:?}");
        }
        let handle = craft::behavior::PartKey::new("fill_handle");
        let handle = panel.part_rect_role("Graph Data", Role::GRID, handle).expect("the selected cell has a fill handle");
        assert_eq!(handle.center(), cell(&panel, "Alpha").right_bottom(), "the handle is on the cell before Beta's");
        assert!(run(&panel, "Beta").left() > handle.right(), "Beta's text is clear of the fill handle");
        // A text cut to its column is narrower than the same text in a column with room for it.
        let width_at = |panel: &mut Panel, width: u64, text: &str| {
            set_field(&panel.app(), "width", json!(width)).unwrap();
            panel.frame();
            panel.frame();
            run(panel, text).width()
        };
        let whole = width_at(&mut panel, MAX_WIDTH, "1234567");
        assert_eq!(width_at(&mut panel, 7, "1234567"), whole, "a column of 7 digits holds 7");
        let one = width_at(&mut panel, MAX_WIDTH, "8");
        assert!((width_at(&mut panel, MAX_WIDTH, twenty) - 20.0 * one).abs() < 1.0, "a column of 20 digits holds 20");
        assert_eq!(width_at(&mut panel, 0, "8"), one, "a column of 0 digits shows one whole");
        let (cell, run) = (cell(&panel, "8"), run(&panel, "8"));
        assert!(run.left() >= cell.left() + 2.0 && run.right() <= cell.right(), "{run:?} lies in its narrow cell {cell:?}");
    }

    /// Text and padding scale together: fitting values stay whole, while overflowing values stay elided.
    #[test]
    fn cell_text_scales_with_the_sheet_zoom() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        let (app, _) = app_with(",Series\nQ1,1", "column");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app()).unwrap();
        let digits = "1234567";
        let overflow = "123456789012345678901234567890";
        set_field(&panel.app(), "grid", json!([["", "Series"], ["Q1", digits], ["Q2", "8"], ["Q3", overflow]])).unwrap();
        let mut full_size = None;
        for zoom in [1.0, 0.5, 2.0] {
            edit(&panel.app(), |d| d.state.zoom = zoom);
            for width in [7, 20, 0] {
                set_field(&panel.app(), "width", json!(width)).unwrap();
                panel.frame();
                panel.frame();
                let cell = panel.rect_role("8", Role::GRID_CELL);
                let runs: Vec<_> = panel.painted("8").into_iter().filter(|run| cell.contains(run.center())).collect();
                assert_eq!(runs.len(), 1, "the digit is drawn once at {zoom} zoom and {width} digits");
                let run = runs[0];
                let size = *full_size.get_or_insert(run.size());
                assert!((run.width() - size.x * zoom).abs() < 1.0, "the digit width scales at {zoom}: {run:?}");
                // Font metrics round to pixels, so the height follows the zoom without being an exact multiple.
                assert_eq!(run.height().total_cmp(&size.y), zoom.total_cmp(&1.0), "the digit height follows {zoom}: {run:?}");
                assert!(cell.contains_rect(run), "the digit stays inside its cell at {zoom}: {run:?}, {cell:?}");
                assert!(!panel.elided("8"), "one digit stays whole even in a zero-digit column at {zoom}");
                assert_eq!(panel.elided(digits), width == 0, "seven digits fit a seven-digit column at {zoom}");
                assert!(panel.elided(overflow), "overflow still elides at {zoom}");
            }
        }
    }

    /// Leaving Number of Decimals or Column Width on text that is not a number cancels the typing: the decimals go back
    /// to what they were, and so do Column Width and the widths columns were given of their own.
    #[test]
    fn a_canceled_cell_style_number_restores_the_decimals_and_the_widths() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        use crate::tests::panel_harness::Panel;

        let (app, _) = app_with(",a,b\nQ1,1,2", "column");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        set_field(&panel.app(), "decimals", json!(2)).unwrap();
        edit(&panel.app(), |d| set_col_digits(&mut d.sheet, 1, 4));
        panel.frame();
        let style = |panel: &Panel| read(&panel.app(), |d| (d.sheet.decimals, d.sheet.width, d.sheet.widths.clone()));
        for name in ["Number of Decimals", "Column Width"] {
            let before = style(&panel);
            panel.click_role(name, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("5");
            assert_ne!(style(&panel), before, "typing into {name} proposes a value");
            panel.type_text("x");
            panel.key(Key::Tab, Modifiers::NONE);
            panel.frame();
            assert_eq!(style(&panel), before, "leaving {name} on text that is not a number restores Cell Style");
        }
    }

    /// An outside Column Width replaces a running edit and keeps the columns at the assigned width.
    #[test]
    fn an_outside_column_width_survives_a_running_edit() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        use crate::tests::panel_harness::Panel;

        let (app, _) = app_with(",a,b\nQ1,1,2", "column");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        edit(&panel.app(), |d| set_col_digits(&mut d.sheet, 1, 4));
        panel.frame();
        panel.click_role("Column Width", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("5");
        set_field(&panel.app(), "width", json!(13)).unwrap();
        let assigned = read(&panel.app(), |d| (d.sheet.width, d.sheet.widths.clone()));
        panel.frame();
        assert_eq!(read(&panel.app(), |d| (d.sheet.width, d.sheet.widths.clone())), assigned, "the host's column widths survive cancellation");
    }

    /// Outside per-column widths survive invalid Column Width text.
    #[test]
    fn an_outside_per_column_width_survives_a_running_edit() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        use crate::tests::panel_harness::Panel;

        let (app, _) = app_with(",a,b\nQ1,1,2", "column");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        panel.click_role("Column Width", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("5");
        set_field(&panel.app(), "widths", json!([null, 13, null])).unwrap();
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(read(&panel.app(), |d| d.sheet.widths.clone()), vec![None, Some(13), None], "invalid Column Width text preserves assigned widths");
    }
}
