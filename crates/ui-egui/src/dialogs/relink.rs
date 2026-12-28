//! Links panel → Relink…: the selected links, and the Replace choice of which links the new file
//! takes. Selected Instances relinks the selected images and placed documents, All Instances every
//! object linked to the same files, and Missing Links from This Folder the selected ones and then
//! every other missing link whose file name is in the new file's folder. Each Link Separately asks
//! for a file for each link in turn, one OK each, and relinks them all at the last one. Every
//! choice is one `links.relink` call: one undo step.
//!
//! Fields: `ids` (the images and placed documents), `links` (`[{name, ids}]`, one row per linked
//! file, as `links.check` lists them, then one per embedded image), `scope` (each|selected|all|missingInFolder; default
//! selected), `path` (the file; picked when empty) and `paths` (with each: the files chosen so
//! far, one per row of `links` in order; the next OK takes `path` or picks one for the next row).

// PLAN: assumed craft_ui paths for CloseReason, HoldsOk, List, ListRow, SelectMode, ResetFooter, ResetPick, Field and craft_behavior's DisplayOrder/ItemSource.
use std::borrow::Cow;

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

use crate::VectorcraftApp;

pub(crate) const KEY: &str = "relink";
const CMD: &str = "links.relink";
/// The Replace choices, in the order the select lists them.
const SCOPES: [&str; 4] = ["each", "selected", "all", "missingInFolder"];
/// The rows the link list shows before it scrolls.
const LIST_ROWS: u16 = 6;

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
    // Objects that share a stored path and find the same file can share a row.
    let mut by_file: Vec<(Value, Value, Value, Vec<Value>)> = vec![];
    for l in check["links"].as_array().into_iter().flatten() {
        let ids = l["ids"].as_array().cloned().unwrap_or_default();
        match by_file.iter_mut().find(|(path, found, _, _)| *path == l["path"] && *found == l["found"]) {
            Some((_, _, _, all)) => all.extend(ids),
            None => by_file.push((l["path"].clone(), l["found"].clone(), l["name"].clone(), ids)),
        }
    }
    let mut links: Vec<Value> = by_file.into_iter().map(|(_, _, name, ids)| json!({ "name": name, "ids": ids })).collect();
    // Embedded images have no link: each gets a row of its own, named as the Links panel lists it.
    let linked: Vec<&Value> = links.iter().flat_map(|l| l["ids"].as_array().into_iter().flatten()).collect();
    let mut embedded: Vec<Value> = vec![];
    for id in ids.iter().filter(|id| !linked.contains(id)) {
        if !embedded.contains(id) {
            embedded.push(id.clone());
        }
    }
    if !embedded.is_empty() {
        let list = app.session.execute("links.list", &json!({})).map_err(|e| e.to_string())?;
        let rows = list["links"].as_array().cloned().unwrap_or_default();
        for id in embedded {
            let name = rows.iter().find(|r| r["id"] == id).map_or(Value::Null, |r| r["name"].clone());
            links.push(json!({ "name": name, "ids": [id] }));
        }
    }
    let dialog = RelinkDialog::new(document, ids, links);
    crate::dialogs::host::open_held(app, dialog, relink).ok_or("no window")?;
    Ok(Value::Null)
}

/// The relink rule: one `links.relink` call with the answer's parameters, and the status it earns. OK is refused in
/// another document, and in the opening document after File > Revert has replaced its content.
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
    let r = app.run(CMD, params.clone())?;
    let missed: Vec<&str> = r["notFound"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let status = crate::panels::links::relinked_status_missed(r["relinked"].as_array().map_or(0, Vec::len), &missed);
    app.status(crate::panels::links::with_warnings(status, &r));
    Ok(())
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
    links: Vec<Value>,
    scope: String,
    path: String,
    paths: Vec<String>,
    /// The file picker OK asked for, answered in a later pass.
    pick: Option<PickId>,
    held: HeldAnswer<Value>,
}

impl RelinkDialog {
    fn new(document: (u64, u64), ids: Vec<Value>, links: Vec<Value>) -> Self {
        RelinkDialog {
            id: dialog_id(KEY),
            document,
            ids,
            links,
            scope: "selected".into(),
            path: String::new(),
            paths: vec![],
            pick: None,
            held: HeldAnswer::new(),
        }
    }

    fn names(&self) -> Vec<String> {
        self.links.iter().map(|l| l["name"].as_str().unwrap_or_default().to_owned()).collect()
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
            let entries: Vec<Value> = self.links.iter().zip(&self.paths).map(|(l, p)| json!({ "ids": l["ids"], "path": p })).collect();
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
        let paths = &self.paths;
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
        Some(json!({ "ids": self.ids, "links": self.links, "scope": self.scope, "path": self.path, "paths": self.paths }))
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
