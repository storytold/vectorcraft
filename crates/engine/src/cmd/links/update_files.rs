//! The files `links.update` reads again: finding, reading and decoding each one, in the command or on
//! another thread ahead of it ([`Session::prepare_update`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;
use vectorcraft_color::cms;
use vectorcraft_doc::{ColorMode, Document, NodeId};

use super::super::{EngineError, Result, Session, fileio, ids_param};
use super::{
    EmbedLinks, FileOf, Found, Group, ImageReads, LinkBase, LinkPaths, LinkPlace, Places, Read, ShownInks, Status, groups, groups_apart,
    groups_to_read, link_place, places_of, probe, read_image, read_page, split_images, stale, with_brush_art, with_other_relatives,
};

pub(super) const CMD: &str = "links.update";

/// Where the links of one stored path and content lead that have different relative paths.
#[derive(Default)]
pub(super) struct FilePlaces {
    /// The links that were looked for.
    looked_for: BTreeSet<LinkPlace>,
    places: Places,
}

impl FilePlaces {
    /// Looks from `base` for the files of the groups of `d` that `include` accepts (only those of objects
    /// `ids` when given).
    pub(super) fn find(d: &Document, ids: Option<&[NodeId]>, base: LinkBase, include: &impl Fn(&Group) -> bool) -> Self {
        let mut all = groups(d, None);
        all.retain(include);
        let alike = with_other_relatives(d, &all, ids);
        Self { looked_for: alike.iter().flat_map(|g| g.links()).map(|link| link_place(&link)).collect(), places: places_of(&alike, base) }
    }

    /// Whether every link of `d` that has to be looked for (only those of objects `ids` when given) was.
    /// No file is looked for.
    fn cover(&self, d: &Document, ids: Option<&[NodeId]>) -> bool {
        let all = groups(d, None);
        with_other_relatives(d, &all, ids).iter().flat_map(|g| g.links()).all(|link| self.looked_for.contains(&link_place(&link)))
    }
}

/// A linked file to read again for the objects of `group`, with what the read takes from their
/// document.
pub(super) struct FileToUpdate {
    pub(super) group: Group,
    /// Whether the document does not have the file's content ([`stale`]).
    stale: bool,
    inks: ShownInks,
}

/// What tells a [`FileToUpdate`] from the others of a document: its link and content, and whether
/// placed documents show it.
type UpdateOf = (FileOf, bool);

impl FileToUpdate {
    /// The files of the groups of `d` that `include` accepts (only those of objects `ids` when given, and
    /// without the objects `except`), the links told apart by `places`, with the color settings of
    /// `policies`, which are the document's. No file is looked for.
    pub(super) fn all(
        d: &Document,
        ids: Option<&[NodeId]>,
        except: &BTreeSet<u64>,
        places: &FilePlaces,
        policies: &fileio::ImagePolicies,
        include: &impl Fn(&Group) -> bool,
    ) -> Vec<Self> {
        let shows_own = d.color_mode != ColorMode::Cmyk;
        let of = |group: Group| Self {
            stale: stale(d, &group),
            inks: ShownInks { through: Arc::clone(policies.color_settings()), own: group.own_profile && shows_own },
            group,
        };
        groups_apart(d, ids, except, &places.places).into_iter().filter(include).map(of).collect()
    }

    fn of(&self) -> UpdateOf {
        (self.group.file_read(), self.group.document.is_some())
    }

    /// Whether `other`, with the same [`UpdateOf`] and color settings, reads the same.
    fn reads_as(&self, other: &Self) -> bool {
        // An EPS file is read apart for the images that can show it as a document and for those that can't.
        let image_only = |g: &Group| (g.images_only.is_empty(), g.images_only.len() == g.ids.len());
        let of = |f: &Self| (f.group.document, image_only(&f.group), f.stale, f.inks.own);
        self.group.link == other.group.link && of(self) == of(other)
    }

    /// Finds the file from `base` and reads it. An unchanged file whose content the document has is
    /// read only when it was `asked` for. The result is one for all the objects, or one for each of
    /// their parts ([`Self::parts`]).
    pub(super) fn read(&self, base: LinkBase, asked: bool, reads: &mut ImageReads) -> Result<Vec<Updated>> {
        vectorcraft_doc::cancel::check()?;
        let mut found = match probe(&self.group, base) {
            (Status::Missing, _) | (_, None) => return Ok(vec![Updated::Missing]),
            (Status::Ok, Some(_)) if !asked && !self.stale => return Ok(vec![Updated::Unchanged]),
            (_, Some(found)) => found,
        };
        let parts = groups_to_read(&mut found, self.group.clone());
        parts.iter().map(|part| self.read_part(&mut found, part, reads)).collect()
    }

    /// The objects that each of the `count` results of [`Self::read`] is for.
    pub(super) fn parts(self, count: usize) -> Vec<Group> {
        if count == 1 { vec![self.group] } else { split_images(self.group) }
    }

    fn read_part(&self, found: &mut Found, g: &Group, reads: &mut ImageReads) -> Result<Updated> {
        let read = match read_page(found, g, CMD) {
            Ok(None) => read_image(found, &g.link, Some(&self.inks), reads).map(Read::Image),
            Ok(Some(page)) => Ok(page),
            Err(e) => Err(e),
        };
        match read.map(Read::with_plate_names) {
            Ok(Ok(read)) => Ok(Updated::Read(Box::new(read))),
            Ok(Err(e)) => Ok(Updated::Refused(e.to_string())),
            Err(EngineError::Cancelled) => Err(EngineError::Cancelled),
            Err(e) => Ok(Updated::Unreadable(reason(e))),
        }
    }
}

/// Why `error` refuses an update that no caller gave parameters for: its text without the name of a command.
pub(super) fn reason(error: EngineError) -> String {
    match error {
        EngineError::BadParams { msg, .. } => msg,
        error => error.to_string(),
    }
}

/// What became of a [`FileToUpdate`], or of a part of its objects.
pub(super) enum Updated {
    Missing,
    /// The file is there but can't be read as an image or as the document shown, or no longer has the
    /// artboard or page shown: why. The reply of `links.update` counts it as missing.
    Unreadable(String),
    /// The document shows the file as it is.
    Unchanged,
    Read(Box<Read>),
    /// The file was read, but the names its plates were given can't be used: why.
    Refused(String),
}

/// A `links.update` call, with what finds, reads and decodes its files on any thread ahead of the
/// command ([`Session::prepare_update`]).
pub struct UpdateJob {
    ids: Option<Vec<NodeId>>,
    /// The links that the objects had when the first job was made. `None` until that job is read.
    links: Option<FirstLinks>,
    doc: Arc<Document>,
    paths: LinkPaths,
    policies: fileio::ImagePolicies,
}

impl UpdateJob {
    fn new(st: &crate::DocState, ids: Option<Vec<NodeId>>, links: Option<FirstLinks>) -> Self {
        Self { ids, links, doc: Arc::clone(&st.doc), paths: LinkPaths::of(st), policies: fileio::ImagePolicies::of(&st.doc) }
    }

    /// The names of the files, by their stored paths.
    fn names(&self) -> BTreeMap<String, String> {
        let ids = self.ids.as_deref();
        let lost = self.links.as_ref().map(|links| links.lost(&self.doc, ids)).unwrap_or_default();
        let files = groups_apart(&self.doc, ids, &lost, &Places::new());
        files.into_iter().map(|g| (g.link.path.clone(), g.link.name().to_owned())).collect()
    }

    /// The name of the file it reads ("photo.tif"), or how many there are ("3 files").
    pub fn name(&self) -> String {
        let mut names = self.names();
        match names.len() {
            1 => names.pop_first().map(|(_, name)| name).unwrap_or_default(),
            n => format!("{n} files"),
        }
    }

    /// Leaves out the objects that `keep` does not accept, of those the call names.
    #[must_use]
    pub fn only(mut self, keep: impl Fn(u64) -> bool) -> Self {
        if let Some(ids) = &mut self.ids {
            ids.retain(|id| keep(id.0));
        }
        self
    }

    /// Finds, reads and decodes the files. The command reports those that are missing.
    pub fn read(self) -> Result<UpdateRead> {
        let Self { ids, links, doc, paths, policies } = self;
        let links = links.unwrap_or_else(|| FirstLinks::of(&doc, ids.as_deref()));
        let (places, files) = cms::with_active(Arc::clone(policies.color_settings()), || {
            let include = |_: &Group| true;
            let places = FilePlaces::find(&doc, ids.as_deref(), paths.base(), &include);
            let files = FileToUpdate::all(&doc, ids.as_deref(), &links.lost(&doc, ids.as_deref()), &places, &policies, &include);
            // The files are read without keeping the document as it was.
            drop(doc);
            let mut reads = ImageReads::new();
            let read = |file: FileToUpdate| -> Result<_> {
                let updated = file.read(paths.base(), ids.is_some(), &mut reads)?;
                Ok((file.of(), (file, updated)))
            };
            let files = files.into_iter().map(read).collect::<Result<BTreeMap<_, _>>>()?;
            Ok::<_, EngineError>((places, files))
        })?;
        Ok(UpdateRead { links, places, files, paths, policies, left_out: BTreeSet::new() })
    }
}

/// The links that the objects of a document had when the first job of an update was made.
#[derive(Clone)]
struct FirstLinks {
    /// Those of the objects that the call names. `None` for a call that names none and is for all of them.
    named: Option<EmbedLinks>,
    /// Those of all linked objects. One in a symbol, a pattern or an opacity mask can follow a named object.
    all: EmbedLinks,
}

impl FirstLinks {
    fn of(doc: &Document, ids: Option<&[NodeId]>) -> Self {
        let art = with_brush_art(doc);
        Self { named: ids.map(|ids| EmbedLinks::of(&art, ids.iter().copied())), all: EmbedLinks::all(&art) }
    }

    /// The links of the objects that the call is for.
    fn of_call(&self) -> &EmbedLinks {
        self.named.as_ref().unwrap_or(&self.all)
    }

    /// The objects that were deleted from `doc` or linked there to other files since. The objects `ids`
    /// that a call names now are left out.
    fn lost(&self, doc: &Document, ids: Option<&[NodeId]>) -> BTreeSet<u64> {
        let mut lost = self.all.lost(&with_brush_art(doc));
        for id in ids.unwrap_or_default() {
            lost.remove(&id.0);
        }
        lost
    }
}

/// What an [`UpdateJob`] read, for the `links.update` that follows ([`Session::hand_in_update`]).
pub struct UpdateRead {
    links: FirstLinks,
    places: FilePlaces,
    files: BTreeMap<UpdateOf, (FileToUpdate, Vec<Updated>)>,
    paths: LinkPaths,
    policies: fileio::ImagePolicies,
    /// See [`Self::leave_out`].
    left_out: BTreeSet<u64>,
}

impl UpdateRead {
    /// Keeps objects `ids` as they are where the call does not name them: those in symbols, patterns and
    /// opacity masks otherwise follow a named object that shows the same file.
    pub fn leave_out(&mut self, ids: BTreeSet<u64>) {
        self.left_out = ids;
    }

    /// The objects of [`Self::leave_out`].
    pub(super) fn left_out(&self) -> &BTreeSet<u64> {
        &self.left_out
    }

    /// The objects that were deleted from the document of `st` or linked there to other files since the
    /// first job was made, without the objects `ids` that the call names now. The call leaves them as they
    /// are.
    pub(super) fn lost(&self, st: &crate::DocState, ids: Option<&[NodeId]>) -> BTreeSet<u64> {
        self.links.lost(&st.doc, ids)
    }

    /// The links the objects named by the call had when the first job was made. `None` when it named none.
    pub fn links(&self) -> Option<&EmbedLinks> {
        self.links.named.as_ref()
    }

    /// Whether the call still updates something in `st`: one of the objects it is for still has its link.
    pub fn has_targets(&self, st: &crate::DocState) -> bool {
        let lost = self.lost(st, None);
        self.links.of_call().0.iter().any(|(id, _)| !lost.contains(&id.0))
    }

    /// Whether the files were looked for and read as a call for objects `ids` in the document of `st`
    /// does now, whose policies are `policies`.
    pub(super) fn follows(&self, st: &crate::DocState, policies: &fileio::ImagePolicies, ids: Option<&[NodeId]>) -> bool {
        self.links().is_some() == ids.is_some()
            && self.paths == LinkPaths::of(st)
            && self.policies.same_as(policies)
            && self.places.cover(&st.doc, ids)
    }

    /// The places the links lead to, for the one call that uses what was read.
    pub(super) fn take_places(&mut self) -> FilePlaces {
        std::mem::take(&mut self.places)
    }

    fn holds(&self, file: &FileToUpdate) -> bool {
        self.files.get(&file.of()).is_some_and(|(read, _)| read.reads_as(file))
    }

    /// What was read of `file`. `None` when its objects had another link or content then.
    pub(super) fn take(&mut self, file: &FileToUpdate) -> Option<Vec<Updated>> {
        if !self.holds(file) {
            return None;
        }
        self.files.remove(&file.of()).map(|(_, updated)| updated)
    }

    /// A job for reads that no longer match the document's links, color settings, or link base. It is not
    /// for the objects that were linked to other files since the first job was made. No file lookup runs
    /// here.
    pub fn again(&self, st: &crate::DocState) -> Option<UpdateJob> {
        self.again_except(st, &BTreeSet::new())
    }

    /// [`Self::again`] without the objects of `left_out`, when the call named its objects.
    pub fn again_except(&self, st: &crate::DocState, left_out: &BTreeSet<u64>) -> Option<UpdateJob> {
        let left = |links: &EmbedLinks| links.left_in(st).into_iter().filter(|id| !left_out.contains(&id.0)).collect::<Vec<_>>();
        let ids = self.links().map(left);
        if !self.has_targets(st) || ids.as_ref().is_some_and(Vec::is_empty) {
            return None;
        }
        let now = UpdateJob::new(st, ids, Some(self.links.clone()));
        let ids = now.ids.as_deref();
        let holds_all = || {
            let files = FileToUpdate::all(&st.doc, ids, &self.lost(st, ids), &self.places, &now.policies, &|_: &Group| true);
            files.iter().all(|file| self.holds(file))
        };
        let read = self.follows(st, &now.policies, ids) && holds_all();
        (!read).then_some(now)
    }
}

impl Session {
    /// What finds, reads and decodes the files that `links.update` with `p` reads again in the active
    /// document, ahead of the command and on any thread. `None` when it names no linked object, and when
    /// the command would refuse `p`: it then runs at once.
    pub fn prepare_update(&self, p: &Value) -> Option<UpdateJob> {
        let ids = ids_param(p, "ids", CMD).ok()?;
        let job = UpdateJob::new(self.active()?, ids, None);
        (!job.names().is_empty()).then_some(job)
    }

    /// Gives the next `links.update` the files an [`UpdateJob`] read. It reads those itself whose objects
    /// have another link by then, when it names them. An object it does not name keeps what it shows when it
    /// was linked to another file since the first job was made. `None` drops what was given and not used.
    pub fn hand_in_update(&mut self, read: Option<UpdateRead>) {
        self.update_hand_off = read;
    }
}
