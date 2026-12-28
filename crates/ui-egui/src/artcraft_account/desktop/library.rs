//! Window › ArtCraft Library: the pictures and folders of the signed-in person's own ArtCraft account, and placing one of
//! them in the document.
//!
//! The shared panel ([`LibraryPanel`]) draws the lists and reports the presses. This module asks the service
//! ([`Library`]) on threads of their own, through [`Runtime::start`], and gives the panel what came back. An answer whose
//! task was given up is dropped.
//!
//! Everything is kept in memory only, and only for the account that is signed in: another account, a sign-out, a locked
//! password storage and turning ArtCraft off give up every request and forget the lists. Nothing is asked before the
//! panel is shown to the person, and nothing while automation drives the window.
//!
//! A picture is placed as an embedded image named [`NAME`], from memory and in one undo step. No address, account name,
//! identifier or title goes into the document, a recorded action, the status bar or the log.

use std::collections::{HashMap, HashSet};

use craft::artcraft_account::{
    CancelToken, Error, ErrorKind, Folder, FolderId, Library, LibraryPage, LibraryView as Listed, NextPage, Picture, PictureFormat, Secret,
    WebPage as Address,
};
use craft::artcraft_ui::{
    Account, AccountAction, Balance, LibraryAction, LibraryFolder, LibraryFolderId, LibraryFolders, LibraryPanel, LibraryPicture, LibraryPictureId,
    LibraryPlacing, LibraryShown, LibraryStage, LibraryState, LibraryTrouble, LibraryView, PlaceProblem, SignedIn, SmallPicture,
};
use craft::automation::access::{AMBIGUOUS, Target, describe};
use craft::behavior::IconId;
use craft::i18n::{DateTime, TimeZone};
use craft::theme::variant::Tone;
use craft::ui::contract::{Show as _, ShowContainer as _};
use craft::ui::notices::{Notice, NoticeAction, NoticeIcon, NoticeLayout};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::access::Role;
use craft::ui::runtime::egui::access::{Declared, NodeKey, name};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::sections::Panel;
use egui::accesskit::Role as NodeRole;
use egui::{ColorImage, Context, LayerId, Pos2, Rect, TextureOptions, Ui};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::ImagePolicies;
use vectorcraft_engine::cmd::place::PlaceRead;

use super::{News, Place, Runtime, Seen, Who, act_from_panel, by_person, host, read_anew, read_when_due, start_reading};
use crate::artcraft_account::PAGE;
use crate::panels::ARTCRAFT_LIBRARY_ID;
use crate::placing::{Insertion, Placed};
use crate::{VectorcraftApp, prefs_dialog};

/// The most small pictures that are loaded at once.
const SMALL_AT_ONCE: usize = 6;

/// The longest side of a small picture in pixels. One is 256 pixels wide, and a tall strip is much longer.
const SMALL_SIDE: usize = 2048;

/// The name of a placed picture.
const NAME: &str = "Picture";

/// The way to the pictures of one signed-in account.
pub(super) struct Opened {
    id: String,
    session: Secret,
    library: Library,
}

impl Opened {
    /// `library` reads the pictures of the account `id` with `session`.
    pub(super) const fn new(id: String, session: Secret, library: Library) -> Self {
        Self { id, session, library }
    }
}

/// What a job of the panel brings.
pub(super) enum Answer {
    List(Box<Result<LibraryPage, Error>>),
    Folders(Result<Vec<Folder>, Error>),
    /// A small picture. `None` when there is none, or it could not be loaded.
    Small(Option<ColorImage>),
    /// The params that place the downloaded picture.
    Fetched(Result<Value, PlaceProblem>),
    /// The picture, decoded and ready to be placed.
    Read(Option<Box<PlaceRead>>),
}

/// A request that runs. Dropping it gives it up, and its answer is dropped.
struct Task {
    job: u64,
    cancel: CancelToken,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// How far the picture that is being placed has come.
enum Step {
    /// It is being downloaded or decoded.
    Running(Task),
    Fetched(Value),
    Read(Box<PlaceRead>),
}

/// The picture that is being placed.
struct Placing {
    id: LibraryPictureId,
    /// The document it was asked for, and where new art went in it then.
    document: Drawing,
    insertion: Insertion,
    step: Step,
}

/// A document, as it is until File › Revert.
#[derive(Clone, Copy, PartialEq)]
struct Drawing {
    uid: u64,
    reverts: u64,
}

impl Drawing {
    fn active(app: &VectorcraftApp) -> Option<Self> {
        app.session.active().map(|st| Self { uid: st.uid, reverts: st.reverts })
    }
}

/// What the panel knows and asks for.
#[derive(Default)]
pub(super) struct Shelf {
    /// The identifier of the account the rest is about. `None` while nobody is signed in.
    of: Option<String>,
    opened: Option<Opened>,
    /// The session the service refused last. It is not used again.
    refused: Option<Secret>,
    view: LibraryView,
    state: LibraryState,
    /// The pictures of the list.
    pictures: HashMap<LibraryPictureId, Picture>,
    /// The panel's key of each folder seen so far. A folder keeps its key when the names are read again.
    folder_keys: HashMap<FolderId, LibraryFolderId>,
    /// Where the list goes on.
    next: Option<NextPage>,
    /// Refresh was pressed: the lists are read again once the reading of the sign-in that it started has the session.
    awaits_reading: bool,
    list: Option<Task>,
    folders: Option<Task>,
    small: Vec<(LibraryPictureId, Task)>,
    placing: Option<Placing>,
    /// When the panel was last drawn.
    pub(super) seen: Seen,
    /// Where the panel stands in the main window. `None` in a window of its own.
    body: Option<(LayerId, Rect)>,
    lead: Lead,
}

/// Who acts on the window: the person or automation.
#[derive(Default)]
struct Lead {
    /// Whether automation, and not the person, last gave input or changed which panels show.
    automated: bool,
    /// The main window's pass in which automation last did.
    acted: Option<u64>,
    /// Whether the panel was in view when the window was last drawn, or when automation took over from the person.
    showed: bool,
    /// A pass since the last frame began had injected input.
    injected: bool,
    /// The commands that run now were fired in a frame with injected input.
    relays: bool,
}

impl Shelf {
    /// A reading of the sign-in found the way to the account's pictures. With another session than before, or none, the
    /// lists are read again. `false` when it is the session that the service refused.
    pub(super) fn open(&mut self, opened: Opened) -> bool {
        if self.refused.as_ref() == Some(&opened.session) {
            return false;
        }
        if self.opened.as_ref().is_none_or(|before| before.id != opened.id || before.session != opened.session) {
            if self.of.as_ref() == Some(&opened.id) {
                let shown = std::mem::take(&mut self.view.shown);
                let folders = std::mem::take(&mut self.view.folders);
                let folder_keys = std::mem::take(&mut self.folder_keys);
                self.clear_lists();
                (self.view.shown, self.view.folders, self.folder_keys) = (shown, folders, folder_keys);
            } else {
                self.clear()
            }
            self.opened = Some(opened);
        }
        self.awaits_reading = false;
        true
    }

    /// The shown list and the folders are read again after the sign-in. What is there stays until then.
    fn await_reading(&mut self) {
        self.view.stage = LibraryStage::Loading;
        self.next = None;
        self.list = None;
        self.folders = None;
        self.retry_folder_names();
        self.awaits_reading = true;
    }

    fn retry_folder_names(&mut self) {
        if self.view.folders == LibraryFolders::Failed {
            self.view.folders = LibraryFolders::Loading;
        }
    }

    /// Clears the lists while a sign-in reading or a picture being placed goes on.
    fn clear_lists(&mut self) {
        let awaits_reading = self.awaits_reading;
        let (placing, shown) = (self.placing.take(), std::mem::take(&mut self.view.placing));
        self.clear();
        self.awaits_reading = awaits_reading;
        (self.placing, self.view.placing) = (placing, shown);
    }

    /// Gives up every request and forgets the lists and the small pictures.
    fn clear(&mut self) {
        let Self { of, opened, refused, seen, body, lead, .. } = std::mem::take(self);
        *self = Self { of, opened, refused, seen, body, lead, ..Self::default() };
    }

    /// Makes the shelf about the account `signed_in`.
    fn follow(&mut self, signed_in: Option<String>) {
        if self.of == signed_in {
            return;
        }
        self.clear();
        self.of = signed_in;
        self.opened.take_if(|opened| Some(&opened.id) != self.of.as_ref());
    }

    /// The way to the pictures of the account the shelf is about. A reading can have found another account's already.
    pub(super) fn library(&self) -> Option<Library> {
        self.opened.as_ref().filter(|opened| Some(&opened.id) == self.of.as_ref()).map(|opened| opened.library.clone())
    }

    /// The shown list as the service names it. `None` for a folder it does not know.
    fn listed(&self) -> Option<Listed> {
        match &self.view.shown {
            LibraryShown::AllPictures => Some(Listed::AllPictures),
            LibraryShown::NotInFolder => Some(Listed::NotInFolder),
            LibraryShown::Folder(key) => self.folder_keys.iter().find(|(_, known)| *known == key).map(|(id, _)| Listed::Folder(id.clone())),
            _ => None,
        }
    }

    /// Lists `shown` from its first page on, with nothing in it yet.
    fn list_anew(&mut self, shown: LibraryShown) {
        self.view.shown = shown;
        self.view.pictures.clear();
        self.view.unreadable = 0;
        self.view.stage = LibraryStage::Loading;
        self.pictures.clear();
        self.next = None;
        self.list = None;
        // Their tiles are gone, and the new ones need the room.
        for (id, _) in self.small.drain(..) {
            self.state.forget(&id);
        }
    }

    fn add(&mut self, page: LibraryPage, first: bool) {
        if first {
            self.view.pictures.clear();
            self.view.unreadable = 0;
            self.pictures.clear();
        }
        for picture in page.pictures {
            let id = LibraryPictureId::new(&picture.id);
            self.view.pictures.push(shown_picture(&id, &picture));
            self.pictures.insert(id, picture);
        }
        self.view.unreadable += page.unreadable;
        self.view.stage = if page.next.is_some() { LibraryStage::More } else { LibraryStage::Complete };
        self.next = page.next;
    }

    /// Takes back what automation did in the panel in this pass: a picture it selected, and what `pressed` controls changed.
    /// `before` is the state before the pass. A selected picture that left the list stays unselected.
    fn undo_presses(&mut self, before: LibraryState, pressed: bool) {
        let (was, is) = (before.selected(), self.state.selected());
        let is_listed = was.is_none_or(|id| self.pictures.contains_key(id));
        if pressed || (was != is && (is.is_some() || is_listed)) {
            self.state = before;
        }
    }

    fn name_folders(&mut self, folders: Vec<Folder>) -> LibraryFolders {
        let named = folders.into_iter().map(|folder| {
            let next = self.folder_keys.len();
            let key = self.folder_keys.entry(folder.id).or_insert_with(|| LibraryFolderId::new(&next.to_string()));
            LibraryFolder::new(key.clone(), &folder.name, folder.depth)
        });
        LibraryFolders::Ready(named.collect())
    }
}

#[cfg(test)]
impl Shelf {
    /// Whether a downloaded picture waits to be decoded.
    pub(super) fn placing_waits(&self) -> bool {
        self.placing.as_ref().is_some_and(|placing| matches!(placing.step, Step::Fetched(_)))
    }

    pub(super) fn folders_are_named(&self) -> bool {
        self.folders.is_none() && matches!(self.view.folders, LibraryFolders::Ready(_))
    }

    /// Whether the whole list, the folders and the small pictures came, and no request of the panel is on its way.
    pub(super) fn is_loaded(&self) -> bool {
        self.list.is_none() && self.is_listed() && self.folders_are_named() && self.small.is_empty() && self.placing.is_none()
    }

    pub(super) fn folders_failed(&self) -> bool {
        self.view.folders == LibraryFolders::Failed
    }

    /// Where the panel was last drawn in the main window.
    pub(super) fn stands_at(&self) -> Option<Rect> {
        self.body.map(|(_, body)| body)
    }

    /// Has the panel stand at `rect` of `layer` until it is drawn again.
    pub(super) fn stand_at(&mut self, layer: LayerId, rect: Rect) {
        self.body = Some((layer, rect));
    }

    /// The title of the selected picture.
    pub(super) fn selected_title(&self) -> Option<&str> {
        self.pictures.get(self.state.selected()?)?.title.as_deref()
    }

    /// Whether the whole list was read.
    pub(super) fn is_listed(&self) -> bool {
        self.view.stage == LibraryStage::Complete
    }
}

/// `picture` as the panel shows it.
fn shown_picture(id: &LibraryPictureId, picture: &Picture) -> LibraryPicture {
    let mut shown = LibraryPicture::new(id.clone());
    if let Some(title) = &picture.title {
        shown = shown.title(title);
    }
    if let Some(created) = picture.created {
        shown = shown.made(DateTime::from_system(created, TimeZone::Local));
    }
    if picture.format == Some(PictureFormat::WebP) { shown.webp() } else { shown }
}

impl Runtime {
    /// Runs `work` for the panel on a thread of its own.
    fn library_task(&mut self, ctx: &Context, work: impl FnOnce(&CancelToken) -> Answer + Send + 'static) -> Task {
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let job = self.start(ctx, move |report| report.send(News::Library(work(&stop))));
        Task { job, cancel }
    }

    /// Reads the first page of the shown list. Pictures that are there stay until it came.
    fn first_page(&mut self, ctx: &Context) {
        let (Some(library), Some(list)) = (self.library.library(), self.library.listed()) else { return };
        self.library.view.stage = LibraryStage::Loading;
        self.library.next = None;
        self.library.awaits_reading = false;
        self.library.list = Some(self.library_task(ctx, move |cancel| Answer::List(Box::new(library.first_page(&list, cancel)))));
    }

    fn next_page(&mut self, ctx: &Context) {
        let (Some(library), Some(next)) = (self.library.library(), self.library.next.clone()) else { return };
        self.library.view.stage = LibraryStage::LoadingMore;
        self.library.list = Some(self.library_task(ctx, move |cancel| Answer::List(Box::new(library.next_page(&next, cancel)))));
    }

    /// Reads the names of the folders. The names that are there stay until the new ones came.
    fn read_folders(&mut self, ctx: &Context) {
        let Some(library) = self.library.library() else { return };
        if self.library.folders.is_some() {
            return;
        }
        self.library.retry_folder_names();
        self.library.folders = Some(self.library_task(ctx, move |cancel| Answer::Folders(library.folders(cancel))));
    }

    /// Loads the small pictures of the tiles in view, [`SMALL_AT_ONCE`] at a time. The panel lists the others again.
    fn load_small(&mut self, ctx: &Context) {
        for id in self.library.state.take_wanted() {
            let (Some(library), Some(picture)) = (self.library.library(), self.library.pictures.get(&id)) else {
                self.library.state.forget(&id);
                continue;
            };
            if !picture.has_thumbnail() {
                self.library.state.give(id, SmallPicture::Failed);
            } else if self.library.small.len() < SMALL_AT_ONCE {
                let picture = picture.clone();
                let task = self.library_task(ctx, move |cancel| Answer::Small(small_picture(&library, &picture, cancel)));
                self.library.small.push((id, task));
            } else {
                self.library.state.forget(&id);
            }
        }
    }
}

/// Downloads and decodes the small version of `picture`.
fn small_picture(library: &Library, picture: &Picture, cancel: &CancelToken) -> Option<ColorImage> {
    let file = library.thumbnail(picture, cancel).ok()??;
    let image = craft_image_codecs::decode(&file.bytes).ok()?;
    let size = [image.width() as usize, image.height() as usize];
    Some(no_side_over(SMALL_SIDE, ColorImage::from_rgba_unmultiplied(size, &image.to_rgba8())))
}

/// `image`, or every second, third or further pixel of it when a side is longer than `most`: a graphics card takes no
/// texture with a longer side than its own limit.
pub(super) fn no_side_over(most: usize, image: ColorImage) -> ColorImage {
    let [width, height] = image.size;
    let step = width.max(height).div_ceil(most).max(1);
    if step == 1 {
        return image;
    }
    let rows = image.pixels.chunks_exact(width).step_by(step);
    let pixels = rows.flat_map(|row| row.iter().step_by(step).copied()).collect();
    ColorImage::new([width.div_ceil(step), height.div_ceil(step)], pixels)
}

/// Downloads `picture` and makes the params that place it.
fn fetch(library: &Library, picture: &Picture, cancel: &CancelToken) -> Result<Value, PlaceProblem> {
    match library.download(picture, cancel) {
        Ok(file) => Ok(json!({"name": NAME, "dataBase64": vectorcraft_format::base64_encode(&file.bytes)})),
        Err(error) => Err(match error.kind {
            ErrorKind::Gone => PlaceProblem::Gone,
            ErrorKind::TooLarge => PlaceProblem::TooLarge,
            ErrorKind::NotAPicture => PlaceProblem::Unreadable,
            _ => PlaceProblem::NotDownloaded,
        }),
    }
}

/// How many passes run, at most, until the window shows what a pass or a command changed.
const TAKES_EFFECT: u64 = 2;

/// The number of the main window's pass that runs or comes next.
fn main_pass(app: &VectorcraftApp) -> u64 {
    app.ui_ctx.as_ref().map_or(0, |ctx| ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT))
}

/// Whether what automation did last may still have to take effect.
fn automation_just_acted(app: &VectorcraftApp) -> bool {
    app.artcraft_account.library.lead.acted.is_some_and(|at| main_pass(app) <= at + TAKES_EFFECT)
}

/// [`by_person`] for a command that can open the panel. A command that injected input chose in a menu or in the command
/// palette runs after the pass of that input, and is not the person's.
pub(crate) fn opened_by_person(app: &VectorcraftApp) -> bool {
    by_person(app) && !app.artcraft_account.library.lead.relays
}

/// Before (`begins`) and after the commands run that the last frame fired.
pub(crate) fn relays(app: &mut VectorcraftApp, begins: bool) {
    let lead = &mut app.artcraft_account.library.lead;
    lead.relays = std::mem::take(&mut lead.injected) && begins;
}

/// The person (`person`) or automation changes which panels show.
pub(crate) fn led_by(app: &mut VectorcraftApp, person: bool) {
    let (pass, shows) = (main_pass(app), crate::panel_docking::panel_body_shown(app, ARTCRAFT_LIBRARY_ID));
    let lead = &mut app.artcraft_account.library.lead;
    if !person {
        lead.showed = shows && (lead.showed || !lead.automated);
        lead.acted = Some(pass);
    }
    lead.automated = !person;
}

/// A pass begins to draw the window's panels, with input when `has_input`. The person's input takes over from
/// automation once what that did has taken effect.
pub(crate) fn panels_begin(app: &mut VectorcraftApp, ctx: &Context, has_input: bool) {
    if !by_person(app) {
        led_by(app, false);
    } else if has_input && !automation_just_acted(app) {
        led_by(app, true);
    }
    let hidden = crate::panel_docking::open(&app.ui, ARTCRAFT_LIBRARY_ID) && !app.artcraft_account.library.lead.showed;
    if hidden && automation_just_acted(app) {
        ctx.request_repaint();
    }
}

/// Whether the panel comes into view in this pass by what automation did: a key, the pointer at the window's edge or a
/// command that shows hidden panels.
pub(crate) fn comes_by_automation(app: &VectorcraftApp) -> bool {
    let lead = &app.artcraft_account.library.lead;
    lead.automated && !lead.showed && crate::panel_docking::panel_body_shown(app, ARTCRAFT_LIBRARY_ID)
}

/// Keeps whether the panel is in view, once the window's panels were drawn.
pub(crate) fn panels_drawn(app: &mut VectorcraftApp) {
    app.artcraft_account.library.lead.showed = crate::panel_docking::panel_body_shown(app, ARTCRAFT_LIBRARY_ID);
}

/// Whether the window's access tree can hold the panel: it is in view, or it was a moment ago.
fn is_in_tree(app: &VectorcraftApp) -> bool {
    let shelf = &app.artcraft_account.library;
    let drawn = shelf.body.is_some() && shelf.seen.drawn.is_some_and(|at| main_pass(app) <= at + TAKES_EFFECT);
    drawn || crate::panel_docking::panel_body_shown(app, ARTCRAFT_LIBRARY_ID)
}

/// `text` as `ui.find` compares it: without outer spaces and one colon at its end.
fn plain(text: &str) -> &str {
    let text = text.trim();
    text.strip_suffix(':').unwrap_or(text).trim()
}

/// Whether `text` is the title of a listed picture or the name of a folder.
fn is_listed(app: &VectorcraftApp, text: &str) -> bool {
    let view = &app.artcraft_account.library.view;
    let wanted = plain(text);
    let is = |name: &str| plain(name) == wanted;
    let folder = matches!(&view.folders, LibraryFolders::Ready(folders) if folders.iter().any(|folder| is(&folder.name)));
    !wanted.is_empty() && (folder || view.pictures.iter().any(|picture| picture.title.as_deref().is_some_and(is)))
}

/// Whether `text` names the account that is signed in.
fn names_account(app: &VectorcraftApp, text: &str) -> bool {
    let Some(Account::SignedIn(signed_in)) = &app.artcraft_account.account else { return false };
    // The name has its "@".
    text.to_lowercase().contains(&signed_in.name.as_str().to_lowercase())
}

/// How far up the window's access tree a control is looked for.
const DEEPEST: usize = 256;

/// Whether the point `center` of the main window lies in the panel. A dialog, a menu or another panel can lie over it.
fn lies_in_panel(app: &VectorcraftApp, ctx: &Context, center: Pos2) -> bool {
    app.artcraft_account.library.body.is_some_and(|(layer, body)| body.contains(center) && ctx.layer_id_at(center).is_none_or(|top| top == layer))
}

/// How a request of automation is answered when hidden controls match it.
pub(crate) enum Reach {
    /// As when no control matches.
    Missing,
    /// With this description of the one control that is not hidden, for `ui.find`.
    Found(Value),
    /// With the one control that is not hidden, which this names in the request's place.
    Outside(Value),
    /// With this error about the controls that are not hidden.
    Refused(String),
}

/// How the request `method` of automation that names a control with `target` (`name`, `role`, `within` and `index`, or
/// `label` or `id`) is answered, so that it neither reaches a hidden control nor tells that there is one. The controls of
/// the shown panel are hidden, and for `ui.find` also those of the Generate Image panel. `None` when no hidden control
/// matches: the request goes on as it is.
pub(crate) fn reach(app: &VectorcraftApp, ctx: &Context, target: &Value, method: &str) -> Option<Reach> {
    let (finds, clicks) = (method == "ui.find", method == "ui.click");
    // `ui.find` takes only a name, and refuses the other two whatever matches.
    let fields: &[&str] = if finds { &["name"] } else { &["name", "label", "id"] };
    let names_control = fields.iter().any(|field| !target[*field].is_null());
    let in_library = is_in_tree(app);
    if !names_control || !(in_library || finds) {
        return None;
    }
    // The lookup refuses a wrong field, such as an index past its limit, whatever matches.
    let index = if target["name"].is_null() { None } else { Target::from_params(target).ok()?.index };
    let tree = WindowHost::of(ctx).access_tree(egui::ViewportId::ROOT)?;
    let is_in_generate = if finds { crate::artcraft_generate::hidden_in(app, &tree) } else { None };
    if !in_library && is_in_generate.is_none() {
        return None;
    }
    let lies_in = |key: NodeKey| tree.bounds_of(key).is_some_and(|rect| lies_in_panel(app, ctx, rect.center()));
    let is_part = |key: NodeKey| {
        // A picture that is scrolled out of view lies outside the panel, in a list that lies in it.
        let body = app.artcraft_account.library.body.map(|(_, body)| body.expand(1.0));
        let holds = |above: NodeKey| lies_in(above) && tree.bounds_of(above).zip(body).is_some_and(|(rect, body)| body.contains_rect(rect));
        lies_in(key) || std::iter::successors(tree.parent_of_key(key), |above| tree.parent_of_key(*above)).take(DEEPEST).any(holds)
    };
    // The open Show menu lies over other parts of the window. The control that opened it names it in the tree.
    let opened = tree.update().nodes.iter().map(|(id, node)| (NodeKey::from_raw(id.0), node));
    let opened = opened.filter(|(key, _)| tree.expanded_of(*key) == Some(true) && is_part(*key));
    let mut pending: Vec<NodeKey> = opened.flat_map(|(_, node)| node.controls()).map(|id| NodeKey::from_raw(id.0)).collect();
    let mut menu = HashSet::new();
    while let Some(key) = pending.pop() {
        if menu.insert(key) {
            pending.extend(tree.children_of(key));
        }
    }
    // Another panel can lie over this one, whose words then stay in the tree.
    let is_below =
        |key: NodeKey| app.artcraft_account.library.body.zip(tree.bounds_of(key)).is_some_and(|((_, body), rect)| body.contains(rect.center()));
    // A tooltip of the panel can reach past its edge. It shows for the control under the pointer or the one with the focus.
    let has_tooltip = ctx.input(|input| input.pointer.hover_pos()).is_some_and(|at| lies_in_panel(app, ctx, at))
        || ctx.memory(|memory| memory.focused()).is_some_and(|id| is_part(NodeKey::from_raw(id.accesskit_id().0)));
    let in_tooltip = |key: NodeKey| {
        let is_tooltip = |key: NodeKey| tree.role_of(key) == Some(Role::Node(NodeRole::Tooltip));
        std::iter::successors(Some(key), |above| tree.parent_of_key(*above)).take(DEEPEST).any(is_tooltip)
    };
    let shows_library = |key: NodeKey| is_below(key) || (has_tooltip && in_tooltip(key));
    // A control elsewhere can have the name of a picture or of the account by chance.
    let names_own = |name: &str| names_account(app, name) || is_listed(app, name);
    let is_of_library =
        |key: NodeKey| is_part(key) || menu.contains(&key) || name(&tree, key).is_some_and(|name| names_own(name) && shows_library(key));
    let is_hidden = |key: NodeKey| (in_library && is_of_library(key)) || is_in_generate.as_ref().is_some_and(|is_in| is_in(key));
    let text = |field: &str| target[field].as_str();
    let is_named = |key: NodeKey, wanted: &str| name(&tree, key).is_some_and(|name| plain(name) == plain(wanted));
    let has_role =
        |key: NodeKey, wanted: &str| matches!(tree.role_of(key), Some(Role::Node(role)) if format!("{role:?}").eq_ignore_ascii_case(wanted));
    let lies_within = |key: NodeKey, wanted: &str| {
        std::iter::successors(tree.parent_of_key(key), |above| tree.parent_of_key(*above)).take(DEEPEST).any(|above| is_named(above, wanted))
    };
    let label = text("label").map(str::to_lowercase);
    let raw = target["id"].as_u64().or_else(|| text("id")?.parse().ok());
    let is_meant = |key: NodeKey| {
        if let Some(wanted) = text("name") {
            is_named(key, wanted)
                && text("role").is_none_or(|role| has_role(key, role))
                && text("within").is_none_or(|within| lies_within(key, within))
        } else if let Some(wanted) = &label {
            tree.name_of(key).is_some_and(|name| name.to_lowercase() == *wanted)
        } else {
            raw == Some(key.raw()) || text("id").is_some_and(|id| tree.key_of(key) == Some(id))
        }
    };
    let matching: Vec<NodeKey> = tree.keys().into_iter().filter(|key| is_meant(*key)).collect();
    let outside: Vec<NodeKey> = matching.iter().copied().filter(|key| !is_hidden(*key)).collect();
    if outside.len() == matching.len() {
        return None;
    }
    if text("name").is_some() {
        // The place of the control among all that match, which the lookup counts.
        let at = |key: NodeKey| matching.iter().position(|other| *other == key);
        let named = |key: NodeKey| match at(key) {
            _ if finds => Reach::Found(describe(&tree, key)),
            Some(at) => Reach::Outside(with(target, "index", json!(at))),
            None => Reach::Missing,
        };
        return Some(match (index, outside.as_slice()) {
            (_, []) => Reach::Missing,
            (None, [only]) => named(*only),
            (None, several) => Reach::Refused(format!("{AMBIGUOUS} ({}): add `role`, `within` or `index`", several.len())),
            (Some(index), several) => match several.get(index) {
                Some(key) => named(*key),
                None => Reach::Refused(format!("index {index} is past the {} matching controls", several.len())),
            },
        });
    }
    if outside.is_empty() {
        return Some(Reach::Missing);
    }
    // The answers of the lookup. A click by its label goes to the one control that takes it.
    let takes_click = |key: &NodeKey| tree.declares_key(*key, Declared::Click);
    let by_label = text("label");
    let usable: Vec<NodeKey> = match by_label {
        Some(_) if clicks => outside.iter().copied().filter(|key| !tree.is_disabled_key(*key) && takes_click(key)).collect(),
        _ => outside.clone(),
    };
    Some(match (usable.as_slice(), by_label) {
        ([only], _) => Reach::Outside(with(&with(target, "label", Value::Null), "id", json!(only.raw().to_string()))),
        ([], _) => {
            let why = if outside.iter().any(takes_click) { "disabled" } else { "not clickable" };
            Reach::Refused(format!("the widget labelled {:?} is {why}", by_label.unwrap_or_default()))
        }
        (several, Some(label)) => Reach::Refused(format!("{} widgets are labelled {label:?}; name one by id", several.len())),
        (several, None) => Reach::Refused(format!("{} widgets are keyed {:?}; name one by id", several.len(), text("id").unwrap_or_default())),
    })
}

/// `target` with `value` as its `field`.
fn with(target: &Value, field: &str, value: Value) -> Value {
    let mut target = target.clone();
    target[field] = value;
    target
}

/// Draws the panel.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let shelf = &mut app.artcraft_account.library;
    // Injected input on its tab or icon brings the panel up in the same pass, after which the change is taken back.
    if shelf.lead.automated && !shelf.lead.showed {
        shelf.body = None;
        return;
    }
    let in_main_window = ui.ctx().viewport_id() == egui::ViewportId::ROOT;
    app.artcraft_account.library.body = in_main_window.then(|| (ui.layer_id(), ui.max_rect()));
    if host(app).is_none() {
        return turned_off(app, ui);
    }
    let ctx = ui.ctx().clone();
    follow(app);
    read_when_due(app, &ctx, Place::Library);
    load_first(app, &ctx);
    let (document_open, can_generate) = (app.session.active().is_some(), crate::artcraft_generate::listed(app));
    let automated = !by_person(app);
    let runtime = &mut app.artcraft_account;
    let Some(account) = &runtime.account else {
        let unread = runtime.unread;
        if not_known(ui, unread) && by_person(app) {
            start_reading(app, &ctx, true);
        }
        return;
    };
    let shelf = &mut runtime.library;
    (shelf.view.document_open, shelf.view.can_generate) = (document_open, can_generate);
    let before = automated.then(|| shelf.state.clone());
    let action = LibraryPanel::new(crate::os_window::name(), account, &shelf.view, &mut shelf.state, &mut runtime.notices).show(ui);
    if let Some(before) = before {
        shelf.undo_presses(before, action.is_some());
        return;
    }
    app.artcraft_account.load_small(&ctx);
    if let Some(action) = action {
        act(app, &ctx, action);
        // The panel announces what the view holds in the next pass as the answer.
        ctx.request_repaint();
    }
}

/// One notice in the middle of the panel. Whether its button was pressed.
fn notice(ui: &mut Ui, text: &'static str, button: Option<&'static str>) -> bool {
    let shown = Panel::new(tl!("ArtCraft Library")).show(ui, |ui, _| {
        crate::panels::notice_frame(ui, |ui| {
            let mut notice =
                Notice::new(Tone::Neutral, text).icon(NoticeIcon::Custom(IconSpec::svg(IconId::new("image")))).layout(NoticeLayout::Centred);
            if let Some(button) = button {
                notice = notice.action(NoticeAction::new(button));
            }
            notice.show(ui).action.is_some()
        })
        .unwrap_or_default()
    });
    shown.inner.unwrap_or_default()
}

/// The panel while ArtCraft is off in this app, or the host keeps no sign-in.
fn turned_off(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.services.artcraft.is_none() {
        let text = tl!("This window cannot use your ArtCraft account. Your pictures are on ArtCraft's website.");
        if notice(ui, text, Some(tl!("Open Library on Website"))) && by_person(app) {
            app.open_url(Address::Library.address());
        }
        return;
    }
    let text = tl!("This app does not use ArtCraft now. Turn it on in Preferences to see the pictures in your ArtCraft account.");
    if notice(ui, text, Some(tl!("Open Preferences"))) && by_person(app) {
        prefs_dialog::open(app, Some(PAGE));
    }
}

/// The panel while it is not known who is signed in. Whether Try Again was pressed.
fn not_known(ui: &mut Ui, unread: bool) -> bool {
    if unread {
        notice(ui, tl!("This computer's list of signed-in accounts could not be read."), Some(tl!("Try Again")))
    } else {
        notice(ui, tl!("Checking your ArtCraft sign-in…"), None)
    }
}

/// Makes the shelf about the account that is signed in now.
fn follow(app: &mut VectorcraftApp) {
    let runtime = &mut app.artcraft_account;
    // Until a confirmed sign-in is saved, the page names the new account while the session is still the old one's.
    let saving = runtime.sign_in.as_ref().is_some_and(|sign_in| sign_in.dialog.is_none());
    let signed_in = matches!(runtime.account, Some(Account::SignedIn(_))) && !saving;
    let id = runtime.shown.clone().filter(|_| signed_in);
    runtime.library.follow(id);
}

/// Starts the first reading of the lists, once the way to them is known. After Refresh it waits for the sign-in that is
/// being read, and goes on with the open session when that reading ends without one.
fn load_first(app: &mut VectorcraftApp, ctx: &Context) {
    let runtime = &mut app.artcraft_account;
    let shelf = &runtime.library;
    if shelf.of.is_none() || shelf.list.is_some() || shelf.view.stage != LibraryStage::Loading {
        return;
    }
    let (opened, reading) = (shelf.library().is_some(), runtime.read.is_some());
    if shelf.awaits_reading && reading {
        return;
    }
    if opened && by_person(app) {
        app.artcraft_account.first_page(ctx);
        app.artcraft_account.read_folders(ctx);
    } else if !opened && !reading {
        app.artcraft_account.library.view.stage = LibraryStage::Failed(LibraryTrouble::Failed);
    }
}

/// Before the jobs' news is taken: a closed panel forgets its lists and gives up their requests, so that no late answer
/// asks for more. A picture that is being placed goes on.
pub(super) fn forget_closed(app: &mut VectorcraftApp) {
    if crate::panel_docking::open(&app.ui, ARTCRAFT_LIBRARY_ID) {
        return;
    }
    let shelf = &mut app.artcraft_account.library;
    let listed = shelf.list.is_some()
        || shelf.folders.is_some()
        || shelf.view.stage != LibraryStage::Loading
        || !shelf.view.pictures.is_empty()
        || shelf.view.unreadable != 0
        || !matches!(shelf.view.shown, LibraryShown::AllPictures)
        || matches!(shelf.view.folders, LibraryFolders::Ready(_));
    let told = shelf.placing.is_none() && shelf.view.placing != LibraryPlacing::No;
    if told {
        shelf.view.placing = LibraryPlacing::No;
    }
    if listed || told {
        shelf.clear_lists();
    }
}

/// Once a frame, also in a window without an ArtCraft account: keeps whether this pass has injected input.
pub(super) fn note_input(app: &mut VectorcraftApp) {
    app.artcraft_account.library.lead.injected |= !by_person(app);
}

/// Forgets the small pictures, which were uploaded to a graphics context that was replaced. The panel lists the ones in
/// view again.
pub(crate) fn context_replaced(app: &mut VectorcraftApp) {
    let shelf = &mut app.artcraft_account.library;
    shelf.small.clear();
    shelf.state = LibraryState::new();
}

/// Once a frame: follows the account and goes on with a picture that is being placed.
pub(super) fn tick(app: &mut VectorcraftApp, ctx: &Context) {
    follow(app);
    go_on_placing(app, ctx);
}

/// Takes the answer of the job `job`, or its end without one: its thread did not start, or it panicked.
pub(super) fn take(app: &mut VectorcraftApp, ctx: &Context, job: u64, answer: Option<Answer>) {
    let shelf = &mut app.artcraft_account.library;
    if shelf.list.take_if(|task| task.job == job).is_some() {
        let page = if let Some(Answer::List(page)) = answer { Some(*page) } else { None };
        take_list(app, ctx, page);
    } else if shelf.folders.take_if(|task| task.job == job).is_some() {
        match answer {
            Some(Answer::Folders(Ok(folders))) => shelf.view.folders = shelf.name_folders(folders),
            Some(Answer::Folders(Err(error))) if error.kind == ErrorKind::Auth => session_refused(app, ctx),
            // The names from before are better than none.
            _ if matches!(shelf.view.folders, LibraryFolders::Ready(_)) => {}
            _ => shelf.view.folders = LibraryFolders::Failed,
        }
    } else if let Some(at) = shelf.small.iter().position(|(_, task)| task.job == job) {
        let (id, _) = shelf.small.remove(at);
        let small = match answer {
            Some(Answer::Small(Some(image))) => SmallPicture::Ready(ctx.load_texture("artcraft library picture", image, TextureOptions::LINEAR)),
            _ => SmallPicture::Failed,
        };
        shelf.state.give(id, small);
    } else if let Some(placing) = shelf.placing.take_if(|placing| matches!(&placing.step, Step::Running(task) if task.job == job)) {
        let step = match answer {
            Some(Answer::Fetched(Ok(params))) => Step::Fetched(params),
            Some(Answer::Read(Some(read))) => Step::Read(read),
            Some(Answer::Fetched(Err(problem))) => return not_placed(app, placing.id, problem),
            Some(Answer::Read(None)) => return not_placed(app, placing.id, PlaceProblem::Unreadable),
            _ => return not_placed(app, placing.id, PlaceProblem::NotDownloaded),
        };
        shelf.placing = Some(Placing { step, ..placing });
    }
}

/// Shows the page that came, or why none did.
fn take_list(app: &mut VectorcraftApp, ctx: &Context, page: Option<Result<LibraryPage, Error>>) {
    let runtime = &mut app.artcraft_account;
    let shelf = &mut runtime.library;
    let first = shelf.view.stage == LibraryStage::Loading;
    if let Some(page) = &page {
        // Any answer of the service shows that there is a connection.
        shelf.view.offline = page.as_ref().is_err_and(|error| error.kind == ErrorKind::Network);
    }
    let trouble = match page {
        Some(Ok(page)) => {
            let mut other = false;
            if shelf.of.as_ref() != Some(&page.account.id)
                && let Some(who) = Who::new(page.account.id.clone(), &page.account.username)
            {
                // The service says whose session it is.
                other = shelf.of.is_some();
                shelf.of = Some(who.id.clone());
                if let Some(opened) = &mut shelf.opened {
                    opened.id.clone_from(&who.id);
                }
                // Whoever asks with the sign-in read before would ask for the other account.
                runtime.login.take_if(|login| login.person.id != who.id);
                runtime.shown = Some(who.id);
                runtime.account = Some(Account::SignedIn(SignedIn::new(who.name, Balance::Unknown(None))));
                // The reading that gave this session would bring back the account that the store names for it. One that has
                // not come to its session yet may have another one.
                runtime.read.take_if(|read| read.opened);
            }
            if other {
                // Reuse the first page of All Pictures when switching accounts.
                let reuse_page = first && matches!(shelf.view.shown, LibraryShown::AllPictures);
                shelf.clear();
                if reuse_page {
                    shelf.add(page, true);
                } else {
                    runtime.first_page(ctx);
                }
                return runtime.read_folders(ctx);
            }
            return shelf.add(page, first);
        }
        Some(Err(error)) => match error.kind {
            ErrorKind::Auth => return session_refused(app, ctx),
            ErrorKind::Gone if matches!(shelf.view.shown, LibraryShown::Folder(_)) => {
                shelf.view.folder_gone = true;
                // A reading that runs can still name the folder.
                shelf.folders = None;
                shelf.list_anew(LibraryShown::AllPictures);
                runtime.first_page(ctx);
                return runtime.read_folders(ctx);
            }
            ErrorKind::OtherAccount if !first => {
                shelf.view.folders = LibraryFolders::Loading;
                shelf.folders = None;
                shelf.list_anew(LibraryShown::AllPictures);
                // A picture of the account before is not placed any more.
                shelf.view.placing = LibraryPlacing::No;
                let stopped = shelf.placing.take().is_some();
                runtime.first_page(ctx);
                runtime.read_folders(ctx);
                if stopped {
                    app.status("The picture from your ArtCraft library was not placed.");
                }
                return;
            }
            ErrorKind::RateLimited => LibraryTrouble::Busy,
            _ => LibraryTrouble::Failed,
        },
        None => LibraryTrouble::Failed,
    };
    shelf.view.stage = if first { LibraryStage::Failed(trouble) } else { LibraryStage::MoreFailed(trouble) };
}

/// The service no longer takes the session. The person may have signed in again in another Craft app, so the sign-in is
/// read anew: the account is signed out in the window when the store still holds this session.
fn session_refused(app: &mut VectorcraftApp, ctx: &Context) {
    let shelf = &mut app.artcraft_account.library;
    if let Some(opened) = shelf.opened.take() {
        shelf.refused = Some(opened.session);
    }
    shelf.clear_lists();
    read_anew(app, ctx);
}

/// Does what the person asked for in the panel.
fn act(app: &mut VectorcraftApp, ctx: &Context, action: LibraryAction) {
    let runtime = &mut app.artcraft_account;
    match action {
        LibraryAction::Account(action) => act_on_account(app, ctx, action),
        LibraryAction::Refresh => {
            // Another Craft app can have signed someone else in while the session here still works. A reading that runs
            // already may have the sign-in from before that.
            runtime.library.view.folder_gone = false;
            runtime.library.await_reading();
            runtime.read = None;
            start_reading(app, ctx, true);
        }
        LibraryAction::Show(shown) => {
            runtime.library.view.folder_gone = false;
            runtime.library.list_anew(shown);
            // After Refresh the list waits for the sign-in ([`load_first`]).
            if !runtime.library.awaits_reading {
                runtime.first_page(ctx);
            }
        }
        LibraryAction::LoadMore => runtime.next_page(ctx),
        LibraryAction::RetryFolders => runtime.read_folders(ctx),
        LibraryAction::Place(id) => place(app, ctx, id),
        LibraryAction::CancelPlacing => {
            runtime.library.placing = None;
            runtime.library.view.placing = LibraryPlacing::No;
        }
        LibraryAction::OpenLibrary => app.open_url(Address::Library.address()),
        LibraryAction::OpenGenerate => {
            if let Err(error) = crate::panel_docking::reveal_tool_panel(app, crate::artcraft_generate::ID) {
                app.status(error);
            }
        }
        _ => {}
    }
}

/// Does what the person asked for about the account. The page in Preferences has the dialogs for it.
fn act_on_account(app: &mut VectorcraftApp, ctx: &Context, action: AccountAction) {
    match action {
        // A sign-in is under way, and the page shows how far it is.
        AccountAction::Refresh | AccountAction::TryAgain if app.artcraft_account.sign_in.is_some() => prefs_dialog::go_to(app, PAGE),
        action => act_from_panel(app, ctx, action),
    }
}

/// Starts to place the picture `id` in the active document.
fn place(app: &mut VectorcraftApp, ctx: &Context, id: LibraryPictureId) {
    let (Some(document), Some(insertion)) = (Drawing::active(app), Insertion::of(app)) else { return };
    let runtime = &mut app.artcraft_account;
    let shelf = &runtime.library;
    let (Some(library), Some(picture), None) = (shelf.library(), shelf.pictures.get(&id).cloned(), &shelf.placing) else { return };
    let task = runtime.library_task(ctx, move |cancel| Answer::Fetched(fetch(&library, &picture, cancel)));
    runtime.library.view.placing = LibraryPlacing::Downloading(id.clone());
    runtime.library.placing = Some(Placing { id, document, insertion, step: Step::Running(task) });
}

/// Goes on with a picture that was downloaded or decoded, once the person is not in the middle of something.
fn go_on_placing(app: &mut VectorcraftApp, ctx: &Context) {
    if app.session.script_running() || app.asking_dialog_open() || crate::canvas::edit_in_progress(app) {
        return;
    }
    let arrived = |placing: &mut Placing| !matches!(placing.step, Step::Running(_));
    let Some(Placing { id, document, insertion, step }) = app.artcraft_account.library.placing.take_if(arrived) else { return };
    let Some(st) = app.session.active().filter(|_| Drawing::active(app) == Some(document)) else {
        return not_placed(app, id, PlaceProblem::DocumentChanged);
    };
    let task = match step {
        Step::Running(task) => task,
        Step::Fetched(params) => match app.session.prepare_place(&params) {
            Ok(job) => app.artcraft_account.library_task(ctx, move |_| Answer::Read(job.read().ok().map(Box::new))),
            Err(error) => return refused(app, &error.to_string()),
        },
        Step::Read(read) => {
            // Edit › Color Settings changed since it was decoded.
            let policies = ImagePolicies::of(&st.doc);
            if read.follows(&policies) {
                return finish(app, id, insertion, *read);
            }
            app.artcraft_account.library_task(ctx, move |_| Answer::Read(read.with_policies(policies).ok().map(Box::new)))
        }
    };
    app.artcraft_account.library.placing = Some(Placing { id, document, insertion, step: Step::Running(task) });
}

/// Places the decoded picture in the active document, at its own size or made smaller to fit the first artboard.
fn finish(app: &mut VectorcraftApp, id: LibraryPictureId, insertion: Insertion, read: PlaceRead) {
    let board = app.session.active().and_then(|st| st.doc.artboards.first()).map(|board| board.rect);
    let read = if let Some(board) = board { read.shrunk_into(board) } else { Ok(read) };
    // A picture placed into the document the Home screen covers shows the document again.
    let covered = crate::menus::covered_document(app);
    // It goes where new art went when the person pressed Place, as a file does, and what they changed meanwhile is kept.
    let current = Insertion::of(app);
    let insertion = insertion.or_now(current.as_ref(), app, false);
    insertion.clone().set(app);
    let placed = read.and_then(|read| app.session.place_read(read));
    let report = placed.as_ref().ok().map(|reply| Placed::of(app, reply));
    if let Some(current) = current {
        current.restore_changed(&insertion, app);
    }
    app.sync_views();
    crate::menus::reveal_changed(app, covered);
    if let Err(error) = placed {
        return refused(app, &error.to_string());
    }
    app.artcraft_account.library.view.placing = LibraryPlacing::Placed(id);
    if let Some(report) = report {
        report.report(app);
    }
}

/// The document did not take the picture, for the reason `error`.
fn refused(app: &mut VectorcraftApp, error: &str) {
    app.artcraft_account.library.view.placing = LibraryPlacing::No;
    app.status(format!("Couldn't place {NAME}: {error}"));
}

/// The picture `id` was not placed. The panel says why, and the status bar says it when the panel cannot be seen.
fn not_placed(app: &mut VectorcraftApp, id: LibraryPictureId, problem: PlaceProblem) {
    app.artcraft_account.library.view.placing = LibraryPlacing::Problem(id, problem);
    if !crate::panel_docking::panel_body_shown(app, ARTCRAFT_LIBRARY_ID) {
        app.status("The picture from your ArtCraft library was not placed.");
    }
}
