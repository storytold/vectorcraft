//! Links panel: every image in the document, linked files with their status (missing, modified)
//! and embedded images, as rows with a thumbnail, name, page and status. Clicking a row selects
//! its image, Ctrl/Cmd-click adds or removes it, and Shift-click selects the images of the rows
//! from the last row clicked without Shift to it (with Ctrl/Cmd, adds them); the footer's buttons
//! Relink, Go To, Update and Edit Original act on the selected rows (Relink through its dialog,
//! with the Replace choice: `ui.relinkDialog`); Link Info shows the details of the first, with a
//! Show in Folder button on its Location row. The panel menu adds Relink to Folder, Find in
//! Folder (Find Linked Files: `ui.findLinksInFolder`), Embed / Unembed, Placement Options, Select Linked / Embedded / Missing / Modified
//! (`addon.select.byLinkStatus`, Shift adds), Show filters, Sort, Copy Info (the selected rows'
//! file names to the clipboard: `links.copyInfo`), thumbnail size, Show in Folder and Show DCS
//! Transparency Interactions (a warning on the rows of images placed from DCS files that are
//! transparent or overlap transparent objects).
//!
//! Images and placed documents in opacity-mask art and in the art of symbols, graph designs and
//! patterns are listed after the layers' own, one row each; the canvas can't select them, so a
//! click picks such a row in the panel, and the footer's buttons act on it as on any other.
//!
//! Everything runs through the `links.*` commands (`links.editOriginal` and `links.reveal` are UI
//! commands: they hand the file to the system) and the panel's own `ui.links.*` commands
//! ([`run`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::behavior::{IconId, Selection, keyed};
use craft::host::{PickKind, PickRequest, Picked};
use craft::keymap::CommandRef;
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Bind, CollectionEvent, FieldLayout, Props as _, Scroll, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::display::{Elide, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow, ThumbSize};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::sections::{FooterAction, FooterBar, Panel};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::VectorcraftApp;
use crate::addons::select::link_status;
use crate::file_asks::{self, Owner};

pub const ID: &str = "links";
/// Seconds between two looks at the linked files (they change outside the app).
const RECHECK: f64 = 2.0;
const SHOW: [(&str, &str); 4] = [("all", "Show All"), ("missing", "Show Missing"), ("modified", "Show Modified"), ("embedded", "Show Embedded")];
const SORT: [(&str, &str); 4] = [("name", "Sort by Name"), ("kind", "Sort by Kind"), ("status", "Sort by Status"), ("size", "Sort by Size")];
const THUMBS: [(&str, ThumbSize, &str); 4] = [
    ("none", ThumbSize::None, "No Thumbnails"),
    ("small", ThumbSize::Small, "Small Thumbnails"),
    ("medium", ThumbSize::Medium, "Medium Thumbnails"),
    ("large", ThumbSize::Large, "Large Thumbnails"),
];
/// The footer's actions after Show Link Info, in the order the footer lays them out from its end edge.
const FOOTER: [(Act, &str, &str); 5] = [
    (Act::Edit, "pencil", "Edit Original"),
    (Act::Update, "rotate-cw", "Update Link"),
    (Act::GoTo, "dc-go-to-link", "Go To Link"),
    (Act::Relink, "link", "Relink…"),
    (Act::BreakLink, "link-2-off", "Break Link"),
];

/// The panel's options (panel menu).
#[derive(Clone, Debug)]
pub(super) struct Options {
    pub(super) show: &'static str,
    pub(super) sort: Option<&'static str>,
    pub(super) thumb: ThumbSize,
    /// The Link Info section is open.
    pub(super) info: bool,
    /// Show DCS Transparency Interactions: rows of DCS images that are transparent or overlap
    /// transparent objects get a warning.
    pub(super) dcs: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { show: "all", sort: None, thumb: ThumbSize::Medium, info: true, dcs: false }
    }
}

impl Options {
    /// The params of `links.list` for these options, without `sort` when the rows are in document order.
    pub(super) fn list_params(&self) -> Value {
        let mut p = json!({ "show": self.show, "dcsTransparency": self.dcs });
        if let Some(sort) = self.sort {
            p["sort"] = json!(sort);
        }
        p
    }
}

/// The rows outside the layer tree picked in the panel.
#[derive(Clone, Debug)]
struct NestedPicks {
    /// The document uid, revert count and canvas selection they were picked with.
    at: (u64, u64, Vec<u64>),
    /// Picked rows that still exist as images or placed documents at `revision`.
    ids: Vec<u64>,
    revision: u64,
}

/// What the panel keeps for the session: its options, the rows it last fetched, the request to
/// show an image, the rows picked outside the layer tree, the list's selection (its lead and
/// anchor) and the row whose menu is open.
#[derive(Clone, Debug, Default)]
pub(crate) struct LinksModel {
    pub(super) options: Options,
    pub(super) cache: Arc<Cache>,
    /// The (document uid, image) [`show_selected_image`] asks the next draw to reveal.
    pub(super) show: Option<(u64, u64)>,
    nested: Option<NestedPicks>,
    selection: Selection<u64>,
    /// The document uid and row ID whose context menu is open.
    menu: Option<(u64, u64)>,
}

/// (document uid, revision, show, sort, Show DCS Transparency Interactions).
type CacheKey = (u64, u64, &'static str, Option<&'static str>, bool);

/// What a list of the active document with the panel's options is fetched for.
fn cache_key(app: &VectorcraftApp) -> Option<CacheKey> {
    let o = &app.ui.links.options;
    app.session.active().map(|st| (st.uid, st.revision, o.show, o.sort, o.dcs))
}

/// `links.list` and the first selected image's `links.info`, with what they were fetched for.
#[derive(Clone, Debug, Default)]
pub(super) struct Cache {
    key: Option<CacheKey>,
    at: f64,
    list: Value,
    /// The displayed row order and the index of each row in `list`.
    row_ids: Vec<u64>,
    row_indices: HashMap<u64, usize>,
    info: Option<(u64, Value)>,
    /// The objects outside the layer tree, by id: those of the rows, for their thumbnails, and
    /// those whose opacity masks hold a row's image, for the tooltip.
    nested: Vec<(u64, Arc<vectorcraft_doc::Node>)>,
}

impl Cache {
    /// Whether the rows were listed for `key`, and no longer than [`RECHECK`] seconds before `now`.
    fn holds(&self, key: CacheKey, now: f64) -> bool {
        self.key == Some(key) && now - self.at <= RECHECK
    }

    fn row(&self, id: u64) -> Option<&Value> {
        let index = *self.row_indices.get(&id)?;
        self.list["links"].as_array()?.get(index)
    }

    /// Object `id` outside the layer tree, as [`list_rows`] collected it.
    pub(super) fn nested_node(&self, id: u64) -> Option<&Arc<vectorcraft_doc::Node>> {
        self.nested.binary_search_by_key(&id, |(n, _)| *n).ok().and_then(|i| self.nested.get(i)).map(|(_, n)| n)
    }

    /// The object of row `id` of `doc`, for its thumbnail: by the layer tree's index, or, for an
    /// object outside the layer tree, as [`list_rows`] collected it.
    pub(super) fn row_node(&self, doc: &vectorcraft_doc::Document, id: NodeId) -> Option<Arc<vectorcraft_doc::Node>> {
        super::layers::node_arc(doc, id).or_else(|| self.nested_node(id.0).cloned())
    }
}

/// What a footer button, a row menu item or a panel menu row does to the selected rows.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Relink,
    RelinkToFolder,
    FindInFolder,
    GoTo,
    Update,
    Edit,
    Reveal,
    Embed,
    Unembed,
    BreakLink,
    Placement,
    CopyInfo,
}

/// Show the Links panel on the selected image (the Control bar's Linked File or Embedded label),
/// wherever the panel is docked or floats; a panel that is already shown stays where it is. The
/// Link Info section opens, and when the panel next draws the list, a Show filter that leaves out
/// the image's row goes back to Show All and the list scrolls to the row ([`show`]). The sort,
/// thumbnail size and DCS option keep their settings.
pub(crate) fn show_selected_image(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let first = selected_images(app).first().copied();
    let request = app.session.active().map(|st| st.uid).zip(first);
    let model = &mut app.ui.links;
    model.show = request;
    // The list drawn next is read after this request, so a row a file change has just brought
    // into the Show filter is there to scroll to.
    Arc::make_mut(&mut model.cache).at = f64::NEG_INFINITY;
    model.options.info = true;
    if let Err(e) = crate::panel_docking::reveal_panel(app, ID) {
        app.status(e);
    }
}

/// The rows of the active document for `params` of `links.list`, listed now, at the time `at` of the window's
/// clock. `key` names the document and the panel's options. The rows have no Link Info, and are not stored.
fn list_rows(app: &mut VectorcraftApp, params: &Value, key: CacheKey, at: f64) -> Result<Cache, String> {
    let list = app.session.links_view_list(params).map_err(|e| e.to_string())?;
    // One pass over the stored art for the rows outside the layer tree and the objects whose
    // opacity masks hold them, not one per frame. An object in the layer tree is looked up by
    // its index when drawn.
    let doc = app.session.active().map(|st| &st.doc);
    let want: std::collections::HashSet<u64> = list["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| nested_row(r))
        .flat_map(|r| [r["id"].as_u64(), r["owner"]["maskOf"].as_u64()])
        .flatten()
        .filter(|id| doc.is_some_and(|d| d.node(NodeId(*id)).is_none()))
        .collect();
    // The same revision keeps the objects collected for it, so their thumbnails are not drawn
    // again each time the files are looked at.
    let stored = &app.ui.links.cache;
    let nested = if stored.key == Some(key) && want.iter().all(|id| stored.nested_node(*id).is_some()) {
        stored.nested.clone()
    } else {
        match doc {
            Some(d) if !want.is_empty() => stored_objects(d, want),
            _ => vec![],
        }
    };
    let (row_ids, row_indices) =
        list["links"].as_array().into_iter().flatten().enumerate().filter_map(|(index, row)| row["id"].as_u64().map(|id| (id, (id, index)))).unzip();
    Ok(Cache { key: Some(key), at, list, row_ids, row_indices, info: None, nested })
}

/// The rows a command acts on: those the panel drew for the document and the options as they are now, no longer
/// than [`RECHECK`] seconds ago, and otherwise rows listed now, as with the panel closed or never drawn. Rows
/// listed now leave out the warnings of Show DCS Transparency Interactions, which compare every object and which
/// no command reads. An error without a document.
fn rows_for_command(app: &mut VectorcraftApp) -> Result<Arc<Cache>, String> {
    let key = cache_key(app).ok_or_else(|| vectorcraft_engine::EngineError::NoDocument.to_string())?;
    let drawn = Arc::clone(&app.ui.links.cache);
    // Without a window there is no clock, and no time has passed for the rows.
    let now = app.ui_ctx.as_ref().map_or(drawn.at, |ctx| ctx.input(|i| i.time));
    if drawn.holds(key, now) {
        return Ok(drawn);
    }
    let params = Options { dcs: false, ..app.ui.links.options.clone() }.list_params();
    list_rows(app, &params, key, now).map(Arc::new)
}

/// The rows to show (cached per document revision, the files looked at again every [`RECHECK`]
/// seconds) and the Link Info of the first selected image when the section is open. A frame that
/// fetches nothing returns the stored cache without copying it and stores nothing.
fn cached(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<Arc<Cache>> {
    let key = cache_key(app)?;
    let first = selected_links(app).first().copied();
    let now = ctx.input(|i| i.time);
    let mut c = Arc::clone(&app.ui.links.cache);
    let stale = !c.holds(key, now);
    if stale {
        let params = app.ui.links.options.list_params();
        c = Arc::new(list_rows(app, &params, key, now).ok()?);
    }
    let want = first.filter(|_| app.ui.links.options.info);
    if stale || c.info.as_ref().map(|(id, _)| *id) != want {
        let info = want.and_then(|id| Some((id, app.session.links_view_info(&json!({ "id": id })).ok()?)));
        Arc::make_mut(&mut c).info = info;
        app.ui.links.cache = Arc::clone(&c);
    }
    // Files change on disk without a frame of ours: look again later.
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(RECHECK));
    Some(c)
}

/// The objects of `doc` outside the layer tree whose ids are in `want`, sorted by id. The art of
/// the stored brushes is set on `doc` only while a command uses it ([`Document::mounted_art`]), so
/// when an id is not found otherwise that art is set on a copy of `doc`, which gives its objects
/// the ids `links.list` reports for them.
///
/// [`Document::mounted_art`]: vectorcraft_doc::Document::mounted_art
pub(super) fn stored_objects(doc: &vectorcraft_doc::Document, mut want: std::collections::HashSet<u64>) -> Vec<(u64, Arc<vectorcraft_doc::Node>)> {
    let mut out = vec![];
    collect_stored(doc, &mut want, &mut out);
    if !want.is_empty()
        && let Some(d) = with_stored_brush_art(doc)
    {
        collect_stored(&d, &mut want, &mut out);
    }
    out.sort_by_key(|(id, _)| *id);
    out
}

/// Copies `doc` with its stored brush art mounted, when there is brush art left to mount.
fn with_stored_brush_art(doc: &vectorcraft_doc::Document) -> Option<vectorcraft_doc::Document> {
    if !doc.mounted_art.is_empty() {
        return None;
    }
    let mut art = vectorcraft_brush::stored_art::StoredArt::read(doc);
    if art.is_empty() {
        return None;
    }
    let mut d = doc.clone();
    art.mount(&mut d);
    Some(d)
}

/// Adds the objects of `d` outside the layer tree whose ids are in `want` to `out`, taking their
/// ids out of `want`.
fn collect_stored(d: &vectorcraft_doc::Document, want: &mut std::collections::HashSet<u64>, out: &mut Vec<(u64, Arc<vectorcraft_doc::Node>)>) {
    d.visit_stored_arcs(|n, place| {
        if !place.in_layers() && want.remove(&n.id.0) {
            out.push((n.id.0, Arc::clone(n)));
        }
    });
}

/// The ids of the selected image objects and placed documents.
fn selected_images(app: &VectorcraftApp) -> Vec<u64> {
    let Some(st) = app.session.active() else { return vec![] };
    st.selection.objects.iter().filter(|id| st.doc.node(**id).is_some_and(is_link)).map(|id| id.0).collect()
}

/// Is `node` an object the panel lists: an image or a placed document?
fn is_link(node: &vectorcraft_doc::Node) -> bool {
    matches!(node.kind, vectorcraft_doc::NodeKind::Image(_) | vectorcraft_doc::NodeKind::PlacedDocument(_))
}

/// Is row `r` of an object outside the layer tree (in opacity-mask art or the art of a symbol,
/// graph design or pattern), which the canvas can't select?
fn nested_row(r: &Value) -> bool {
    r["owner"].is_object()
}

/// The active document's uid, revert count and selected object ids.
fn canvas_selection(app: &VectorcraftApp) -> Option<(u64, u64, Vec<u64>)> {
    app.session.active().map(|st| (st.uid, st.reverts, st.selection.objects.iter().map(|id| id.0).collect()))
}

/// Whether the active document, its revert count and its ordered selection still match the saved panel pick.
fn same_canvas_selection(app: &VectorcraftApp, (uid, reverts, objects): &(u64, u64, Vec<u64>)) -> bool {
    app.session
        .active()
        .is_some_and(|st| (st.uid, st.reverts) == (*uid, *reverts) && st.selection.objects.iter().map(|id| id.0).eq(objects.iter().copied()))
}

/// Returns the live picks for the active document and canvas selection, checking them against the
/// current revision even before [`drop_stale_picks`] runs. A revert invalidates every pick.
fn nested_picks(app: &VectorcraftApp) -> Vec<u64> {
    let (Some(picks), Some(st)) = (&app.ui.links.nested, app.session.active()) else { return vec![] };
    if !same_canvas_selection(app, &picks.at) {
        return vec![];
    }
    if picks.revision == st.revision { picks.ids.clone() } else { live_links(&st.doc, picks.ids.clone()) }
}

/// Those of `ids` that are images or placed documents of `doc`, in the layer tree or outside it.
fn live_links(doc: &vectorcraft_doc::Document, ids: Vec<u64>) -> Vec<u64> {
    map_selected_objects(doc, &ids, |id, node| is_link(node).then_some(id))
}

/// Clears picks when the document or selection changes or the document is reverted. After an edit,
/// permanently forgets any picks that are no longer live. Runs around commands and once per frame.
pub(crate) fn drop_stale_picks(app: &mut VectorcraftApp) {
    let Some(picks) = &app.ui.links.nested else { return };
    if !same_canvas_selection(app, &picks.at) {
        app.ui.links.nested = None;
        return;
    }
    let Some(st) = app.session.active().filter(|st| st.revision != picks.revision) else { return };
    if let Some(picks) = &mut app.ui.links.nested {
        picks.ids = live_links(&st.doc, std::mem::take(&mut picks.ids));
        picks.revision = st.revision;
    }
}

/// Keeps the live picks from `ids` for the current document, revert count and canvas selection.
fn set_nested_picks(app: &mut VectorcraftApp, ids: Vec<u64>) {
    app.ui.links.nested =
        canvas_selection(app).zip(app.session.active()).map(|(at, st)| NestedPicks { at, ids: live_links(&st.doc, ids), revision: st.revision });
}

/// The ids of the selected rows: the selected images and placed documents, then the rows outside
/// the layer tree picked in the panel.
fn selected_links(app: &VectorcraftApp) -> Vec<u64> {
    let mut ids = selected_images(app);
    let mut listed: HashSet<u64> = ids.iter().copied().collect();
    ids.extend(nested_picks(app).into_iter().filter(|id| listed.insert(*id)));
    ids
}

/// [`selected_links`], for a command run outside the panel.
pub(crate) fn selected_rows_of_app(app: &VectorcraftApp) -> Vec<u64> {
    selected_links(app)
}

/// Map selected ids to their objects in the layer tree or stored art.
fn map_selected_objects<T>(
    doc: &vectorcraft_doc::Document,
    selected: &[u64],
    mut map: impl FnMut(u64, &vectorcraft_doc::Node) -> Option<T>,
) -> Vec<T> {
    let outside = selected.iter().copied().filter(|id| doc.node(NodeId(*id)).is_none()).collect::<std::collections::HashSet<_>>();
    let nested: HashMap<_, _> = if outside.is_empty() { HashMap::new() } else { stored_objects(doc, outside).into_iter().collect() };
    selected
        .iter()
        .copied()
        .filter_map(|id| {
            let node = doc.node(NodeId(id)).or_else(|| nested.get(&id).map(Arc::as_ref))?;
            map(id, node)
        })
        .collect()
}

/// The rows of `list` whose image is selected.
fn selected_rows<'a>(list: &'a Value, selected: &[u64]) -> Vec<&'a Value> {
    if selected.is_empty() {
        return vec![];
    }
    let set = (selected.len() > 1).then(|| selected.iter().copied().collect::<std::collections::HashSet<_>>());
    let contains = |id| set.as_ref().map_or_else(|| selected.contains(&id), |set| set.contains(&id));
    list["links"].as_array().into_iter().flatten().filter(|r| r["id"].as_u64().is_some_and(contains)).collect()
}

/// The ids of `rows` that `keep` accepts.
fn ids(rows: &[&Value], keep: impl Fn(&Value) -> bool) -> Vec<u64> {
    rows.iter().filter(|r| keep(r)).filter_map(|r| r["id"].as_u64()).collect()
}

fn status_is(r: &Value, status: &str) -> bool {
    r["status"].as_str() == Some(status)
}

/// Does row `r` hold a file that changed, or a preview that Update Link can read again?
fn is_modified(r: &Value) -> bool {
    status_is(r, "modified") || (r["preview"] == true && !status_is(r, "missing"))
}

/// The status bar shows the line `done` makes of the reply `r` with the reply's `warnings`, or the
/// error.
fn report(app: &mut VectorcraftApp, r: Result<Value, String>, done: impl FnOnce(&Value) -> String) {
    match r {
        Ok(v) => crate::io::show_with_notes(app, with_warnings(done(&v), &v), crate::io::notes_of(&v)),
        Err(e) => app.status(e),
    }
}

/// The status bar's line for `n` relinked images.
pub(crate) fn relinked_status(n: usize) -> String {
    crate::i18n::msg_n(n as u64, "Relinked {n} image", "Relinked {n} images", &[])
}

/// The status bar's line for `n` images read again from their updated files.
pub(crate) fn updated_status(n: usize) -> String {
    crate::i18n::msg_n(n as u64, "Updated {n} image", "Updated {n} images", &[])
}

/// Update Link for images and placed documents `ids`: the status bar says how many were read again. Their
/// files are read off the UI thread ([`crate::placing::update`]), except in the browser.
pub(crate) fn update(app: &mut VectorcraftApp, ids: Vec<u64>) {
    let done = start_update(app, json!({ "ids": ids }));
    say_failure(app, done);
}

/// The status bar's line for `n` images read again and `missing` ones whose files can't be read.
pub(crate) fn updated_status_missing(n: usize, missing: usize) -> String {
    if missing == 0 {
        return updated_status(n);
    }
    let (one, other) = ("Updated {n} image; {missing} missing: relink them first", "Updated {n} images; {missing} missing: relink them first");
    crate::i18n::msg_n(n as u64, one, other, &[("missing", &missing.to_string())])
}

/// [`update`] with `p`, the params of `links.update` → `{background: true, status}` while the files are
/// read off the UI thread, and the command's reply when it ran at once. An error when it ran at once and
/// failed.
fn start_update(app: &mut VectorcraftApp, p: Value) -> Result<Value, String> {
    crate::placing::update(app, p, false, |app, p| {
        let v = app.run("links.update", p)?;
        let count = |key: &str| v[key].as_array().map_or(0, Vec::len);
        let status = updated_status_missing(count("updated"), count("missing"));
        report(app, Ok(v.clone()), |_| status);
        Ok(v)
    })
}

/// `links.update` with `p` from a menu, a shortcut, a toolbar, Production Preflight or the question about
/// modified links: Update Link without the count. The command shows what it warns of in the status bar.
/// Without a warning, a message with notes that the status bar showed, such as an open's, shows again.
pub(crate) fn update_from_menu(app: &mut VectorcraftApp, p: Value) -> Result<(), String> {
    crate::placing::update(app, p, true, |app, p| app.run("links.update", p)).map(drop)
}

/// Asks the watch of linked files to look at the active document's now and to read the changed ones again
/// ([`crate::placing::update_changed`]), as `links.updateChanged` with `p` does at once → whether it does.
/// The command runs instead where files aren't read off the UI thread, for automation confined to its
/// folders, while an action is recorded, which keeps the command, and with params, which it refuses.
fn look_for_changes(app: &mut VectorcraftApp, p: &Value) -> bool {
    let plain = p.is_null() || p.as_object().is_some_and(serde_json::Map::is_empty);
    let at_once = !crate::placing::available(app) || vectorcraft_engine::file_access::current().is_some() || app.ui.recording.is_some();
    if !plain || at_once || app.session.active().is_none() {
        return false;
    }
    app.session.ask_link_update();
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    true
}

/// Runs `links.embed`, `links.update` or `links.updateChanged` with `p` from a menu, a shortcut or a toolbar,
/// which read their files off the UI thread → whether `id` is one of them.
pub(crate) fn run_menu_item(app: &mut VectorcraftApp, id: &str, p: &Value) -> bool {
    match id {
        "links.updateChanged" => return look_for_changes(app, p),
        "links.embed" => embed_from_menu(app, p.clone()),
        "links.update" => {
            let done = update_from_menu(app, p.clone());
            say_failure(app, done);
        }
        _ => return false,
    }
    true
}

/// The status bar's line `status` with the `warnings` of a command's reply after it.
pub(crate) fn with_warnings(status: String, reply: &Value) -> String {
    // Some warnings end with a period of their own, and so do some errors `status` ends with.
    let bare = |s: &str| s.strip_suffix('.').unwrap_or(s).to_string();
    let warnings = reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let warnings = warnings.map(bare).collect::<Vec<_>>().join(". ");
    if warnings.is_empty() { status } else { format!("{}. {warnings}", bare(&status)) }
}

/// Adds `sentence` to the message the status bar shows, which keeps its notes.
pub(crate) fn add_to_status(app: &mut VectorcraftApp, sentence: &str) {
    let status = with_warnings(app.ui.status.clone(), &json!({ "warnings": [sentence] }));
    let notes = app.ui.status_notes.take().filter(|(shown, _)| *shown == app.ui.status);
    crate::io::show_with_notes(app, status, notes.map(|(_, notes)| notes).unwrap_or_default());
}

/// `links.embed` with `p` from a menu, a shortcut or a toolbar: Embed Image without the counts. The
/// command shows what it warns of in the status bar.
pub(crate) fn embed_from_menu(app: &mut VectorcraftApp, p: Value) {
    let done = crate::placing::embed(app, p, |app, p| app.run("links.embed", p).map(drop));
    say_failure(app, done);
}

/// The status bar's line for `n` relinked images, naming the files `missed` that weren't found.
pub(crate) fn relinked_status_missed(n: usize, missed: &[&str]) -> String {
    if missed.is_empty() {
        relinked_status(n)
    } else {
        let (one, other) = ("Relinked {n} image; not in that folder: {names}", "Relinked {n} images; not in that folder: {names}");
        crate::i18n::msg_n(n as u64, one, other, &[("names", &missed.join(", "))])
    }
}

/// The ids of the selected image objects and placed documents (Relink's dialog).
pub(crate) fn selected_ids(app: &VectorcraftApp) -> Vec<u64> {
    selected_images(app)
}

/// Why a command that needs a file or folder can't ask for one.
pub(crate) const NO_PICKER: &str = "No file picker is available.";

/// Says why `r` failed in the status bar.
pub(crate) fn say_failure<T>(app: &mut VectorcraftApp, r: Result<T, String>) {
    if let Err(e) = r {
        app.status(e);
    }
}

/// Runs `then` with the path picked for the active document and reports picker failures in the
/// status bar. Cancellation is silent. Returns the pending reply if a picker opens, or
/// [`NO_PICKER`] if the request cannot open one.
fn ask(app: &mut VectorcraftApp, request: PickRequest, then: impl FnOnce(&mut VectorcraftApp, String) + 'static) -> Result<Value, String> {
    if !file_asks::can(app, request.kind) {
        return Err(NO_PICKER.into());
    }
    let history_restores = app.session.active().map(|document| document.history_restores);
    let asked = file_asks::ask_with_picker_failures(app, request, Owner::Document, move |app, picked| {
        if let Picked::Failed(why) = picked {
            return Err(why);
        }
        if let Some(path) = picked.first_path() {
            if app.session.active().map(|document| document.history_restores) != history_restores {
                return Err(tl!("Choose the command again after Undo, Redo or a canceled edit.").to_owned());
            }
            then(app, path.to_string_lossy().into_owned());
        }
        Ok(Value::Null)
    });
    if asked.is_null() { Err(NO_PICKER.into()) } else { Ok(asked) }
}

/// Replace images `ids` with a picked file (Control bar, Properties): it keeps its own aspect
/// ratio, fitted inside the old bounds (Placement Options: Fit), whatever their Placement Options
/// say. The file is read off the UI thread ([`crate::placing::relink`]), except in the browser.
pub(crate) fn replace(app: &mut VectorcraftApp, ids: Vec<u64>) {
    let request = vectorcraft_engine::cmd::fileio::place_filters().fold(PickRequest::open("links"), |r, (name, exts)| r.filter(name, exts));
    file_asks::ask(app, request, Owner::Document, move |app, picked| {
        if let Picked::Contents(files) = picked {
            if let Some((name, bytes)) = files.into_iter().next() {
                let result = app
                    .run("links.replaceEmbedded", json!({ "ids": ids, "dataBase64": vectorcraft_format::base64_encode(&bytes) }))
                    .map_err(|err| format!("{name}: {err}"));
                report(app, result, |v| replaced_status(v["replaced"].as_array().map_or(0, Vec::len)));
            }
        } else if let Some(path) = picked.first_path() {
            let p = json!({ "ids": ids, "path": path.to_string_lossy(), "preserve": "fit" });
            let done = crate::placing::relink_one(app, p, |app, p| {
                let r = app.run("links.relink", p);
                report(app, r, |v| replaced_status(v["relinked"].as_array().map_or(0, Vec::len)));
                Ok(())
            });
            say_failure(app, done);
        }
        Ok(Value::Null)
    });
}

fn replaced_status(n: usize) -> String {
    crate::i18n::msg_n(n as u64, "Replaced {n} image", "Replaced {n} images", &[])
}

/// Why Relink to Folder… has no file to look for.
pub(super) const NONE_MISSING: &str = "No linked file is missing";

/// Why Go To Link has no link to go to.
pub(crate) const NO_IMAGE: &str = "select an image, or pass id";

/// Why a command for linked files has none: no image is selected.
pub(super) const NO_LINK: &str = "select a linked image";

/// Why a command for linked files has none: the selected images are embedded.
pub(super) const EMBEDDED: &str = "select a linked image: an embedded one has no file";

/// Why a command for the selected rows has none: the Show option leaves out an image that is selected.
pub(super) const HIDDEN: &str = "the Links panel hides the selected image: choose Show All in its menu";

/// The linked rows of `f`, the rows of the `selected` images, or why there is none.
fn linked_rows(f: &Facts, selected: &[u64]) -> Result<Vec<u64>, String> {
    let linked = f.linked();
    if !linked.is_empty() {
        return Ok(linked);
    }
    let why = if selected.is_empty() {
        NO_LINK
    } else if f.rows.len() < selected.len() {
        HIDDEN
    } else {
        EMBEDDED
    };
    Err(why.into())
}

/// The params of `ui.findLinksInFolder` for the selected linked rows. The list is empty when no row the panel shows is
/// one of those, which asks for the missing files. When the panel has not drawn the document as it is now, the list has
/// the linked objects selected on the canvas.
fn find_in_folder_params(app: &VectorcraftApp) -> Value {
    let cache = &app.ui.links.cache;
    if cache.key.is_none() || cache.key != cache_key(app) {
        return json!({ "ids": crate::dialogs::find_links::selected_linked(app) });
    }
    json!({ "ids": Facts::of(&cache.list, &selected_links(app)).linked() })
}

/// The images and placed documents whose files are missing, whatever the panel shows.
fn missing_links(app: &mut VectorcraftApp) -> Vec<u64> {
    // Unlike the command, this doesn't read the plate files of DCS images.
    let list = app.session.links_view_list(&json!({ "show": "missing" })).unwrap_or_default();
    ids(&list["links"].as_array().into_iter().flatten().collect::<Vec<_>>(), |_| true)
}

/// Relink the images and placed documents in `ids` by name in the picked folder. If `ids` is empty,
/// look up which files are still missing after the folder is picked and relink those. An error, and no
/// question for a folder, when none is missing and when there is no folder picker. Returns the pending
/// reply of the picker.
pub(crate) fn relink_to_folder(app: &mut VectorcraftApp, ids: Vec<u64>) -> Result<Value, String> {
    // An image selected on the canvas can have no row here, and the command without ids takes that one.
    let all_missing = ids.is_empty();
    if all_missing && missing_links(app).is_empty() {
        return Err(NONE_MISSING.into());
    }
    ask(app, PickRequest::folder("links"), move |app, folder| {
        // A file can come back while the folder is picked.
        let ids = if all_missing { missing_links(app) } else { ids };
        if ids.is_empty() {
            app.status(NONE_MISSING);
            return;
        }
        let done = crate::placing::relink_one(app, json!({ "ids": ids, "folder": folder }), |app, p| {
            let r = app.run("links.relink", p);
            report(app, r, |v| {
                let missed: Vec<&str> = v["notFound"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                relinked_status_missed(v["relinked"].as_array().map_or(0, Vec::len), &missed)
            });
            Ok(())
        });
        say_failure(app, done);
    })
}

/// Select image `id` and scroll it into view; one outside the layer tree only says that it has no
/// place on the canvas. Returns the reply of `links.goTo`, whose `onCanvas` tells the two apart. The error
/// for an object that is no link is in the status bar too.
pub(crate) fn go_to(app: &mut VectorcraftApp, id: u64) -> Result<Value, String> {
    // The Home screen covers the document: the selection and the view it would change are not shown.
    if crate::menus::home_covers_document(app) {
        return Err(crate::toolbar::UNDER_HOME.to_string());
    }
    let r = app.run("links.goTo", json!({ "id": id }))?;
    if r["onCanvas"] == false {
        app.status("The link is inside a symbol, graph design, pattern or opacity mask and has no place on the canvas");
        return Ok(r);
    }
    let b: Vec<f64> = r["bounds"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
    if let (&[x0, y0, x1, y1], Some(v)) = (&b[..], app.view_mut()) {
        v.center = craft_geom::Point::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        v.fitted = true;
    }
    Ok(r)
}

/// Goes to link `id` or, if omitted, the first selected row, and returns the reply of [`go_to`]. An error under Home,
/// and when both the id and a selected row are absent.
fn go_to_row(app: &mut VectorcraftApp, id: Option<u64>) -> Result<Value, String> {
    if crate::menus::home_covers_document(app) {
        return Err(crate::toolbar::UNDER_HOME.to_string());
    }
    let id = match id {
        Some(id) => id,
        None => {
            let rows = rows_for_command(app)?;
            let selected = selected_links(app);
            let first = Facts::of(&rows.list, &selected).all().first().copied();
            first.ok_or(if selected.is_empty() { NO_IMAGE } else { HIDDEN })?
        }
    };
    go_to(app, id)
}

/// Writes image `id` to a picked file and links it there on desktop. On the web, downloads a copy
/// and leaves the image embedded.
pub(crate) fn unembed(app: &mut VectorcraftApp, id: u64, name: &str) -> Result<Value, String> {
    if app.services.download.is_some() {
        return download(app, id).map(|()| Value::Null);
    }
    ask_unembed(app, id, PickRequest::save("links").file_name(name))
}

/// The web's Unembed: downloads embedded image `id`, which stays embedded.
fn download(app: &mut VectorcraftApp, id: u64) -> Result<(), String> {
    let v = app.session.execute("links.unembed", &json!({ "id": id })).map_err(|e| e.to_string())?;
    let (Some(name), Some(bytes)) = (v["name"].as_str(), v["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode)) else {
        return Err("the image's data can't be read".into());
    };
    // A download that can't start is said like any file that can't be written.
    crate::io::write_reporting(app, name, &bytes)
}

/// Asks `request`'s save panel where to write embedded image `id`, and unembeds it there. In the
/// document portal, which takes only the name answered, a name without an extension opens the panel
/// again with the stored format's extension added, in the answer's folder. Elsewhere, a question
/// asks before the file with the extension added replaces one that is there.
fn ask_unembed(app: &mut VectorcraftApp, id: u64, request: PickRequest) -> Result<Value, String> {
    ask(app, request, move |app, path| {
        let written = vectorcraft_engine::cmd::links::unembed_path(&app.session, id, &path);
        let written = written.unwrap_or_else(|| path.clone());
        if let Some((name, folder)) = crate::io::save::portal_ask_again(app, &path, &written) {
            let mut request = PickRequest::save("links").file_name(name);
            if let Some(folder) = folder {
                request = request.directory(folder);
            }
            let asked = ask_unembed(app, id, request);
            return say_failure(app, asked);
        }
        // The id names the image only in this document, and not after a revert or an undo brought
        // other art back.
        let document = |app: &VectorcraftApp| app.session.active().map(|st| (st.uid, st.reverts, st.history_restores));
        let asked_in = document(app);
        let source = app.session.active().and_then(|st| vectorcraft_engine::cmd::fileio::lossy_source(st, &Value::Null));
        // The command gets the name as typed and adds the extension of the stored format itself.
        let r = crate::io::save::replaces_unasked(app, &path.clone(), &written, move |app, confirmed| {
            let write = move |app: &mut VectorcraftApp, confirmed: &str| {
                if let Some((uid, reverts, _)) = asked_in {
                    file_asks::return_to(app, (uid, reverts)).map_err(|why| tl!(&why).to_owned())?;
                }
                if document(app) != asked_in {
                    return Err(tl!("Choose the command again after Undo, Redo or a canceled edit.").to_owned());
                }
                // An image replaced by one of another format meanwhile would write another file.
                if vectorcraft_engine::cmd::links::unembed_path(&app.session, id, &path).is_some_and(|now| now != confirmed) {
                    return Err("The image changed: choose Unembed again".into());
                }
                app.run("links.unembed", json!({ "id": id, "path": path }))
            };
            crate::io::save::write_asking_for_source(app, confirmed, source, write, |app, _, v| {
                report(app, Ok(v), |v| format!("Unembedded to {}", v["path"].as_str().unwrap_or_default()));
                Ok(Value::Null)
            })
        });
        say_failure(app, r);
    })
}

/// Whether Unembed… can act on `embedded` selected embedded images: one goes to a picked file,
/// several to a picked folder (the web downloads each one).
pub(crate) fn can_unembed(app: &VectorcraftApp, embedded: usize) -> bool {
    match embedded {
        0 => false,
        1 => true,
        _ => app.services.download.is_some() || file_asks::can(app, PickKind::Folder),
    }
}

/// Orders `ids` as the rows of the panel ([`rows_for_command`]) when each one has a row. Otherwise uses
/// the layer tree from the top down, then objects outside it in stored order, including brush art, then
/// any remaining IDs in input order.
fn links_in_row_order(app: &mut VectorcraftApp, mut ids: Vec<u64>) -> Vec<u64> {
    if ids.len() < 2 {
        return ids;
    }
    if let Ok(rows) = rows_for_command(app)
        && ids.iter().all(|id| rows.row_indices.contains_key(id))
    {
        ids.sort_unstable_by_key(|id| rows.row_indices[id]);
        ids.dedup();
        return ids;
    }
    let Some(st) = app.session.active() else { return vec![] };
    let mut remaining: HashSet<_> = ids.iter().copied().collect();
    let (mut layers, mut stored) = (vec![], vec![]);
    st.doc.visit_stored_arcs(|n, place| {
        if is_link(n) && remaining.remove(&n.id.0) {
            if place.in_layers() {
                layers.push(n.id.0);
            } else {
                stored.push(n.id.0);
            }
        }
    });
    if !remaining.is_empty()
        && let Some(d) = with_stored_brush_art(&st.doc)
    {
        d.visit_stored_arcs(|n, _| {
            if is_link(n) && remaining.remove(&n.id.0) {
                stored.push(n.id.0);
            }
        });
    }
    layers.reverse();
    layers.extend(stored);
    layers.extend(ids.into_iter().filter(|id| remaining.remove(id)));
    layers
}

/// Writes the embedded images in `ids` order. Without `ids`, the selected embedded images go in
/// the order [`links_in_row_order`] gives. In a picked folder, the first of two images with the
/// same file name is offered the plain name.
fn unembed_requested(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let Some(given) = p.get("ids") else {
        let embedded = embedded_images(app, &selected_links(app));
        return unembed_images(app, embedded, true);
    };
    let ids = given
        .as_array()
        .and_then(|ids| ids.iter().map(Value::as_u64).collect::<Option<Vec<_>>>())
        .ok_or_else(|| format!("`ids` must be an array of object ids, not {given}"))?;
    let embedded = embedded_images(app, &ids);
    // The filtered list preserves order, so the first mismatch identifies the first invalid object.
    let mut found = embedded.iter().map(|(id, _)| *id);
    let mut seen = HashSet::new();
    for id in ids {
        if found.next() != Some(id) {
            return Err(format!("object {id} is not an embedded image"));
        }
        if !seen.insert(id) {
            return Err(format!("embedded image {id} is listed more than once"));
        }
    }
    unembed_images(app, embedded, false)
}

/// Finds the embedded images among `selected` in input order and pairs each ID with its name.
fn embedded_images(app: &VectorcraftApp, selected: &[u64]) -> Vec<(u64, String)> {
    let Some(st) = app.session.active() else { return vec![] };
    map_selected_objects(&st.doc, selected, |id, node| {
        matches!(&node.kind, vectorcraft_doc::NodeKind::Image(im) if im.link.is_none()).then(|| (id, node.display_name()))
    })
}

/// Uses the stored name for a single image. For several images, applies row ordering if
/// `order_by_row` is true and otherwise preserves the caller's order.
fn unembed_images(app: &mut VectorcraftApp, embedded: Vec<(u64, String)>, order_by_row: bool) -> Result<Value, String> {
    match embedded.as_slice() {
        [] => Err("select an embedded image to unembed".into()),
        [(id, name)] => unembed(app, *id, name),
        _ => {
            let ids = embedded.into_iter().map(|(id, _)| id).collect();
            let ids = if order_by_row { links_in_row_order(app, ids) } else { ids };
            unembed_several(app, ids)
        }
    }
}

/// Write embedded images `ids` to new files in a picked folder and link each one to its file, in
/// one undo step (the web downloads each one and links none). A download that fails does not stop
/// the others: the error counts the failed ones and gives the first one's reason.
pub(crate) fn unembed_several(app: &mut VectorcraftApp, ids: Vec<u64>) -> Result<Value, String> {
    if app.services.download.is_some() {
        let all = ids.len();
        let failures: Vec<String> = ids.into_iter().filter_map(|id| download(app, id).err()).collect();
        return match failures.first() {
            None => Ok(Value::Null),
            Some(first) => Err(format!("{} of {all} images were not downloaded: {first}", failures.len())),
        };
    }
    ask(app, PickRequest::folder("links"), move |app, folder| {
        let r = app.run("links.unembed", json!({ "ids": ids, "folder": folder }));
        report(app, r, |v| {
            let n = v["unembedded"].as_array().map_or(0, Vec::len);
            crate::i18n::msg_n(n as u64, "Unembedded {n} image to {folder}", "Unembedded {n} images to {folder}", &[("folder", &folder)])
        });
    })
}

/// The UI commands `links.editOriginal` (open the linked file in its app) and `links.reveal`
/// (show it in its folder) take a non-negative integer image `id`. A missing or null `id` uses
/// the selected linked image. Both return `{path}` where the file was found, which can differ
/// from the path the document stores. `links.editOriginal` of a linked library graphic adds the
/// `warnings` of opening the graphic when there are any.
pub(crate) fn open_file(app: &mut VectorcraftApp, p: &Value, reveal: bool) -> Result<Value, String> {
    let id = match p.get("id") {
        None | Some(Value::Null) => {
            let list = app.session.links_view_list(&json!({})).map_err(|e| e.to_string())?;
            ids(&selected_rows(&list, &selected_images(app)), |r| r["linked"] == true).first().copied()
        }
        Some(value) => Some(value.as_u64().ok_or_else(|| format!("`id` is {value}, expected a non-negative integer object id"))?),
    };
    let Some(id) = id else {
        return Err(if selected_images(app).is_empty() { NO_LINK } else { EMBEDDED }.into());
    };
    let info = app.session.links_view_info(&json!({ "id": id })).map_err(|e| e.to_string())?;
    if info["status"] == "embedded" {
        return Err(EMBEDDED.into());
    }
    // A file that is there and can't be read is missing too. The panel's status can be from before that.
    let found = info["id"].as_u64().filter(|_| info["status"] != "missing").and_then(|id| app.session.readable_linked_file(id));
    let Some(path) = found else {
        // Link Info leaves out a path that the caller may not be shown.
        let name = info["path"].as_str().or_else(|| info["fileName"].as_str()).unwrap_or_default();
        return Err(format!("{name} can't be found: relink it first"));
    };
    // A placed document's file opens here, in a new tab: saving it updates this document.
    if !reveal && info["document"] == true {
        // The file of a linked library graphic is written from the library: the graphic opens, and saving
        // it writes both.
        if let Some(graphic) = app.session.linked_graphic(&path).map_err(|e| e.to_string())? {
            let opened = app.run("library.editGraphic", json!({ "library": graphic.library, "item": graphic.item }));
            let opened = opened.map_err(|e| graphic.warning.as_ref().map_or(e.clone(), |warning| format!("{e}; {warning}")))?;
            // As the Libraries panel's Edit asks about missing links and fonts.
            if !opened["missingLinks"].is_null() {
                crate::io::opened(app, &opened);
            }
            let mut warnings: Vec<&str> = opened["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if let Some(warning) = &graphic.warning {
                warnings.push(warning);
                app.status_with_command_warnings(&warnings);
            }
            return Ok(if warnings.is_empty() { json!({ "path": path }) } else { json!({ "path": path, "warnings": warnings }) });
        }
        let opened = app.run("document.open", json!({ "path": path }))?;
        // Its missing fonts are asked about as for a document opened with File › Open.
        crate::dialogs::missing_fonts::after_open(app, &opened);
        return Ok(json!({ "path": path }));
    }
    if reveal {
        crate::io::reveal_path(app, "links.reveal", &path)?;
    } else {
        app.refuse_automation("links.editOriginal")?;
        openable_original(&path)?;
        crate::io::open_original(app, "links.editOriginal", &path)?;
    }
    Ok(json!({ "path": path }))
}

/// The UI command `links.copyInfo {ids?}` (the panel menu's Copy Info): copy the file names of
/// images and placed documents `ids` (default: the selected rows, [`selected_rows_of_app`], in the
/// order `links.list` gives them; `null` counts as left out) to the clipboard, one per line in that
/// order → `{text, names}`. An embedded image gives the name its row shows.
pub(crate) fn copy_info(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let key = "ids";
    let given = match p.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for (index, value) in a.iter().enumerate() {
                out.push(value.as_u64().ok_or_else(|| format!("`{key}` entry {index} is {value}, not a non-negative integer object id"))?);
            }
            Some(out)
        }
        Some(_) => return Err(format!("{key} must be an array of non-negative integer object ids")),
    };
    let list = app.session.execute("links.list", &json!({})).map_err(|e| e.to_string())?;
    let rows: Vec<&Value> = list["links"].as_array().into_iter().flatten().collect();
    let wanted = match given {
        Some(wanted) => wanted,
        None => {
            let sel = selected_rows_of_app(app);
            ids(&rows, |r| r["id"].as_u64().is_some_and(|id| sel.contains(&id)))
        }
    };
    let by_id: HashMap<u64, &str> = rows.iter().filter_map(|r| Some((r["id"].as_u64()?, r["name"].as_str().unwrap_or_default()))).collect();
    let mut names = Vec::with_capacity(wanted.len());
    for id in &wanted {
        let name = by_id.get(id).ok_or_else(|| format!("object {} is not an image or a linked file", *id))?;
        names.push((*name).to_string());
    }
    if names.is_empty() {
        return Err("select the images, or pass ids".into());
    }
    let text = names.join("\n");
    app.clipboard_out = Some(text.clone());
    app.status("Copied the link info");
    Ok(json!({ "text": text, "names": names }))
}

/// Whether Edit Original may hand `path` to the system's default app: a regular file (after
/// following links) whose name, and the name it links to, have the extension of a format
/// VectorCraft reads. Anything else (a folder or app bundle, a script, a shortcut) is refused.
pub(crate) fn openable_original(path: &str) -> Result<(), String> {
    let readable = |p: &std::path::Path| {
        let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        use vectorcraft_engine::cmd::fileio::{FORMATS, read_extensions};
        !ext.is_empty() && FORMATS.iter().any(|f| f.read && read_extensions(f).contains(&ext.as_str()))
    };
    let name = std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    let real = std::fs::canonicalize(path).map_err(|e| format!("can't open “{name}”: {e}"))?;
    if !real.is_file() {
        return Err(format!("“{name}” is not a file"));
    }
    if !readable(std::path::Path::new(path)) || !readable(&real) {
        return Err(format!("Edit Original opens image and document files only; “{name}” is not one"));
    }
    Ok(())
}

/// The tooltip of row `r`. A row outside the layer tree also names where it is stored
/// (`links.list`'s `owner`): the symbol, graph design, pattern or brush whose art holds it, and the
/// object whose opacity mask holds it, by `mask` (that object's name) or else by its id.
pub(super) fn status_tip(r: &Value, mask: Option<String>) -> String {
    let mut lines = vec![file_tip(r)];
    lines.extend(owner_lines(&r["owner"], mask));
    lines.join("\n")
}

/// Where an image outside the layer tree is stored, by its row's `owner` ([`status_tip`]): the art that holds it, then
/// the object whose opacity mask holds it. Empty without an `owner`.
pub(crate) fn owner_lines(owner: &Value, mask: Option<String>) -> Vec<String> {
    let name = owner["name"].as_str().unwrap_or_default();
    let art = match owner["kind"].as_str() {
        Some("symbol") => Some(tl!("Symbols")),
        Some("graphDesign") => Some(tl!("Graph Design")),
        Some("pattern") => Some(tl!("Pattern")),
        Some("brush") => Some(tl!("Brushes")),
        _ => None,
    };
    let art = art.map(|kind| format!("{} {name}", crate::i18n::colon(kind)));
    let mask = owner["maskOf"].as_u64().map(|id| format!("{} {}", crate::i18n::colon(tl!("Opacity Mask")), mask.unwrap_or_else(|| id.to_string())));
    art.into_iter().chain(mask).collect()
}

/// The file, status and notes part of [`status_tip`].
fn file_tip(r: &Value) -> String {
    let path = r["found"].as_str().or(r["path"].as_str()).unwrap_or_default();
    let tip = match r["status"].as_str().unwrap_or_default() {
        "missing" => crate::i18n::fmt(tl!("Missing: {path}"), &[("path", path)]),
        "modified" => crate::i18n::fmt(tl!("Modified since it was read: {path}"), &[("path", path)]),
        "embedded" => tl!("Embedded").into(),
        _ => format!("{} {path}", crate::i18n::colon(tl!("Linked"))),
    };
    let tip = if r["dcsTransparency"] == true {
        format!("{tip}\n{}", tl!("Transparent, or overlaps transparent objects: check its separations"))
    } else {
        tip
    };
    // An image shown at reduced size or too large to draw (`links.list`'s note).
    match r["note"].as_str() {
        Some(note) => format!("{tip}\n{}", crate::i18n::msg(note)),
        None => tip,
    }
}

/// The name of the object whose opacity mask holds row `r`'s image, by the layer tree's index or
/// from the cache: no walk of the stored art each frame.
fn mask_name(app: &VectorcraftApp, doc: &vectorcraft_doc::Document, cache: &Cache, r: &Value) -> Option<String> {
    let m = r["owner"]["maskOf"].as_u64()?;
    let n = doc.node(NodeId(m)).or_else(|| cache.nested_node(m).map(|n| &**n))?;
    Some(super::layers::shown_name(app, n, crate::i18n::current()))
}

/// The icon of a row's status mark.
fn status_icon(status: &str) -> &'static str {
    match status {
        "missing" => "dc-help",
        "modified" => "warning",
        "embedded" => "image",
        _ => "link",
    }
}

/// The rows the list selected, as the canvas selection and the rows picked in the panel: the
/// canvas can't select a row outside the layer tree, and a pick without Ctrl/Cmd replaces both
/// kinds of selection.
fn apply_selection(app: &mut VectorcraftApp, rows: &[Value], items: Vec<u64>) {
    let outside = |id: &u64| rows.iter().any(|r| r["id"].as_u64() == Some(*id) && nested_row(r));
    let (nested, canvas): (Vec<u64>, Vec<u64>) = items.into_iter().partition(outside);
    app.run("select.set", json!({ "ids": canvas })).ok();
    set_nested_picks(app, nested);
}

/// What the selected rows allow, for the footer, the row menu and the panel menu alike.
struct Facts<'a> {
    rows: Vec<&'a Value>,
    /// Some image in the whole document is missing (not only in the selection).
    missing_any: bool,
}

impl<'a> Facts<'a> {
    fn of(list: &'a Value, selected: &[u64]) -> Self {
        Facts { rows: selected_rows(list, selected), missing_any: list["missing"].as_u64().unwrap_or(0) > 0 }
    }

    fn all(&self) -> Vec<u64> {
        ids(&self.rows, |_| true)
    }

    fn linked(&self) -> Vec<u64> {
        ids(&self.rows, |r| r["linked"] == true)
    }

    /// The linked rows Embed and Break Link can act on: images placed from DCS files stay linked,
    /// as `links.embed` refuses them.
    fn embeddable(&self) -> Vec<u64> {
        ids(&self.rows, |r| r["linked"] == true && r["format"] != "DCS")
    }

    fn modified(&self) -> Vec<u64> {
        ids(&self.rows, is_modified)
    }

    fn embedded(&self) -> Vec<u64> {
        ids(&self.rows, |r| status_is(r, "embedded"))
    }

    /// The first linked row whose file is there, for Edit Original and Show in Folder.
    fn file_row(&self) -> Value {
        match ids(&self.rows, |r| r["linked"] == true && !status_is(r, "missing")).first() {
            Some(id) => json!({ "id": id }),
            None => json!({}),
        }
    }
}

/// Is row `r` an object of the layer tree, which Go To can show on the canvas?
fn in_canvas(app: &VectorcraftApp, r: &Value) -> bool {
    !nested_row(r) && r["id"].as_u64().is_some_and(|id| app.session.active().is_some_and(|st| st.doc.node(NodeId(id)).is_some()))
}

/// Whether `act` can run on the selected rows; `row` is the row a menu opened on, which Go To
/// needs on the canvas.
fn can(app: &VectorcraftApp, act: Act, f: &Facts, row: Option<&Value>) -> bool {
    let any = !f.rows.is_empty();
    let editable = f.rows.iter().any(|r| r["linked"] == true && !status_is(r, "missing"));
    match act {
        Act::Relink => any && crate::dialogs::relink::can_ask(app),
        Act::RelinkToFolder => (any || f.missing_any) && file_asks::can(app, PickKind::Folder),
        Act::FindInFolder => (!f.linked().is_empty() || f.missing_any) && file_asks::can(app, PickKind::Folder),
        Act::GoTo => !crate::menus::home_covers_document(app) && row.map_or(f.rows.len() == 1, |r| in_canvas(app, r)),
        Act::Update => !f.modified().is_empty(),
        Act::Edit => editable && !crate::menus::home_covers_document(app),
        Act::Reveal => editable,
        Act::Embed | Act::BreakLink => !f.embeddable().is_empty(),
        Act::Unembed => can_unembed(app, f.embedded().len()),
        Act::Placement | Act::CopyInfo => any,
    }
}

/// Whether the panel's Edit Original can act on the selected rows of `list`.
#[cfg(test)]
pub(crate) fn can_edit_original(app: &VectorcraftApp, list: &Value) -> bool {
    can(app, Act::Edit, &Facts::of(list, &selected_links(app)), None)
}

/// Whether the panel's Go To Link can act on the selected rows of `list`.
#[cfg(test)]
pub(crate) fn can_go_to(app: &VectorcraftApp, list: &Value) -> bool {
    can(app, Act::GoTo, &Facts::of(list, &selected_links(app)), None)
}

/// Runs `act` on the selected rows ([`rows_for_command`]); `target` is the row a menu opened on, which Go
/// To, Edit Original and Show in Folder use when it is the one they can act on. Returns the reply of the
/// command of the panel that does the same, and why Relink to Folder, Go To, Update, Embed or Unembed
/// did not act.
fn act(app: &mut VectorcraftApp, act: Act, target: Option<u64>) -> Result<Value, String> {
    let rows = rows_for_command(app)?;
    let selected = selected_links(app);
    let f = Facts::of(&rows.list, &selected);
    let file_arg =
        || match target.filter(|id| f.rows.iter().any(|r| r["id"].as_u64() == Some(*id) && r["linked"] == true && !status_is(r, "missing"))) {
            Some(id) => json!({ "id": id }),
            None => f.file_row(),
        };
    match act {
        Act::Relink => crate::menus::invoke(app, "ui.relinkDialog", json!({ "ids": f.all() })),
        Act::RelinkToFolder => return relink_to_folder(app, f.all()),
        Act::FindInFolder => {
            let params = find_in_folder_params(app);
            crate::menus::invoke(app, "ui.findLinksInFolder", params);
        }
        Act::GoTo => return go_to_row(app, target),
        // A row tells of a change to its file only once the file was compared, so the command compares it.
        Act::Update => return start_update(app, json!({ "ids": linked_rows(&f, &selected)?, "changedOnly": true })),
        Act::Edit => crate::menus::invoke(app, "links.editOriginal", file_arg()),
        Act::Reveal => crate::menus::invoke(app, "links.reveal", file_arg()),
        Act::Embed => {
            let linked = linked_rows(&f, &selected)?;
            let embeddable = f.embeddable();
            // With no other row, the command says why the images placed from DCS files stay linked.
            return start_embed(app, if embeddable.is_empty() { linked } else { embeddable });
        }
        Act::BreakLink => break_link(app, f.embeddable()),
        Act::Unembed => {
            let embedded = embedded_images(app, &ids(&f.rows, |r| status_is(r, "embedded")));
            return unembed_images(app, embedded, false);
        }
        Act::Placement => crate::menus::invoke(app, "ui.placementOptionsDialog", json!({ "ids": f.all() })),
        Act::CopyInfo => crate::menus::invoke(app, "links.copyInfo", json!({ "ids": f.all() })),
    }
    Ok(Value::Null)
}

/// The Links panel: the images as a list with a footer of link actions and the Link Info section.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    drop_stale_picks(app);
    let uid = app.session.active().map(|st| st.uid);
    if app.ui.links.menu.is_some_and(|(document, _)| Some(document) != uid) {
        app.ui.links.menu = None;
    }
    let Some(mut cache) = cached(app, ui.ctx()) else {
        Panel::new(tl!("Links")).show(ui, |ui, _| {
            Text::new(tl!("No document")).shade(Shade::Muted).show(ui);
        });
        return;
    };
    let reveal = super::take_request(ui, &mut app.ui.links.show).filter(|(doc, _)| Some(*doc) == uid).map(|(_, id)| id);
    // A Show filter that leaves the requested row out goes back to Show All.
    if reveal.is_some_and(|id| app.ui.links.options.show != "all" && cache.row(id).is_none()) {
        app.ui.links.options.show = "all";
        let Some(all) = cached(app, ui.ctx()) else { return };
        cache = all;
    }
    let Some(doc) = app.session.active().map(|st| st.doc.clone()) else { return };
    let o = app.ui.links.options.clone();
    let selected = selected_links(app);
    let mut selection = std::mem::take(&mut app.ui.links.selection);
    selection.items = selected.clone();
    let open_menu = app.ui.links.menu.map(|(_, row)| row);
    let units = app.session.general_unit();

    let view: &VectorcraftApp = app;
    let facts = Facts::of(&cache.list, &selected);
    let row_ids = &cache.row_ids;
    let thumbs = super::layers::link_thumbnails(ui.ctx());
    let nodes = super::layers::NodeThumbs::new(&doc, |id| cache.row_node(&doc, id));
    let nodes = crate::ink_retry::InkRetry::new(ui.ctx(), super::layers::LINK_THUMBS, &nodes);
    let (thumbs, nodes) = (&thumbs, &nodes);
    let ppp = ui.ctx().pixels_per_point();

    let mut footer_pick = None;
    let (mut activated, mut menu_for, mut row_act, mut info_reveal) = (None, None, None, None);
    let mut info_copy = None;
    // Link Info scrolls in at most half the panel's height, so its first rows and the footer's buttons stay in view in
    // a short panel.
    let info_room = ui.available_height() / 2.0;
    Panel::new(tl!("Links"))
        .collection_body()
        .footer(|ui, _| {
            Stack::new().fill_width().show(ui, |ui, _| {
                if o.info {
                    Stack::new().fill_width().scroll(Scroll::vertical()).room_height(info_room).show(ui, |ui, _| {
                        info_reveal = link_info(ui, view, cache.info.as_ref().map(|(id, i)| (*id, i)), units, &mut info_copy);
                    });
                }
                let info = FooterAction::new(IconId::new(if o.info { "chevron-down" } else { "chevron-right" }), tl!("Show Link Info"));
                let actions = std::iter::once(info).chain(
                    FOOTER.iter().map(|(a, icon, label)| FooterAction::new(IconId::new(icon), tl!(label)).enabled(can(view, *a, &facts, None))),
                );
                footer_pick = FooterBar::actions(actions).at_start(1).show_footer(ui).picked;
            });
        })
        .show(ui, |ui, _| {
            // With no rows the body says how to bring an image in, as the other panels' empty states do;
            // under a Show filter the document can still hold images that the filter hides.
            if row_ids.is_empty() {
                let (title, detail) = if o.show == "all" {
                    (tl!("No images"), tl!("File › Place… brings in an image, linked or embedded."))
                } else {
                    (tl!("No matching images"), tl!("Nothing matches the Show filter."))
                };
                super::empty_state(ui, "link", title, detail);
                return;
            }
            let mut list = List::<u64>::new(tl!("Links")).selection(Bind::bound(&mut selection)).row_menu();
            if let Some(id) = reveal {
                list = list.reveal(id);
            }
            let out = list.show_items(ui, &keyed(row_ids, |id| *id), &mut |id, _| {
                let Some(r) = cache.row(*id) else { return ListRow::spacer() };
                let name = r["name"].as_str().unwrap_or_default();
                let tip = status_tip(r, mask_name(view, &doc, &cache, r));
                let node = NodeId(*id);
                let mut row = ListRow::new(name.to_string()).thumb(o.thumb, move |cx, rect| {
                    let request = craft::ui::primitives::ThumbRequest::for_cell(rect.width(), ppp);
                    let shown = thumbs
                        .state(
                            cx.painter.ctx(),
                            nodes,
                            &super::layers::NodeThumb { uid: uid.unwrap_or_default(), node },
                            &request,
                            craft::host::queue::Priority::VISIBLE,
                        )
                        .shown();
                    if let Some(texture) = shown {
                        cx.picture(texture.id, rect, texture.uv(), 0.0);
                    }
                });
                if let Some(page) = r["page"].as_u64() {
                    row = row.trailing_named(page.to_string(), format!("{} {page}", crate::i18n::colon(tl!("Page"))));
                }
                if r["dcsTransparency"] == true {
                    row = row.trailing_icon(IconId::new("warning"), tip.clone());
                }
                row.trailing_icon(IconId::new(status_icon(r["status"].as_str().unwrap_or_default())), tip)
            });
            crate::graphics::note_drawing(ui.ctx(), out.response.id);
            for event in out.events {
                match event {
                    CollectionEvent::Activate(id) => activated = Some(id),
                    CollectionEvent::ContextMenu(request) => menu_for = Some(request.key),
                    _ => {}
                }
            }
            if let Some(r) = menu_for.or(open_menu).and_then(|id| cache.row(id)) {
                row_act = show_row_menu(ui, &out.response, view, &facts, r);
            }
        });

    app.ui.links.selection = selection;
    if app.ui.links.selection.items != selected {
        let items = app.ui.links.selection.items.clone();
        apply_selection(app, rows_of(&cache), items);
    }
    if let Some(row) = menu_for {
        app.ui.links.menu = uid.map(|document| (document, row));
    }
    if let Some(id) = activated {
        go_to(app, id).ok();
    }
    if let Some(text) = info_copy {
        app.clipboard_out = Some(text);
        app.status("Copied the value");
    }
    if let Some(id) = info_reveal {
        crate::menus::invoke(app, "links.reveal", json!({ "id": id }));
    }
    match footer_pick {
        Some(0) => app.ui.links.options.info = !o.info,
        Some(i) => {
            if let Some((a, ..)) = FOOTER.get(i - 1) {
                let done = act(app, *a, None);
                say_failure(app, done);
            }
        }
        None => {}
    }
    if let Some((a, id)) = row_act {
        app.ui.links.menu = None;
        if app.session.active().map(|st| st.uid) == uid {
            let done = act(app, a, Some(id));
            say_failure(app, done);
        }
    }
}

/// The rows of the cached list.
fn rows_of(cache: &Cache) -> &[Value] {
    cache.list["links"].as_array().map_or(&[], Vec::as_slice)
}

/// The context menu of row `r`, hanging from `opener`: the link actions for the selected rows,
/// and Embed Image or Unembed… by what the row is. Returns the action chosen with the row.
fn show_row_menu(ui: &mut Ui, opener: &egui::Response, app: &VectorcraftApp, f: &Facts, r: &Value) -> Option<(Act, u64)> {
    let id = r["id"].as_u64()?;
    let last = if status_is(r, "embedded") { (Act::Unembed, "Unembed…") } else { (Act::Embed, "Embed Image") };
    let items = [
        (Act::Relink, "Relink…"),
        (Act::GoTo, "Go To Link"),
        (Act::Update, "Update Link"),
        (Act::Edit, "Edit Original"),
        (Act::Reveal, "Show in Folder"),
        last,
    ];
    let shown = Menu::context(tl!("Link"), opener).show(ui, |ui, _| {
        let mut ran = None;
        for (a, label) in items {
            if MenuItem::new(tl!(label)).enabled(can(app, a, f, Some(r))).show(ui).ran {
                ran = Some(a);
            }
        }
        ran
    });
    shown.inner.flatten().map(|a| (a, id))
}

/// Break Link (`links.embed`) of `ids`: images keep their files' pixels, placed documents become
/// editable copies of their art. Files of images that show their preview are read first, off the UI
/// thread, and the images Color Settings' policies change are converted there ([`crate::placing::embed`]).
pub(crate) fn break_link(app: &mut VectorcraftApp, ids: Vec<u64>) {
    let done = crate::placing::embed(app, json!({ "ids": ids }), break_link_of);
    say_failure(app, done);
}

/// Run `links.embed` with `p` and report it as Break Link.
fn break_link_of(app: &mut VectorcraftApp, p: Value) -> Result<(), String> {
    // test-lint: allow link-on-ui placing::embed runs it
    let v = app.run("links.embed", p)?;
    let clip_groups = embedded_clip_groups(app, &v);
    report(app, Ok(v), |v| {
        let missing = v["missing"].as_array().map_or(0, Vec::len);
        let n = v["embedded"].as_array().map_or(0, Vec::len);
        if missing == 0 && clip_groups {
            crate::i18n::msg_n(
                n as u64,
                "Broke {n} link; placed art is in a clip group: double-click it to edit its contents, or use Object › Clipping Mask › Release",
                "Broke {n} links; placed art is in clip groups: double-click one to edit its contents, or use Object › Clipping Mask › Release",
                &[],
            )
        } else if missing == 0 {
            crate::i18n::msg_n(n as u64, "Broke {n} link", "Broke {n} links", &[])
        } else if clip_groups {
            crate::i18n::msg_n(
                n as u64,
                "Broke {n} link; {missing} can't be read: relink or update them first; placed art is in a clip group: double-click it to edit its contents, or use Object › Clipping Mask › Release",
                "Broke {n} links; {missing} can't be read: relink or update them first; placed art is in clip groups: double-click one to edit its contents, or use Object › Clipping Mask › Release",
                &[("missing", &missing.to_string())],
            )
        } else {
            crate::i18n::msg_n(
                n as u64,
                "Broke {n} link; {missing} can't be read: relink or update them first",
                "Broke {n} links; {missing} can't be read: relink or update them first",
                &[("missing", &missing.to_string())],
            )
        }
    });
    Ok(())
}

/// Embed images and placed documents `ids` (`links.embed`). The status names them images while
/// none is a placed document, and linked files otherwise. Files of images that show their preview are
/// read first, off the UI thread, and the images Color Settings' policies change are converted there
/// ([`crate::placing::embed`]).
pub(crate) fn embed_images(app: &mut VectorcraftApp, ids: Vec<u64>) {
    let done = start_embed(app, ids);
    say_failure(app, done);
}

/// [`embed_images`] → `{background: true, status}` while the images are read or converted off the UI thread,
/// and null when they were embedded at once. An error when the command ran at once and failed.
fn start_embed(app: &mut VectorcraftApp, ids: Vec<u64>) -> Result<Value, String> {
    crate::placing::embed(app, json!({ "ids": ids }), move |app, p| embed_images_of(app, &ids, p))
}

/// Run `links.embed` with `p`, which embeds `ids`, and report it as Embed Image.
fn embed_images_of(app: &mut VectorcraftApp, ids: &[u64], p: Value) -> Result<(), String> {
    let documents = app.session.active().is_some_and(|st| {
        ids.iter().any(|id| st.doc.node(vectorcraft_doc::NodeId(*id)).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::PlacedDocument(_))))
    });
    // test-lint: allow link-on-ui placing::embed runs it
    let v = app.run("links.embed", p)?;
    let clip_groups = embedded_clip_groups(app, &v);
    report(app, Ok(v), |v| {
        let missing = v["missing"].as_array().map_or(0, Vec::len);
        let n = v["embedded"].as_array().map_or(0, Vec::len);
        if documents {
            if missing == 0 && clip_groups {
                crate::i18n::msg_n(
                    n as u64,
                    "Embedded {n} linked file; placed art is in a clip group: double-click it to edit its contents, or use Object › Clipping Mask › Release",
                    "Embedded {n} linked files; placed art is in clip groups: double-click one to edit its contents, or use Object › Clipping Mask › Release",
                    &[],
                )
            } else if missing == 0 {
                crate::i18n::msg_n(n as u64, "Embedded {n} linked file", "Embedded {n} linked files", &[])
            } else if clip_groups {
                crate::i18n::msg_n(
                    n as u64,
                    "Embedded {n} linked file; {missing} missing: relink or update them first; placed art is in a clip group: double-click it to edit its contents, or use Object › Clipping Mask › Release",
                    "Embedded {n} linked files; {missing} missing: relink or update them first; placed art is in clip groups: double-click one to edit its contents, or use Object › Clipping Mask › Release",
                    &[("missing", &missing.to_string())],
                )
            } else {
                crate::i18n::msg_n(
                    n as u64,
                    "Embedded {n} linked file; {missing} missing: relink or update them first",
                    "Embedded {n} linked files; {missing} missing: relink or update them first",
                    &[("missing", &missing.to_string())],
                )
            }
        } else if missing == 0 {
            crate::i18n::msg_n(n as u64, "Embedded {n} image", "Embedded {n} images", &[])
        } else {
            crate::i18n::msg_n(
                n as u64,
                "Embedded {n} image; {missing} missing: relink them first",
                "Embedded {n} images; {missing} missing: relink them first",
                &[("missing", &missing.to_string())],
            )
        }
    });
    Ok(())
}

/// Did `links.embed` reply `v` turn a placed document of the active document into a clip group the
/// user can edit ([`crate::placing::editable_clip_group`])? Embedded images are not clip groups, and
/// template art stays on its locked layer.
fn embedded_clip_groups(app: &VectorcraftApp, v: &Value) -> bool {
    let ids = v["embedded"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(vectorcraft_doc::NodeId);
    app.session.active().is_some_and(|st| ids.into_iter().any(|id| crate::placing::editable_clip_group(&st.doc, id)))
}

/// Bytes as B, KB or MB.
pub(crate) fn size_label(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

/// Milliseconds since the Unix epoch as a UTC date and time.
pub(crate) fn date_label(ms: u64) -> String {
    let [y, mo, d, h, mi, _] = vectorcraft_doc::metadata::civil(i64::try_from(ms / 1000).unwrap_or(i64::MAX));
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
}

/// One line of Link Info: a labelled field whose text is its value.
fn info_row(ui: &mut Ui, label: &'static str, value: String, copy: &mut Option<String>) {
    Field::new(label).value(value.clone()).show(ui, |ui, _| {
        if super::doc_info::copy_value(ui, label, &value, false) {
            *copy = Some(value.clone());
        }
    });
}

/// The Link Info section: the details of `info` (`links.info` of image `id`), or a hint. Returns
/// the image whose file the Location row's Show in Folder button was clicked for.
fn link_info(ui: &mut Ui, app: &VectorcraftApp, info: Option<(u64, &Value)>, units: vectorcraft_doc::Unit, copy: &mut Option<String>) -> Option<u64> {
    let mut reveal = None;
    crate::panels::section(tl!("Link Info")).show(ui, |ui, _| {
        let Some((id, i)) = info else {
            Text::new(tl!("Select an image to see its Link Info.")).shade(Shade::Muted).show(ui);
            return;
        };
        let pair = |k: &str| {
            let n: Vec<f64> = i[k].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
            match n[..] {
                [x, y] if (x - y).abs() < 0.05 => format!("{x:.0}"),
                [x, y] => format!("{x:.0} × {y:.0}"),
                _ => String::new(),
            }
        };
        info_row(ui, tl!("Name"), i["fileName"].as_str().or(i["name"].as_str()).unwrap_or_default().into(), copy);
        info_row(ui, tl!("Format"), i["format"].as_str().unwrap_or_default().into(), copy);
        info_row(ui, tl!("Color Space"), i["colorMode"].as_str().unwrap_or_default().into(), copy);
        if let Some(l) = i["location"].as_str() {
            // Show in Folder for the image shown here: off while its file is missing and without a
            // file manager (the web).
            let can_reveal = i["path"].is_string() && i["status"] != "missing" && crate::io::can_reveal(app);
            // Keep the translated caption from taking the compound row's path width.
            Field::new(tl!("Location")).layout(FieldLayout::Above).value(l.to_string()).show(ui, |ui, _| {
                Row::new().fill_width().show(ui, |ui, _| {
                    if IconButton::new(IconId::new("folder-open")).label(tl!("Show in Folder")).enabled(can_reveal).show(ui).clicked() {
                        reveal = Some(id);
                    }
                    if IconButton::new(IconId::new("copy")).label(tl!("Copy Location")).enabled(!l.is_empty()).show(ui).clicked() {
                        *copy = Some(l.to_string());
                    }
                    let shown = Text::new(l.to_string()).elide(Elide::Path).tooltip(l.to_string()).show(ui);
                    if super::doc_info::copy_shown(ui, &shown, l) {
                        *copy = Some(l.to_string());
                    }
                });
            });
        }
        // A placed document has no resolution: its rows are left out.
        for (label, k) in [(tl!("PPI"), "ppi"), (tl!("Effective PPI"), "effectivePpi")] {
            if i.get(k).is_some() {
                info_row(ui, label, pair(k), copy);
            }
        }
        // Pixels, or a placed document's artboard size.
        let dims = match (i["pixelWidth"].as_u64(), i["pageWidth"].as_f64(), i["pageHeight"].as_f64()) {
            (Some(w), _, _) => format!("{w} × {} px", i["pixelHeight"].as_u64().unwrap_or(0)),
            (None, Some(w), Some(h)) => format!("{} × {}", units.format(w), units.format(h)),
            _ => String::new(),
        };
        info_row(ui, tl!("Dimensions"), dims, copy);
        let scale: Vec<f64> = i["scale"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        if let [x, y] = scale[..] {
            info_row(ui, tl!("Scale"), format!("H: {x:.1}%  V: {y:.1}%"), copy);
        }
        info_row(ui, tl!("Rotation"), format!("{:.1}°", i["rotation"].as_f64().unwrap_or(0.0)), copy);
        if let Some(b) = i["fileSize"].as_u64() {
            info_row(ui, tl!("Size"), size_label(b), copy);
        }
        for (k, label) in [("created", tl!("Created")), ("modified", tl!("Modified"))] {
            if let Some(ms) = i[k].as_u64() {
                info_row(ui, label, date_label(ms), copy);
            }
        }
        if let Some(p) = i["page"].as_u64() {
            info_row(ui, tl!("Page"), p.to_string(), copy);
        }
        let status = match i["status"].as_str().unwrap_or_default() {
            "ok" => tl!("Linked"),
            "missing" => tl!("Missing"),
            "modified" => tl!("Modified"),
            _ => tl!("Embedded"),
        };
        info_row(ui, tl!("Status"), status.into(), copy);
    });
    reveal
}

/// A command row named `label` with the state its panel-menu row shows.
fn entry(app: &VectorcraftApp, f: &Facts, id: &str, params: Value, a: Act, label: &str) -> (CommandRef, CommandState) {
    (CommandRef::with_params(id, params), CommandState::new().enabled(can(app, a, f, None)).title(tl!(label)))
}

/// A command row named `label` that is always enabled and checked or not.
fn option_entry(id: &str, params: Value, checked: bool, label: &str) -> (CommandRef, CommandState) {
    (CommandRef::with_params(id, params), CommandState::new().enabled(true).checked(checked).title(tl!(label)))
}

/// The panel menu's command rows with their states, in the groups the menu separates: the link
/// actions, Embed and Placement Options, Show, Sort, Copy Info, and the thumbnail and Link Info
/// options. The Select rows between the second and third group are the add-on's.
fn groups(app: &VectorcraftApp) -> [Vec<(CommandRef, CommandState)>; 6] {
    let cache = Arc::clone(&app.ui.links.cache);
    let selected = selected_links(app);
    let f = Facts::of(&cache.list, &selected);
    let o = &app.ui.links.options;
    let e = |id: &str, params: Value, a: Act, label: &str| entry(app, &f, id, params, a, label);
    // View › Show Missing Links, also here: checked while the canvas marks them.
    let marking = app.session.active().map(|st| st.show_missing_links);
    let show_missing = (
        CommandRef::with_params("view.showMissingLinks", json!({ "on": marking != Some(true) })),
        CommandState::new().enabled(marking.is_some()).checked(marking == Some(true)).title(tl!("Show Missing Links")),
    );
    [
        vec![
            e("ui.relinkDialog", json!({ "ids": f.all() }), Act::Relink, "Relink…"),
            e("ui.links.relinkToFolder", Value::Null, Act::RelinkToFolder, "Relink to Folder…"),
            e("ui.findLinksInFolder", find_in_folder_params(app), Act::FindInFolder, "Find in Folder…"),
            e("ui.links.goTo", Value::Null, Act::GoTo, "Go To Link"),
            e("ui.links.update", Value::Null, Act::Update, "Update Link"),
            e("links.editOriginal", f.file_row(), Act::Edit, "Edit Original"),
        ],
        vec![
            e("ui.links.embed", Value::Null, Act::Embed, "Embed Image(s)"),
            e("ui.links.unembed", json!({ "ids": f.embedded() }), Act::Unembed, "Unembed…"),
            e("ui.placementOptionsDialog", json!({ "ids": f.all() }), Act::Placement, "Placement Options…"),
            e("links.reveal", f.file_row(), Act::Reveal, "Show in Folder"),
        ],
        SHOW.iter().map(|(k, label)| option_entry("ui.links.show", json!({ "show": k }), o.show == *k, label)).collect(),
        SORT.iter().map(|(k, label)| option_entry("ui.links.sort", json!({ "sort": k }), o.sort == Some(*k), label)).collect(),
        vec![e("links.copyInfo", json!({ "ids": f.all() }), Act::CopyInfo, "Copy Info")],
        THUMBS
            .iter()
            .map(|(k, size, label)| option_entry("ui.links.thumbnails", json!({ "size": k }), o.thumb == *size, label))
            .chain([
                option_entry("ui.links.linkInfo", Value::Null, o.info, "Show Link Info"),
                option_entry("ui.links.dcs", Value::Null, o.dcs, "Show DCS Transparency Interactions"),
                show_missing,
            ])
            .collect(),
    ]
}

/// The rows of the panel menu: the link commands for the selected rows, Select Linked / Embedded /
/// Missing / Modified for the whole document, the Show and Sort options, Copy Info and the
/// thumbnail options.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let mut rows = vec![];
    for (i, group) in groups(app).into_iter().enumerate() {
        if i > 0 {
            rows.push(PanelRow::Separator);
        }
        if i == 2 {
            rows.extend(link_status::rows());
            rows.push(PanelRow::Separator);
        }
        rows.extend(group.into_iter().map(|(command, _)| PanelRow::Command(command)));
    }
    rows
}

/// The enabled and checked states of the panel menu's rows, into the frame's command states.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    for (command, state) in groups(app).into_iter().flatten() {
        states.set(command, state);
    }
    link_status::states(app, states);
}

/// The option of `names` that `p[key]` names.
fn choose(p: &Value, key: &str, mut names: impl Iterator<Item = &'static str>) -> Result<&'static str, String> {
    let given = p.get(key).and_then(Value::as_str).unwrap_or_default();
    names.find(|n| *n == given).ok_or_else(|| format!("`{key}` is not one of the options: {given:?}"))
}

/// The optional param `id` of `ui.links.goTo`: none when it is omitted or null. Any value that is no object id is an error.
fn opt_id(p: &Value) -> Result<Option<u64>, String> {
    match p.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(id) => id.as_u64().map(Some).ok_or_else(|| format!("`id` must be an object id, not {id}")),
    }
}

/// The panel's own commands (`ui.links.*`), for the panel menu's rows and automation; `None` for
/// any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let done = match id {
        "ui.links.relinkToFolder" => return Some(act(app, Act::RelinkToFolder, None)),
        "ui.links.goTo" => return Some(opt_id(p).and_then(|id| go_to_row(app, id))),
        "ui.links.update" => return Some(act(app, Act::Update, None)),
        "ui.links.embed" => return Some(act(app, Act::Embed, None)),
        "ui.links.unembed" => return Some(unembed_requested(app, p)),
        "ui.links.show" => choose(p, "show", SHOW.iter().map(|(k, _)| *k)).map(|k| app.ui.links.options.show = k),
        // Choosing the chosen sort again clears it.
        "ui.links.sort" => choose(p, "sort", SORT.iter().map(|(k, _)| *k)).map(|k| {
            let o = &mut app.ui.links.options;
            o.sort = if o.sort == Some(k) { None } else { Some(k) };
        }),
        "ui.links.thumbnails" => choose(p, "size", THUMBS.iter().map(|(k, ..)| *k)).map(|k| {
            if let Some((_, size, _)) = THUMBS.iter().find(|(n, ..)| *n == k) {
                app.ui.links.options.thumb = *size;
            }
        }),
        "ui.links.linkInfo" => {
            let _: () = app.ui.links.options.info = !app.ui.links.options.info;
            Ok(())
        }
        "ui.links.dcs" => {
            let _: () = app.ui.links.options.dcs = !app.ui.links.options.dcs;
            Ok(())
        }
        _ => return None,
    };
    Some(done.map(|()| Value::Null))
}
