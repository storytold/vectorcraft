//! The files `links.relink` points objects at: reading and decoding each one, in the command or on
//! another thread ahead of it ([`Session::prepare_relink`]).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_doc::{Document, LinkInfo, LinkedPixels, NodeId, NodeKind, PageBox};

use super::super::fileio;
use super::super::place::{dcs, document};
use super::super::{EngineError, Result, Session, bad};
use super::{
    EmbedLinks, FileRead, LinkGiven, PlateNames, RasterImage, RelinkImageGroups, ids_json, is_eps_postscript, link_given, link_info, linked,
    newly_linked_image, relink_plan, rename_link_image, same_link, stays_image, stored, str_param, with_brush_art,
};

const CMD: &str = "links.relink";

/// The page or artboard a placed document shows, whether it shows its art's bounds, and the box of
/// the page.
pub(super) type ShownPage = (u32, bool, PageBox);

/// The objects one file goes to, by what each shows of it.
#[derive(Default)]
pub(super) struct RelinkUses {
    /// The images, by the names their plates are given.
    pub(super) images: RelinkImageGroups,
    pub(super) documents: Vec<(ShownPage, Vec<NodeId>)>,
}

/// How objects can show a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileKind {
    /// An image file or a DCS file: placed documents show it as images too.
    Pixels,
    /// An EPS file: images show it as placed documents where they can ([`stays_image`]).
    Eps,
    /// Another file, which placed documents show a page or artboard of.
    Document,
}

impl FileKind {
    /// Each kind, in the order of [`RelinkTarget::wanted`].
    const ALL: [Self; 3] = [Self::Pixels, Self::Eps, Self::Document];

    fn of(path: &str, bytes: &[u8]) -> Self {
        if dcs::is_dcs(bytes) || (fileio::is_raster_image(bytes) && !document::is_document(path, bytes)) {
            Self::Pixels
        } else if is_eps_postscript(path, bytes) {
            Self::Eps
        } else {
            Self::Document
        }
    }

    /// The kind that the file is to a command. Images stay images unless it lets them become placed
    /// documents (`takes_eps`).
    fn shown(self, takes_eps: bool) -> Self {
        if self == Self::Eps && !takes_eps { Self::Document } else { self }
    }
}

impl RelinkUses {
    /// Those of objects `ids` of `doc`, for a file of the kind `file`. Placed documents keep their page
    /// of a document file. Images that can show an EPS file take its one page.
    fn of(doc: &Document, ids: &[NodeId], file: FileKind) -> Self {
        let mut uses = Self::default();
        for id in ids.iter().copied() {
            let Some(n) = stored(doc, id) else { continue };
            let page = match &n.kind {
                NodeKind::PlacedDocument(pl) if file != FileKind::Pixels => Some((pl.page(), pl.bounding, pl.page_box)),
                NodeKind::Image(_) if file == FileKind::Eps && !stays_image(n) => Some((1, false, PageBox::Crop)),
                _ => None,
            };
            let Some(page) = page else {
                let names = linked(n).map(|(link, _, _)| link.plate_names.clone()).unwrap_or_default();
                uses.images.entry(names).or_default().push(id);
                continue;
            };
            match uses.documents.iter_mut().find(|(shown, _)| *shown == page) {
                Some((_, ids)) => ids.push(id),
                None => uses.documents.push((page, vec![id])),
            }
        }
        uses
    }
}

/// What is read of a file.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Wanted {
    image_names: Vec<PlateNames>,
    pages: Vec<ShownPage>,
}

impl Wanted {
    fn by(uses: RelinkUses) -> Self {
        Self { image_names: uses.images.into_keys().collect(), pages: uses.documents.into_iter().map(|(page, _)| page).collect() }
    }
}

/// A file to read for `links.relink`. Targets are equal when the same is read of the same file.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct RelinkTarget {
    path: String,
    /// Whether the file is copied, which needs its bytes.
    copied: bool,
    /// Whether images can become placed documents of an EPS file.
    takes_eps: bool,
    /// What is read of the file when it is of each kind of [`FileKind::ALL`].
    wanted: [Wanted; 3],
}

impl RelinkTarget {
    /// The file at `path` for objects `ids` of `doc`. With `images_only`, and when the file is copied,
    /// the images stay images whatever the file is.
    pub(super) fn new(doc: &Document, ids: &[NodeId], path: &str, copied: bool, images_only: bool) -> Self {
        let takes_eps = !copied && !images_only;
        let wanted = FileKind::ALL.map(|kind| Wanted::by(RelinkUses::of(doc, ids, kind.shown(takes_eps))));
        Self { path: path.to_owned(), copied, takes_eps, wanted }
    }

    /// The objects among `ids` of `doc` that show the image and the pages of `file`.
    pub(super) fn uses(&self, doc: &Document, ids: &[NodeId], file: &RelinkFile) -> RelinkUses {
        RelinkUses::of(doc, ids, file.kind.shown(self.takes_eps))
    }

    /// What is read of the file, which is of the kind `kind`.
    fn wanted(&self, kind: FileKind) -> &Wanted {
        &self.wanted[kind as usize]
    }

    /// Reads and decodes the file, in the color settings of `policies`.
    pub(super) fn read(&self, policies: &fileio::ImagePolicies) -> std::result::Result<RelinkFile, RelinkFailure> {
        let bytes = self.open()?;
        self.decode(&bytes, link_info(&self.path, &bytes), policies)
    }

    fn open(&self) -> Result<Arc<Vec<u8>>> {
        #[cfg(not(target_arch = "wasm32"))]
        document::check_placed_file(&self.path, CMD)?;
        fileio::read_file(&self.path).map(fileio::share_file)
    }

    fn decode(&self, bytes: &Arc<Vec<u8>>, link: LinkInfo, policies: &fileio::ImagePolicies) -> std::result::Result<RelinkFile, RelinkFailure> {
        let path = self.path.as_str();
        let kind = FileKind::of(path, bytes);
        let wanted = self.wanted(kind);
        let settings = policies.color_settings();
        let (image, image_failure) = match (!wanted.image_names.is_empty()).then(|| self.read_image(bytes, policies)) {
            Some(Ok(image)) => (Some(image), None),
            Some(Err(failed)) if matches!(failed.error, EngineError::Cancelled) => return Err(failed),
            Some(Err(failed)) => (None, Some(failed)),
            None => (None, None),
        };
        let mut pages = vec![];
        for page in &wanted.pages {
            let (number, bounding, page_box) = *page;
            let read = || document::source(path, bytes, Some(path), number, bounding, page_box, CMD);
            match cms::with_active(Arc::clone(settings), read) {
                Err(EngineError::Cancelled) => return Err(EngineError::Cancelled.into()),
                source => pages.push((*page, source.map_err(RelinkFailure::from))),
            }
        }
        let mut images = BTreeMap::new();
        let mut profile_note = None;
        if let Some((img, pixels, note)) = image {
            profile_note = note;
            // Each mapping is checked separately, so a narrower call only sees its own errors.
            for names in &wanted.image_names {
                let mapped = LinkInfo { plate_names: names.clone(), pixels: pixels.clone(), ..link.clone() };
                let read = rename_link_image((mapped, img.clone())).map_err(RelinkFailure::from);
                images.insert(names.clone(), read);
            }
        }
        Ok(RelinkFile { link, bytes: self.copied.then(|| Arc::clone(bytes)), kind, images, image_failure, profile_note, pages })
    }

    /// The image, what its link says of its colors, and the note about the profile its inks show through.
    fn read_image(
        &self,
        bytes: &Arc<Vec<u8>>,
        policies: &fileio::ImagePolicies,
    ) -> std::result::Result<(RasterImage, LinkedPixels, Option<String>), RelinkFailure> {
        let path = self.path.as_str();
        let read = cms::with_active(Arc::clone(policies.color_settings()), || newly_linked_image(bytes, path, policies));
        let (img, pixels, note) = read.map_err(|e| match e {
            EngineError::Cancelled => RelinkFailure::from(EngineError::Cancelled),
            e => RelinkFailure { not_an_image: !fileio::is_raster_image(bytes) && !dcs::is_dcs(bytes), error: bad(CMD, format!("{path}: {e}")) },
        })?;
        let note = note.filter(|note| fileio::keep_policy_note(note, img.note.as_slice()));
        // A copy beside the document would point at plate files it can't find there.
        if self.copied && !img.blob.plate_files().is_empty() {
            let why = "copy takes a DCS file only when its plates are inside it; relink to it where its plate files are";
            return Err(bad(CMD, format!("{path}: {why}")).into());
        }
        Ok((img, pixels, note))
    }

    /// Whether `file`, which was read of the file at the same path, holds what is read of it.
    fn covered_by(&self, file: &RelinkFile) -> bool {
        let wanted = self.wanted(file.kind);
        (!self.copied || file.bytes.is_some())
            && (wanted.image_names.iter().all(|names| file.images.contains_key(names))
                || (file.image_failure.is_some() && self.copied == file.bytes.is_some()))
            && wanted.pages.iter().all(|page| file.page(page).is_some())
    }
}

/// What [`RelinkTarget::read`] read of a file.
#[derive(Clone)]
pub(super) struct RelinkFile {
    pub(super) link: LinkInfo,
    /// The file as it was checked, kept only to be copied.
    pub(super) bytes: Option<Arc<Vec<u8>>>,
    kind: FileKind,
    /// The image for each plate-name mapping, or why that mapping failed.
    images: BTreeMap<PlateNames, std::result::Result<FileRead, RelinkFailure>>,
    /// An error reading the image before applying any plate-name mapping.
    image_failure: Option<RelinkFailure>,
    /// What the CMYK policy says about the profile the image's inks show through.
    pub(super) profile_note: Option<String>,
    /// The source for each requested page, or why that page failed.
    pages: Vec<(ShownPage, std::result::Result<document::Source, RelinkFailure>)>,
}

impl RelinkFile {
    pub(super) fn page(&self, page: &ShownPage) -> Option<&std::result::Result<document::Source, RelinkFailure>> {
        self.pages.iter().find(|(shown, _)| shown == page).map(|(_, source)| source)
    }

    pub(super) fn check_image(&mut self, groups: &RelinkImageGroups) -> std::result::Result<(), RelinkFailure> {
        if !groups.is_empty()
            && let Some(failed) = self.image_failure.take()
        {
            return Err(failed);
        }
        Ok(())
    }

    pub(super) fn take_images(&mut self, groups: RelinkImageGroups) -> Result<Vec<(Vec<NodeId>, FileRead)>> {
        groups
            .into_iter()
            .map(|(names, ids)| {
                let read = self.images.remove(&names).ok_or_else(|| bad(CMD, format!("{}: image was not read", self.link.path)))?;
                Ok((ids, read.map_err(|failed| failed.error)?))
            })
            .collect()
    }
}

/// Why a file wasn't read.
pub(super) struct RelinkFailure {
    pub(super) error: EngineError,
    /// Whether an image was wanted and the file has no image format. A damaged image has one.
    pub(super) not_an_image: bool,
}

impl From<EngineError> for RelinkFailure {
    fn from(error: EngineError) -> Self {
        Self { error, not_an_image: false }
    }
}

impl Clone for RelinkFailure {
    fn clone(&self) -> Self {
        let error = match &self.error {
            EngineError::BadParams { cmd, msg } => bad(cmd, msg.clone()),
            EngineError::Cancelled => EngineError::Cancelled,
            e => EngineError::Other(e.to_string()),
        };
        Self { error, not_an_image: self.not_an_image }
    }
}

/// One `links.relink` call whose files are read ahead of it.
#[derive(Clone, Debug)]
pub struct RelinkCall {
    params: Value,
    /// The objects the plan starts from, including those with no match in the folder.
    ids: Vec<NodeId>,
    /// The files the call points objects at, each with those objects. `None` when the command would
    /// refuse the call.
    files: Option<Vec<(Vec<NodeId>, String)>>,
    /// Whether the call takes the files of the images' names in a folder.
    by_folder: bool,
}

/// The files of `links.relink` calls, with what reads and decodes them on any thread ahead of the
/// commands ([`Session::prepare_relink`]).
pub struct RelinkJob {
    calls: Vec<RelinkCall>,
    targets: Vec<RelinkTarget>,
    folder_files: BTreeMap<String, bool>,
    policies: fileio::ImagePolicies,
    links: RelinkLinks,
}

/// The objects a [`RelinkJob`] relinks, and others to watch meanwhile ([`Session::watch_links`]), each with
/// the link it had when the job was made: `None` for an embedded image.
#[derive(Clone, Debug)]
pub struct RelinkLinks {
    relinked: Vec<(NodeId, Option<LinkGiven>)>,
    watched: Vec<(NodeId, Option<LinkGiven>)>,
}

impl RelinkJob {
    /// The objects of the calls with their links ([`Session::relinked_since`]).
    pub fn links(&self) -> &RelinkLinks {
        &self.links
    }

    /// The calls, in order ([`Session::relink_left`]).
    pub fn calls(&self) -> &[RelinkCall] {
        &self.calls
    }

    /// The name of the file it reads ("photo.tif"), or how many there are ("3 files").
    pub fn name(&self) -> String {
        let paths: BTreeSet<&str> = self.targets.iter().map(|target| target.path.as_str()).collect();
        match paths.first() {
            Some(path) if paths.len() == 1 => {
                Path::new(path).file_name().map_or_else(|| (*path).to_owned(), |name| name.to_string_lossy().into_owned())
            }
            _ => format!("{} files", paths.len()),
        }
    }

    /// Read and decode the files. The command reports failures for the parts it uses.
    pub fn read(self) -> Result<RelinkRead> {
        let Self { targets, folder_files, policies, .. } = self;
        let mut files = Vec::with_capacity(targets.len());
        for target in targets {
            crate::cancel::check()?;
            let read = match target.open() {
                Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
                Err(error) => TargetRead::Failed(error.into()),
                Ok(bytes) => {
                    let link = link_info(&target.path, &bytes);
                    TargetRead::decode(&target, bytes, link, &policies)?
                }
            };
            files.push((target, read));
        }
        crate::cancel::check()?;
        Ok(RelinkRead { policies, files, folder_files })
    }
}

enum TargetRead {
    Opened { bytes: Arc<Vec<u8>>, file: Box<RelinkFile> },
    Failed(RelinkFailure),
}

impl TargetRead {
    fn decode(target: &RelinkTarget, bytes: Arc<Vec<u8>>, link: LinkInfo, policies: &fileio::ImagePolicies) -> Result<Self> {
        let file = target.decode(&bytes, link, policies).map_err(|failed| failed.error)?;
        Ok(Self::Opened { bytes, file: Box::new(file) })
    }
}

/// What a [`RelinkJob`] read, for the `links.relink` calls that follow ([`Session::hand_in_relink`]).
pub struct RelinkRead {
    policies: fileio::ImagePolicies,
    files: Vec<(RelinkTarget, TargetRead)>,
    /// Whether each candidate path was found when a folder call looked for it.
    folder_files: BTreeMap<String, bool>,
}

impl RelinkRead {
    /// Whether the files were read in the color settings and with the policies of `policies`.
    pub fn follows(&self, policies: &fileio::ImagePolicies) -> bool {
        self.policies.same_as(policies)
    }

    /// Decodes the bytes already read with `policies`, on any thread. Keeps failures to open files.
    pub fn with_policies(self, policies: fileio::ImagePolicies) -> Result<Self> {
        let Self { files, folder_files, .. } = self;
        let mut decoded = Vec::with_capacity(files.len());
        for (target, read) in files {
            crate::cancel::check()?;
            let read = match read {
                TargetRead::Opened { bytes, file } => {
                    let link = file.link.clone();
                    drop(file);
                    TargetRead::decode(&target, bytes, link, &policies)?
                }
                failed => failed,
            };
            decoded.push((target, read));
        }
        crate::cancel::check()?;
        Ok(Self { policies, files: decoded, folder_files })
    }

    /// Whether a folder call found this candidate path, if it looked for it.
    pub(super) fn folder_file(&self, path: &str) -> Option<bool> {
        self.folder_files.get(path).copied()
    }

    /// The parts of the file `target` needs, or the failure to open it, which every part has.
    pub(super) fn file(&self, target: &RelinkTarget) -> Option<std::result::Result<RelinkFile, RelinkFailure>> {
        let mut failed = None;
        for (_, read) in self.files.iter().filter(|(of, _)| of.path == target.path) {
            match read {
                TargetRead::Opened { file, .. } if target.covered_by(file) => return Some(Ok((**file).clone())),
                TargetRead::Opened { .. } => {}
                TargetRead::Failed(failure) => failed = Some(failure),
            }
        }
        failed.map(|failure| Err(failure.clone()))
    }
}

/// Is object `id` of `doc` an image or a placed document?
fn relinkable(doc: &Document, id: NodeId) -> bool {
    stored(doc, id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)))
}

impl Session {
    /// What reads and decodes the files that the `links.relink` calls with the params `calls` point
    /// objects of the active document at, ahead of the commands and on any thread. `None` when there is
    /// no file to read; the commands then run at once.
    pub fn prepare_relink(&self, calls: &[Value]) -> Option<RelinkJob> {
        let st = self.active()?;
        let doc = with_brush_art(&st.doc);
        let mut targets: Vec<RelinkTarget> = vec![];
        let mut seen = HashSet::new();
        let mut folder_files = BTreeMap::new();
        let call = |params: &Value| {
            let plan = relink_plan(st, &doc, params, None).ok();
            if let Some(plan) = &plan {
                for (ids, path) in &plan.files {
                    let target = RelinkTarget::new(&doc, ids, path, plan.copy_to.is_some(), false);
                    // Calls that read different parts of a file fail apart.
                    if seen.insert(target.clone()) {
                        targets.push(target);
                    }
                }
            }
            let (ids, files, by_folder) = plan.map_or((vec![], None, false), |plan| {
                folder_files.extend(plan.folder_files);
                (plan.ids, Some(plan.files), plan.by_folder)
            });
            RelinkCall { params: params.clone(), ids, files, by_folder }
        };
        let calls: Vec<RelinkCall> = calls.iter().map(call).collect();
        if targets.is_empty() {
            return None;
        }
        let relinked: BTreeSet<NodeId> = calls.iter().flat_map(|call| call.files.iter().flatten()).flat_map(|(ids, _)| ids).copied().collect();
        // The others are those a folder has no file for.
        let watched: BTreeSet<NodeId> = calls.iter().flat_map(|call| &call.ids).copied().filter(|id| !relinked.contains(id)).collect();
        let [relinked, watched] = [relinked, watched].map(|ids| ids.into_iter().map(|id| (id, link_given(&doc, id))).collect());
        let links = RelinkLinks { relinked, watched };
        Some(RelinkJob { calls, targets, folder_files, policies: fileio::ImagePolicies::of(&st.doc), links })
    }

    /// The objects of `links` that the active document links to other files since, no longer links, or no
    /// longer has.
    pub fn relinked_since(&self, links: &RelinkLinks) -> BTreeSet<u64> {
        let Some(st) = self.active() else { return BTreeSet::new() };
        let doc = with_brush_art(&st.doc);
        let same = |id: NodeId, given: &Option<LinkGiven>| match (link_given(&doc, id), given) {
            (Some(now), Some(given)) => same_link(&now, given),
            // An embedded image has no link, and neither has an object that was deleted.
            (now, given) => now.is_none() && given.is_none() && relinkable(&doc, id),
        };
        links.relinked.iter().chain(&links.watched).filter(|(id, given)| !same(*id, given)).map(|(id, _)| id.0).collect()
    }

    /// Adds the objects of `more` that the job of `links` doesn't relink to `links`, with the links they
    /// have now in the active document.
    pub fn watch_links(&self, links: &mut RelinkLinks, more: &EmbedLinks) {
        let Some(st) = self.active() else { return };
        let doc = with_brush_art(&st.doc);
        let held: HashSet<NodeId> = links.relinked.iter().chain(&links.watched).map(|(id, _)| *id).collect();
        links.watched.extend(more.0.iter().filter(|(id, _)| !held.contains(id)).map(|(id, _)| (*id, link_given(&doc, *id))));
    }

    /// Records the links that the objects the job of `links` relinks have now in the active document,
    /// except those in `without`, which keep the ones recorded.
    pub fn follow_links(&self, links: &mut RelinkLinks, without: &BTreeSet<u64>) {
        let Some(st) = self.active() else { return };
        let doc = with_brush_art(&st.doc);
        for (id, given) in links.relinked.iter_mut().filter(|(id, _)| !without.contains(&id.0)) {
            *given = link_given(&doc, *id);
        }
    }

    /// The params to run `call` with after dropping deleted objects and those in `without`.
    /// Tries the original params, then narrows the IDs for folder searches so they can still
    /// report missing names. Uses explicit file paths when neither plan matches the prepared
    /// rows for the surviving objects. `None` when no call is left.
    pub fn relink_left(&self, call: &RelinkCall, without: &BTreeSet<u64>) -> Option<Value> {
        let mut params = call.params.clone();
        let Some(files) = &call.files else { return Some(params) };
        let st = self.active()?;
        let doc = with_brush_art(&st.doc);
        let left = |ids: &[NodeId]| ids.iter().copied().filter(|id| !without.contains(&id.0) && relinkable(&doc, *id)).collect::<Vec<_>>();
        let ahead = self.relink_hand_off.as_ref();
        let scope = str_param(&params, "scope");
        let ids = left(&call.ids);
        let mut candidates = vec![params.clone()];
        if call.by_folder || scope == Some("missingInFolder") {
            let mut narrowed = params.clone();
            narrowed["ids"] = json!(ids_json(&ids));
            if scope == Some("all") {
                // The remaining IDs already include the other instances from the original plan.
                narrowed["scope"] = json!("selected");
            }
            if narrowed != params {
                candidates.push(narrowed);
            }
        }
        let rows: Vec<_> = files.iter().map(|(ids, path)| (left(ids), path.clone())).filter(|(ids, _)| !ids.is_empty()).collect();
        for candidate in candidates {
            if relink_plan(st, &doc, &candidate, ahead).is_ok_and(|now| now.files == rows && (!call.by_folder || now.ids == ids)) {
                return Some(candidate);
            }
        }
        if rows.is_empty() {
            return None;
        }
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|(ids, path)| {
                let ids: BTreeSet<u64> = ids.into_iter().map(|id| id.0).collect();
                json!({ "ids": ids, "path": path })
            })
            .collect();
        let object = params.as_object_mut()?;
        for key in ["ids", "path", "folder"] {
            object.remove(key);
        }
        object.insert("scope".into(), json!("each"));
        object.insert("paths".into(), rows.into());
        Some(params)
    }

    /// Gives the following `links.relink` calls the folder results and files from a [`RelinkJob`].
    /// The calls use the decoded files when the color settings still match. `None` drops the read.
    pub fn hand_in_relink(&mut self, read: Option<RelinkRead>) {
        self.relink_hand_off = read;
    }
}
