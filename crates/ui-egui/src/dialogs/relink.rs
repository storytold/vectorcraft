//! Links panel → Relink…: the selected links, and the Replace choice of which links the new file
//! takes. Selected Instances relinks the selected images and placed documents, All Instances every
//! object linked to the same files, and Missing Links from This Folder the selected ones and then
//! every other missing link whose file name is in the new file's folder. Each Link Separately asks
//! for a file for each link in turn, one OK each, and relinks them all at the last one. Every
//! choice is one `links.relink` call: one undo step. Rows with the same name show the folders of their linked files and
//! the places of their embedded images.
//!
//! Fields: `ids` (the images and placed documents), `links` (`[{name, ids}]`, one row per stored path
//! and found file, then one per embedded image), `scope` (each|selected|all|missingInFolder; default
//! selected), `path` (the file; picked when empty) and `paths` (with each: the files chosen so
//! far, one per row of `links` in order; the next OK takes `path` or picks one for the next row).

// PLAN: assumed craft_ui paths for CloseReason, HoldsOk, List, ListRow, SelectMode, ResetFooter, ResetPick, Field and craft_behavior's DisplayOrder/ItemSource.
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use craft::behavior::{DisplayOrder, ItemSource};
use craft::host::{Host, PickId, PickRequest};
use craft::ui::contract::SelectMode;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id};
use craft::ui::form::Field;
use craft::ui::list::{List, ListRow};
use craft::ui::patterns::form_dialogs::{FormDialog, ResetFooter, ResetPick};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::runtime::overlay::CloseReason;
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_document;
use vectorcraft_doc::links::path_separators;
use vectorcraft_doc::{Document, LinkInfo, Node, NodeId, NodeKind};
use vectorcraft_engine::cmd::links::with_brush_art;

use crate::VectorcraftApp;

pub(crate) const KEY: &str = "relink";
const CMD: &str = "links.relink";
/// The Replace choices, in the order the select lists them.
const SCOPES: [&str; 4] = ["each", "selected", "all", "missingInFolder"];
/// The rows the link list shows before it scrolls.
const LIST_ROWS: u16 = 6;
/// The most lines the text under a link row's name can take.
const DETAIL_LINES: u8 = 3;

fn scope_label(scope: &str) -> Label {
    match scope {
        "each" => tl!("Each Link Separately").into(),
        "selected" => tl!("Selected Instances").into(),
        "all" => tl!("All Instances").into(),
        _ => tl!("Missing Links from This Folder").into(),
    }
}

/// Whether Relink… can ask for a file: a file service that picks one, outside the web build. The web build's picks give
/// a file's name and contents, not a path the dialog can relink to. Every place that offers Relink… checks this.
pub(crate) fn can_ask(app: &VectorcraftApp) -> bool {
    !crate::io::is_web(app) && crate::file_asks::can(app, craft::host::PickKind::Open)
}

/// Open the dialog on the images and placed documents `ids` (default: the selected ones).
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if crate::io::is_web(app) {
        return Err("Relink needs the desktop app: the web build cannot pick a file to link to".into());
    }
    let st = app.session.active().ok_or("no document open")?;
    let document = (st.uid, st.reverts);
    let ids = match p.get("ids").filter(|v| !v.is_null()) {
        Some(v) => v.as_array().cloned().ok_or_else(|| format!("`ids` must be an array of object ids, not {v}"))?,
        None => crate::panels::links::selected_ids(app).into_iter().map(Value::from).collect(),
    };
    if ids.is_empty() {
        return Err("select the images to relink, or pass ids".into());
    }
    let check = app.session.execute("links.check", &json!({ "ids": ids })).map_err(|e| e.to_string())?;
    let st = app.session.active().ok_or("no document open")?;
    let mut links = linked_rows(&check, &st.doc);
    // Embedded images have no link: each gets a row of its own, named as the Links panel lists it.
    let mut listed: HashSet<&Value> = links.iter().flat_map(|l| &l.ids).collect();
    let embedded: Vec<Value> = ids.iter().filter(|id| listed.insert(*id)).cloned().collect();
    if !embedded.is_empty() {
        let list = app.session.execute("links.list", &json!({})).map_err(|e| e.to_string())?;
        let mut rows = HashMap::new();
        for row in list["links"].as_array().into_iter().flatten() {
            rows.entry(&row["id"]).or_insert(row);
        }
        let first = links.len();
        for id in embedded {
            let name = rows.get(&id).and_then(|r| r["name"].as_str()).ok_or_else(|| format!("no image or placed document with id {id}"))?.to_owned();
            links.push(LinkRow { name, ids: vec![id], ..LinkRow::default() });
        }
        let st = app.session.active().ok_or("no document open")?;
        for (at, place) in image_places(app, &st.doc, &links, first, &rows) {
            links[at].place = Some(place);
        }
    }
    let dialog = RelinkDialog::new(document, ids, links);
    crate::dialogs::host::open_held(app, dialog, relink).ok_or("no window")?;
    Ok(Value::Null)
}

/// One row of the list: a linked file, or an embedded image.
#[derive(Default)]
struct LinkRow {
    name: String,
    /// The path the link stores. An embedded image has none, and `links.check` leaves out a path outside the read roots.
    path: Option<String>,
    /// The file the link finds away from `path`.
    found: Option<String>,
    /// Where an embedded image that shares its name with another row is in the document.
    place: Option<ImagePlace>,
    ids: Vec<Value>,
}

/// Where an embedded image is in the document.
struct ImagePlace {
    /// Its layer and artboard, or its definition, plus its opacity mask when present.
    holder: String,
    /// Its position as the Transform panel shows it. An image in a definition has none.
    position: Option<String>,
    /// Its place in the order the document stores its objects, the backmost first.
    order: usize,
}

/// A stored object at its drawn position.
struct Stored<'a> {
    node: &'a Node,
    /// [`ImagePlace::order`].
    order: usize,
}

/// The place of each embedded image of `links` (the rows from `first` on) that shares its name with another row, by the
/// row's index. `doc` is the active document, and `listed` holds the rows of `links.list` by id.
fn image_places(app: &VectorcraftApp, doc: &Document, links: &[LinkRow], first: usize, listed: &HashMap<&Value, &Value>) -> Vec<(usize, ImagePlace)> {
    let mut named: HashMap<&str, usize> = HashMap::new();
    for link in links {
        *named.entry(&link.name).or_default() += 1;
    }
    let shared: Vec<_> = links
        .iter()
        .enumerate()
        .skip(first)
        .filter(|(_, link)| named[link.name.as_str()] > 1)
        .filter_map(|(at, link)| {
            let id = link.ids.first()?;
            Some((at, NodeId(id.as_u64()?), &listed.get(id)?["owner"]))
        })
        .collect();
    if shared.is_empty() {
        return vec![];
    }
    let doc = with_brush_art(doc);
    let mut masked = HashMap::new();
    doc.visit_stored(|node, place| {
        if let Some(object) = place.mask_of {
            masked.entry(node.id).or_insert(object);
        }
    });
    // A mask can be on an object that is in a mask itself. The art of a definition is not on the canvas.
    let on_canvas = |mut id: NodeId, owner: &Value| {
        while let Some(&object) = masked.get(&id) {
            id = object;
        }
        (owner.is_null() || owner["kind"] == "layers").then_some(id)
    };
    // A blend can turn or move its keys, with their linked masks: they are measured where the canvas shows them.
    let drawn = drawn_document(&doc, shared.iter().filter_map(|&(_, id, owner)| on_canvas(id, owner)));
    let mut stored = HashMap::new();
    let mut order = 0;
    let mut last_root = None;
    let mut variant = false;
    drawn.visit_stored(|node, place| {
        order += 1;
        if last_root != Some(place.root) {
            last_root = Some(place.root);
            variant = drawn.is_variant_art(place.root);
        }
        if !variant {
            stored.entry(node.id).or_insert(Stored { node, order });
        }
    });
    let place = |id, owner| image_place(app, &drawn, &stored, id, on_canvas(id, owner), owner);
    shared.into_iter().filter_map(|(at, id, owner)| Some((at, place(id, owner)?))).collect()
}

/// Where image `id` is drawn in `doc`. `stored` holds the objects of `doc` by id, `on_canvas` is the image or the
/// object of the layer tree whose opacity mask holds it, and `owner` comes from `links.list`.
fn image_place(
    app: &VectorcraftApp,
    doc: &Document,
    stored: &HashMap<NodeId, Stored<'_>>,
    id: NodeId,
    on_canvas: Option<NodeId>,
    owner: &Value,
) -> Option<ImagePlace> {
    let lang = crate::i18n::current();
    let named = |node: &Node| crate::panels::layers::shown_name(app, node, lang);
    let image = stored.get(&id)?;
    let masked = owner["maskOf"].as_u64().and_then(|m| stored.get(&NodeId(m)));
    let mut parts = crate::panels::links::owner_lines(owner, masked.map(|object| named(object.node)));
    let layer = on_canvas.and_then(|n| doc.layer_containing(n)).and_then(|n| doc.node(n));
    parts.extend(layer.map(named));
    let geometry = layer.and_then(|_| image.node.geometric_bounds());
    parts.extend(geometry.and_then(|b| doc.artboard_for_bounds(b)).and_then(|i| doc.artboards.get(i)).map(|a| a.name.clone()));
    // Measured as the Transform panel does. An object in a mask has only its geometry.
    let measured = on_canvas
        .filter(|&n| n == id)
        .and_then(|_| vectorcraft_effects::preview::box_bounds_with(doc, &[id], app.session.bounds_measure(), true))
        .map(|b| b.rect);
    let position = measured.or(geometry).map(|b| {
        let at = craft_geom::reference_point(b, app.ui.transform_panel.reference_point) - app.ruler_origin();
        let unit = app.session.general_unit();
        format!("{} {}, {} {}", tl!("X:"), unit.format(at.x), tl!("Y:"), unit.format(at.y))
    });
    Some(ImagePlace { holder: parts.join(", "), position, order: image.order })
}

impl LinkRow {
    /// The file the row stands for: the one its link finds, else the one its link stores.
    fn file(&self) -> Option<&str> {
        self.found.as_deref().or(self.path.as_deref())
    }
}

/// Recover stored paths that `links.check` leaves out.
fn hidden_paths(links: &[Value], doc: &Document) -> HashMap<u64, String> {
    let mut hidden: HashSet<_> =
        links.iter().filter(|l| l["path"].is_null()).flat_map(|l| l["ids"].as_array().into_iter().flatten()).filter_map(Value::as_u64).collect();
    let mut paths = HashMap::new();
    if !hidden.is_empty() {
        let doc = with_brush_art(doc);
        doc.visit_stored(|node, place| {
            if !hidden.contains(&node.id.0) || doc.is_variant_art(place.root) {
                return;
            }
            let link = match &node.kind {
                NodeKind::Image(image) => image.link.as_ref(),
                NodeKind::PlacedDocument(placed) => Some(&placed.link),
                _ => None,
            };
            if let Some(link) = link {
                hidden.remove(&node.id.0);
                paths.insert(node.id.0, link.path.clone());
            }
        });
    }
    paths
}

/// Group links by stored path and found file. A link whose stored path is unknown keeps its own row.
fn linked_rows(check: &Value, doc: &Document) -> Vec<LinkRow> {
    let links = check["links"].as_array().map_or(&[][..], Vec::as_slice);
    let hidden = hidden_paths(links, doc);
    let mut by_file = HashMap::new();
    let mut rows: Vec<LinkRow> = vec![];
    for l in links {
        let (path, found) = (l["path"].as_str(), l["found"].as_str());
        let ids = l["ids"].as_array().cloned().unwrap_or_default();
        // Use recovered paths for grouping only. The row keeps the paths from the reply.
        let stored = path.or_else(|| ids.iter().find_map(|id| hidden.get(&id.as_u64()?).map(String::as_str)));
        let key = stored.map(|stored| (stored, found));
        let at = rows.len();
        let row = key.map_or(at, |key| *by_file.entry(key).or_insert(at));
        if row == at {
            rows.push(LinkRow {
                name: l["name"].as_str().unwrap_or_default().to_owned(),
                path: path.map(str::to_owned),
                found: found.map(str::to_owned),
                place: None,
                ids,
            });
        } else {
            rows[row].ids.extend(ids);
        }
    }
    rows
}

/// The text under the name of a row that shares its name with another row. For a linked file it is the folder, or the
/// path of the row's file when that file has another name (a link can find a renamed file). A row whose file another row
/// finds too also shows the folder its link stores: `stored → found`. For an embedded image it is its [`ImagePlace`].
#[derive(Clone)]
struct RowDetail {
    /// The end of the path, as many parts as it takes to differ from the other rows of the name.
    shown: String,
    whole: String,
}

/// The text under each row's name: the folders of the linked files ([`row_folders`]) and the places of the embedded
/// images. An image also shows its position when another image of its name has the same holder, and images that still
/// read the same are numbered from the front: `1/2`, `2/2`. A single image whose place ends in such a number, after the
/// place of another image of its name, is numbered too: `1/1`. A place reads `Embedded: …` when a linked file has the name.
fn row_details(rows: &[LinkRow]) -> Vec<Option<RowDetail>> {
    let mut details = row_folders(rows);
    let linked: HashSet<&str> = rows.iter().filter(|row| row.place.is_none()).map(|row| row.name.as_str()).collect();
    let places = || rows.iter().enumerate().filter_map(|(at, row)| Some((at, row.name.as_str(), row.place.as_ref()?)));
    let mut held: HashMap<(&str, &str), usize> = HashMap::new();
    for (_, name, place) in places() {
        *held.entry((name, &place.holder)).or_default() += 1;
    }
    let mut same: HashMap<(&str, String), Vec<(usize, usize)>> = HashMap::new();
    for (at, name, place) in places() {
        let position = place.position.as_ref().filter(|_| held[&(name, place.holder.as_str())] > 1);
        let shown = position.map_or_else(|| place.holder.clone(), |position| format!("{}, {position}", place.holder));
        same.entry((name, shown)).or_default().push((place.order, at));
    }
    // A symbol can have a name that reads as a numbered image of another holder. A number of its own tells it apart.
    let numbered: HashSet<(&str, String)> = same
        .iter()
        .filter(|((name, shown), images)| images.len() > 1 || unnumbered(shown).is_some_and(|base| same.contains_key(&(*name, base.to_owned()))))
        .map(|(key, _)| key.clone())
        .collect();
    for ((name, shown), mut images) in same {
        let numbered = numbered.contains(&(name, shown.clone()));
        let shown = if linked.contains(name) { format!("{} {shown}", crate::i18n::colon(tl!("Embedded"))) } else { shown };
        images.sort_unstable_by_key(|&(order, _)| Reverse(order));
        for (i, &(_, at)) in images.iter().enumerate() {
            let shown = if numbered { format!("{shown}, {}/{}", i + 1, images.len()) } else { shown.clone() };
            details[at] = Some(RowDetail { whole: shown.clone(), shown });
        }
    }
    details
}

/// `text` without the number of [`row_details`] at its end (`, 1/2`); `None` when it has none.
fn unnumbered(text: &str) -> Option<&str> {
    let (base, number) = text.rsplit_once(", ")?;
    let (place, count) = number.split_once('/')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (digits(place) && digits(count)).then_some(base)
}

/// The folder each row shows: `None` for a row whose name no other row has, and for one without a known folder.
fn row_folders(rows: &[LinkRow]) -> Vec<Option<RowDetail>> {
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, row) in rows.iter().enumerate() {
        by_name.entry(&row.name).or_default().push(at);
    }
    let mut folders = vec![None; rows.len()];
    for places in by_name.into_values().filter(|places| places.len() > 1) {
        let mut finds: HashMap<&str, usize> = HashMap::new();
        for file in places.iter().filter_map(|&at| rows[at].file()) {
            *finds.entry(file).or_default() += 1;
        }
        let place = |at: usize, path: &str| {
            let link = LinkInfo::new(path);
            let whole = if link.name() == rows[at].name { link.folder() } else { path };
            Place { at, whole: whole.to_owned(), separators: path_separators(path) }
        };
        let files: Vec<Place> = places.iter().filter_map(|&at| Some(place(at, rows[at].file()?))).collect();
        for (at, folder) in places_apart(&files) {
            folders[at] = Some(folder);
        }
        // Rows that find one file differ by the paths their links store.
        let stored = places.iter().filter_map(|&at| {
            let (path, found) = (rows[at].path.as_deref()?, rows[at].found.as_deref()?);
            (finds[found] > 1).then(|| place(at, path))
        });
        for (at, from) in places_apart(&stored.collect::<Vec<_>>()) {
            folders[at] = Some(match folders[at].take() {
                Some(to) => RowDetail { shown: format!("{} → {}", from.shown, to.shown), whole: format!("{} → {}", from.whole, to.whole) },
                None => from,
            });
        }
    }
    folders
}

/// Where the file of row `at` is: its folder, or its path ([`RowDetail`]).
struct Place {
    at: usize,
    whole: String,
    separators: &'static [char],
}

impl Place {
    /// The last `parts` parts of the path; the whole path when it has no more than that.
    fn end(&self, parts: usize) -> &str {
        let start = self.whole.rmatch_indices(self.separators).nth(parts - 1).map_or(0, |(at, separator)| at + separator.len());
        self.whole.get(start..).unwrap_or(&self.whole)
    }
}

/// Each of `places` with its row and an end of its path that no other path among them is shown by. An end grows by one
/// part while another path is shown by the same one. A file whose path names no folder is left out.
fn places_apart(places: &[Place]) -> Vec<(usize, RowDetail)> {
    let mut shown: Vec<(&Place, usize)> = places.iter().filter(|place| !place.whole.is_empty()).map(|place| (place, 1)).collect();
    loop {
        // Each end shown, with a path that has it and whether every path with that end is that one.
        let mut ends: HashMap<&str, (&str, bool)> = HashMap::new();
        for &(place, parts) in &shown {
            let whole = place.whole.as_str();
            ends.entry(place.end(parts)).and_modify(|(first, only)| *only &= *first == whole).or_insert((whole, true));
        }
        // An end that is the whole path stays, so the loop stops.
        let mut grew = false;
        for (place, parts) in &mut shown {
            let end = place.end(*parts);
            if !ends[end].1 && end != place.whole {
                *parts += 1;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    shown.into_iter().map(|(place, parts)| (place.at, RowDetail { shown: place.end(parts).to_owned(), whole: place.whole.clone() })).collect()
}

/// The relink rule: one `links.relink` call with the answer's parameters, and the status it earns. OK is refused in
/// another document, and in the opening document after File > Revert has replaced its content. The files are read off
/// the UI thread where Place reads them there ([`crate::placing::relink`]): the dialog then closes, and the status bar
/// says when one can't be read.
fn relink(app: &mut VectorcraftApp, ((document, reverts), params): &((u64, u64), Value)) -> Result<(), String> {
    let refusal = match app.session.active() {
        Some(st) if st.uid == *document && st.reverts == *reverts => None,
        Some(st) if st.uid == *document => Some(tl!("The document was reverted. Reopen this dialog to continue.")),
        _ => Some(tl!("Relink can only change links in the document where it was opened.")),
    };
    if let Some(reason) = refusal {
        app.status(reason);
        return Err(reason.to_owned());
    }
    crate::placing::relink_one(app, params.clone(), |app, p| {
        let r = app.run(CMD, p)?;
        let missed: Vec<&str> = r["notFound"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let status = crate::panels::links::relinked_status_missed(r["relinked"].as_array().map_or(0, Vec::len), &missed);
        app.status(crate::panels::links::with_warnings(status, &r));
        Ok(())
    })
}

/// The link names as the list's rows; a row's key is its place.
struct Names<'a>(&'a [String]);

impl DisplayOrder<usize> for Names<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn key(&self, at: usize) -> usize {
        at
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.0.get(at).map(|name| Cow::Borrowed(name.as_str()))
    }
}

impl ItemSource<usize> for Names<'_> {}

/// Relink…: the links to relink and the Replace choice. OK holds its answer, the `links.relink` parameters, for the
/// app (`HoldsOk`); with Each Link Separately it stays open until every link has a file.
pub(crate) struct RelinkDialog {
    id: DialogId,
    /// The document that owns the link IDs: its uid and revert count.
    document: (u64, u64),
    ids: Vec<Value>,
    links: Vec<LinkRow>,
    /// The text each of `links` shows under its name ([`row_details`]).
    details: Vec<Option<RowDetail>>,
    scope: String,
    path: String,
    paths: Vec<String>,
    /// The file picker OK asked for, answered in a later pass.
    pick: Option<PickId>,
    held: HeldAnswer<Value>,
}

impl RelinkDialog {
    fn new(document: (u64, u64), ids: Vec<Value>, links: Vec<LinkRow>) -> Self {
        RelinkDialog {
            id: dialog_id(KEY),
            document,
            ids,
            details: row_details(&links),
            links,
            scope: "selected".into(),
            path: String::new(),
            paths: vec![],
            pick: None,
            held: HeldAnswer::new(),
        }
    }

    fn names(&self) -> Vec<String> {
        self.links.iter().map(|l| l.name.clone()).collect()
    }

    /// OK: the file in `path` (set by automation), else a file picked from the user. Does nothing while an answer is
    /// held or a pick is open.
    fn ok_step(&mut self, ctx: &egui::Context) {
        if self.held.is_waiting() || self.pick.is_some() {
            return;
        }
        if !self.path.is_empty() {
            let path = std::mem::take(&mut self.path);
            self.advance(path);
            return;
        }
        let Some(host) = Host::try_of_ctx(ctx) else { return };
        let mut request = PickRequest::open("relink");
        for (name, extensions) in vectorcraft_engine::cmd::fileio::place_filters() {
            request = request.filter(name, extensions);
        }
        self.pick = Some(host.files().pick(request));
    }

    /// `path` is the file for the next link. Nothing relinks before the last link has one.
    fn advance(&mut self, path: String) {
        if self.scope == "each" {
            self.paths.push(path);
            if self.paths.len() < self.links.len() {
                return;
            }
            let entries: Vec<Value> = self.links.iter().zip(&self.paths).map(|(l, p)| json!({ "ids": l.ids, "path": p })).collect();
            self.held.file(json!({ "scope": "each", "paths": entries }));
        } else {
            self.held.file(json!({ "ids": self.ids, "path": path, "scope": self.scope }));
        }
    }

    fn forget_pick(&mut self, ctx: &egui::Context) {
        if let (Some(ticket), Some(host)) = (self.pick.take(), Host::try_of_ctx(ctx)) {
            host.files().forget(ticket);
        }
    }
}

impl HoldsOk for RelinkDialog {
    type Answer = ((u64, u64), Value);

    fn held_ok(self) -> Self {
        self
    }

    fn take_ok(&mut self) -> Option<Self::Answer> {
        self.held.take().map(|params| (self.document, params))
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        // A refused complete pass starts over so each new pick is assigned to a link.
        if answer.is_err() && self.scope == "each" {
            self.paths.clear();
        }
        self.held.answer(answer);
    }
}

impl StackDialog for RelinkDialog {
    type Result = Value;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<Value>> {
        let finish = self.held.is_accepted();
        let ticket = self.pick;
        let names = self.names();
        let (each, done) = (self.scope == "each", self.paths.len());
        let entries: Vec<Entry<String>> = SCOPES.iter().map(|s| Entry::new((*s).to_owned(), scope_label(s))).collect();
        let (paths, details) = (&self.paths, &self.details);
        let mut taken = None;
        let footer = ResetFooter::new(ui, None, true);
        let shown = FormDialog::new(tl!("Relink"), Bind::bound(&mut self.scope))
            .ok_label(tl!("Relink…"))
            .accept_stays_open(true)
            .enter_confirms(false)
            .ok_enabled(!self.held.is_waiting() && ticket.is_none())
            .show(ui, |ui, cx, scope| {
                // A measuring run closes nothing: the real run of the pass makes the close.
                if finish && !craft::ui::runtime::measure::active(ui.ctx()) {
                    cx.request_close_as(CloseReason::Activated);
                }
                taken = ticket.and_then(|ticket| cx.take_pick_answer(ticket));
                let source = Names(&names);
                List::new(tl!("Links")).id_salt("links").select(SelectMode::None).max_rows(LIST_ROWS).show_items(ui, &source, &mut |&i, _| {
                    let row = ListRow::new(names[i].clone()).strong(each && i == done);
                    let row = match &details[i] {
                        Some(detail) => row.lines(detail.shown.clone()).line_limit(DETAIL_LINES).room_tip(detail.whole.clone()),
                        None => row,
                    };
                    match paths.get(i).filter(|_| each) {
                        Some(path) => {
                            let name = std::path::Path::new(path).file_name().map_or(path.clone(), |n| n.to_string_lossy().into_owned());
                            row.trailing_named(format!("→ {name}"), path.clone())
                        }
                        None => row,
                    }
                });
                Field::new(tl!("Replace:")).show(ui, |ui, _| {
                    Select::new(tl!("Replace:"), Bind::bound(scope), &entries).show(ui);
                });
                true
            });
        let ok = matches!(footer.pick(shown.picked), Some(ResetPick::Accept));
        if let Some(picked) = taken {
            self.pick = None;
            if let Some(path) = picked.paths().into_iter().next() {
                self.advance(path.to_string_lossy().into_owned());
            }
        }
        if ok {
            self.ok_step(ui.ctx());
        }
        match shown.closed {
            Some(CloseReason::Activated) if finish => Some(self.held.finish().map_or(DialogResult::Cancel, DialogResult::Ok)),
            Some(_) => {
                self.forget_pick(ui.ctx());
                Some(DialogResult::Cancel)
            }
            None => None,
        }
    }

    fn confirm(&mut self, ctx: &egui::Context) -> Option<Value> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        self.ok_step(ctx);
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn cancelled(&mut self, ctx: &egui::Context) {
        self.forget_pick(ctx);
    }

    fn json_fields(&self) -> Option<Value> {
        // A caller with read roots can read a dialog opened without them, so a link's paths are left out.
        let links: Vec<Value> = self.links.iter().map(|l| json!({ "name": l.name, "ids": l.ids })).collect();
        Some(json!({ "ids": self.ids, "links": links, "scope": self.scope, "path": self.path, "paths": self.paths }))
    }

    fn set_json_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let text = || value.as_str().map(str::to_owned).ok_or_else(|| FieldRefusal::Rejects(&value).message(field));
        match field {
            "ids" | "links" => return Err(FieldRefusal::ReadOnly.message(field)),
            "scope" => {
                let scope = text()?;
                if !SCOPES.contains(&scope.as_str()) {
                    return Err(FieldRefusal::Rejects(&value).message(field));
                }
                self.scope = scope;
            }
            "path" => self.path = text()?,
            "paths" => {
                let list = value.as_array().and_then(|a| a.iter().map(|p| p.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>());
                self.paths = list.ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
            }
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        ctx.request_repaint();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    include!("../tests/support/dialogs/relink/tests.rs");

    /// The folder shown by the row of each `(name, path, found)`; an empty path or found is one the row has not.
    fn shown_folders(rows: &[(&str, &str, &str)]) -> Vec<Option<String>> {
        let given = |path: &str| (!path.is_empty()).then(|| path.to_owned());
        let rows: Vec<LinkRow> = rows
            .iter()
            .map(|(name, path, found)| LinkRow { name: (*name).to_owned(), path: given(path), found: given(found), ..LinkRow::default() })
            .collect();
        row_folders(&rows).into_iter().map(|folder| folder.map(|f| f.shown)).collect()
    }

    #[test]
    fn rows_of_one_name_show_as_many_folders_as_tell_them_apart() {
        let shown = |folders: &[&str]| folders.iter().map(|f| (!f.is_empty()).then(|| (*f).to_owned())).collect::<Vec<_>>();
        // A name of its own shows no folder; the last folder alone does not tell the first two apart.
        assert_eq!(
            shown_folders(&[
                ("x.png", "/art/2024/img/x.png", ""),
                ("x.png", "/art/2025/img/x.png", ""),
                ("x.png", "/art/x.png", ""),
                ("y.png", "/art/y.png", "")
            ]),
            shown(&["2024/img", "2025/img", "art", ""])
        );
        // One folder's path is the end of the other's.
        assert_eq!(shown_folders(&[("x.png", "/img/x.png", ""), ("x.png", "/art/img/x.png", "")]), shown(&["/img", "art/img"]));
        assert_eq!(shown_folders(&[("x.png", r"C:\x.png", ""), ("x.png", r"C:\art\x.png", "")]), shown(&["C:", "art"]));
        // The file found counts, not the stored path; rows that find one file also show where their links point.
        let moved = [("x.png", "/old/x.png", "/a/x.png"), ("x.png", "/old/x.png", "/b/x.png")];
        assert_eq!(shown_folders(&moved), shown(&["a", "b"]));
        assert_eq!(
            shown_folders(&[("x.png", "/one/x.png", "/doc/x.png"), ("x.png", "/two/x.png", "/doc/x.png")]),
            shown(&["one → doc", "two → doc"])
        );
        assert_eq!(
            shown_folders(&[moved[0], moved[1], ("x.png", "/a/x.png", ""), ("x.png", "/b/x.png", "")]),
            shown(&["old → a", "old → b", "a", "b"])
        );
        // Links that find renamed files in one folder show the files' names.
        assert_eq!(
            shown_folders(&[("x.png", "/one/x.png", "/doc/first.png"), ("x.png", "/two/x.png", "/doc/second.png")]),
            shown(&["first.png", "second.png"])
        );
        // Paths written for different systems split at different separators, and the ends shown still differ.
        assert_eq!(
            shown_folders(&[("x.png", "/img/x.png", ""), ("x.png", "Disk:img:x.png", ""), ("x.png", "/Disk:img/x.png", "")]),
            shown(&["/img", "Disk:img", "/Disk:img"])
        );
        // Embedded images and paths outside the read roots have no folder, and neither has a file at the root.
        assert_eq!(shown_folders(&[("x.png", "", ""), ("x.png", "/a/x.png", ""), ("x.png", "/x.png", "")]), shown(&["", "a", ""]));
    }

    #[test]
    fn embedded_images_that_read_the_same_are_numbered_from_the_front() {
        let image = |holder: &str, position: &str, order: usize| LinkRow {
            name: "x.png".into(),
            place: Some(ImagePlace { holder: holder.into(), position: (!position.is_empty()).then(|| position.into()), order }),
            ..LinkRow::default()
        };
        let linked = LinkRow { name: "x.png".into(), path: Some("/art/x.png".into()), ..LinkRow::default() };
        let rows = [
            image("Front", "X: 1 pt", 4),
            linked,
            image("Front", "X: 1 pt", 2),
            image("Front", "X: 5 pt", 3),
            image("Mark", "", 6),
            image("Mark", "", 7),
        ];
        let shown: Vec<_> = row_details(&rows).into_iter().map(|detail| detail.unwrap().shown).collect();
        let expected = [
            "Embedded: Front, X: 1 pt, 1/2",
            "art",
            "Embedded: Front, X: 1 pt, 2/2",
            "Embedded: Front, X: 5 pt",
            "Embedded: Mark, 2/2",
            "Embedded: Mark, 1/2",
        ];
        assert_eq!(shown, expected);
    }

    /// Symbols can be named as the numbers read: no two images of one name show the same text.
    #[test]
    fn an_image_in_a_symbol_named_like_a_number_has_its_own_text() {
        let image = |name: &str, holder: &str, order: usize| LinkRow {
            name: name.into(),
            place: Some(ImagePlace { holder: holder.into(), position: None, order }),
            ..LinkRow::default()
        };
        let rows = [
            image("x.png", "Pair", 9),
            image("x.png", "Pair", 8),
            image("x.png", "Pair, 1/2", 7),
            image("x.png", "Pair, 1/2, 1/1", 6),
            image("x.png", "Single, 1/2", 5),
            image("x.png", "Pair, a/2", 4),
            // The same holder of an image with another name is not mistaken for anything.
            image("y.png", "Pair, 1/2", 3),
            image("y.png", "Other", 2),
        ];
        let shown: Vec<_> = row_details(&rows).into_iter().map(|detail| detail.unwrap().shown).collect();
        let expected = ["Pair, 1/2", "Pair, 2/2", "Pair, 1/2, 1/1", "Pair, 1/2, 1/1, 1/1", "Single, 1/2", "Pair, a/2", "Pair, 1/2", "Other"];
        assert_eq!(shown, expected);
    }

    /// A CMYK image file whose embedded profile can't convert: the status bar says so after Relink's count, and when a
    /// data set chooses the file.
    #[test]
    fn an_unusable_cmyk_profile_is_named_in_the_status_bar() {
        use vectorcraft_color::cms::{Cms, ColorSettings, with_active};

        const SHOWN: &str = "so its inks show through the document's CMYK profile";
        let (mut app, dir) = setup("cmyk-profile", &["photo.png"]);
        // A CMYK profile header with nothing a transform can be read from.
        let mut icc = vec![0u8; 400];
        for (at, bytes) in [(0, &400u32.to_be_bytes()), (12, b"prtr"), (16, b"CMYK"), (20, b"Lab "), (36, b"acsp")] {
            icc[at..at + 4].copy_from_slice(bytes);
        }
        let inks = vectorcraft_doc::cmyk::Inks { width: 4, height: 4, data: [0, 255, 0, 0].repeat(16) };
        let tiff = vectorcraft_doc::ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap();
        let path = dir.join("new").join("inks.tif");
        std::fs::write(&path, tiff.bytes.as_slice()).unwrap();
        // The default settings preserve embedded profiles.
        with_active(std::sync::Arc::new(Cms::new(&ColorSettings::default()).unwrap()), || {
            let id = place(&mut app, &dir.join("photo.png"));
            let opened = app.session.active().map(|st| (st.uid, st.reverts)).unwrap();
            relink(&mut app, &(opened, json!({"ids": [id], "path": path}))).unwrap();
            assert!(app.ui.status.starts_with("Relinked 1 image. inks.tif: ") && app.ui.status.ends_with(SHOWN), "{}", app.ui.status);

            app.run("variable.define", json!({"name": "Photo", "kind": "image"})).unwrap();
            app.run("variable.bind", json!({"variable": "Photo", "ids": [id]})).unwrap();
            app.run("dataset.new", json!({"name": "Row", "values": {"Photo": path}})).unwrap();
            app.run("dataset.select", json!({"name": "Row"})).unwrap();
            assert!(app.ui.status.starts_with("inks.tif: ") && app.ui.status.ends_with(SHOWN), "{}", app.ui.status);
        });
        let _ = std::fs::remove_dir_all(dir);
    }
}
