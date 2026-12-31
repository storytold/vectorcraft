//! What reading a document's files left out of it, kept for each file, so that a write over any of
//! them asks first ([`super::overwrite_losses`]).

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::load::{KnownFiles, ResolvedFile};
use super::{absolute_path, format, format_for_name};
use crate::DocState;
use crate::cmd::{Result, bad, is_reading_saved_step};

/// The most files [`OtherLosses`] lists.
pub const MAX_OTHER_FILES: usize = 100;

/// The most files [`OtherLosses::replaced`] has: more than a save with a file for each of the most
/// artboards writes.
const MAX_REPLACED: usize = 2000;

/// The most files that `acknowledgeLoss` lists.
pub const MAX_ACKNOWLEDGED: usize = MAX_REPLACED;

/// What a write over a file that is there may lose once [`OtherLosses`] no longer lists every file.
const UNLISTED: &str = "this document was read from more files than are listed, so this file may hold something it lacks";

/// The written format of a file that holds something else than a drawing ([`LossySource::writing`]). No
/// drawing has it.
const DATA_FILE: &str = "data file";

/// A file and what reading it left out of the document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileLosses {
    pub file: String,
    pub losses: Vec<String>,
}

/// The files a document was read from besides [`DocState::imported_from`], each with what reading
/// it left out: File › Revert after a Save As reads the document from another file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OtherLosses {
    /// At most [`MAX_OTHER_FILES`], the one read last at the end.
    pub(super) files: Vec<FileLosses>,
    /// Empty while `files` has every file; [`UNLISTED`] once the oldest was taken out.
    pub(super) unlisted: Vec<String>,
    /// The real paths of the files replaced or read whole since then, at most [`MAX_REPLACED`]:
    /// they hold nothing the document lacks.
    pub(super) replaced: Vec<String>,
}

impl OtherLosses {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.unlisted.is_empty()
    }

    /// The document was read from its own file `file`, which left out `losses`.
    pub(crate) fn read(&mut self, file: &str, losses: Vec<String>) {
        let file = file.to_string();
        self.forget(std::slice::from_ref(&file));
        if !losses.is_empty() {
            let real = real_path(&file);
            self.replaced.retain(|f| *f != real);
            self.files.push(FileLosses { file, losses });
            self.limit();
        }
    }

    /// The files `replaced` hold what the document has now, or were read whole.
    pub(crate) fn forget(&mut self, replaced: &[String]) {
        if self.is_empty() || replaced.is_empty() {
            return;
        }
        let known = KnownFiles::new(replaced.iter().map(String::as_str));
        self.files.retain(|f| !known.contains(Path::new(&f.file)) && !replaced.contains(&f.file));
        if !self.unlisted.is_empty() {
            self.replaced.retain(|f| !known.contains(Path::new(f)));
            self.replaced.extend(replaced.iter().map(|f| real_path(f)));
            self.limit();
        }
    }

    /// These, with the oldest files past [`MAX_OTHER_FILES`] and [`MAX_REPLACED`] taken out.
    pub(crate) fn limited(mut self) -> Self {
        self.limit();
        self
    }

    fn limit(&mut self) {
        let over = self.files.len().saturating_sub(MAX_OTHER_FILES);
        if over > 0 {
            self.files.drain(..over);
            self.unlisted = vec![UNLISTED.to_string()];
        }
        self.replaced.drain(..self.replaced.len().saturating_sub(MAX_REPLACED));
    }
}

/// The real path of `file`, or `file` when it is not there or its real path is not text.
fn real_path(file: &str) -> String {
    ResolvedFile::new(file).real().and_then(Path::to_str).unwrap_or(file).to_string()
}

/// The id of the file format that the format `id` writes: PNG-8 and the PNG-24 of Save for Web are
/// encodings of PNG. Every other id is a file format of its own.
fn file_format(id: &str) -> &str {
    match id {
        "png8" | "png24" => "png",
        _ => id,
    }
}

/// The file of an open document, which a write under another name (a link to it) must not replace
/// with a file of another format.
#[derive(Clone, Debug)]
struct OpenDrawing {
    file: String,
    /// The format used to save or import the file, when known.
    format: Option<&'static str>,
}

impl OpenDrawing {
    /// The own file of `st`, else the one it was read from. None when reading that file left things
    /// out: `acknowledgeLoss` decides about it.
    fn of(st: &DocState) -> Option<Self> {
        let own = st.path.as_deref().map(|path| (path, Some(st.format)));
        let converted =
            || st.converted_from().map(|from| (from.path.as_str(), format(&from.format).or_else(|| format_for_name(&from.path)).map(|f| f.id)));
        let imported = || st.imported_from.as_deref().map(|path| (path, format_for_name(path).map(|f| f.id)));
        // A template and an import with options of its own leave only the file its links are named from.
        let links = || st.links_from.as_deref().map(|path| (path, st.links_format));
        let (file, format) = own.or_else(converted).or_else(imported).or_else(links)?;
        let resolved = ResolvedFile::new(file);
        if lossy_files(st).any(|(lossy, _)| resolved.is(lossy)) {
            return None;
        }
        Some(Self { file: file.to_string(), format })
    }

    /// Whether writing `target` would replace the drawing with another format: `target` leads to the
    /// drawing, and its name or `written`, the id of the format the write has when that is known,
    /// gives another file format ([`file_format`]) than the drawing's. The drawing's own path is
    /// never refused.
    fn is_replaced_by(&self, target: &str, written: Option<&str>) -> bool {
        let named = format_for_name(target).map(|f| f.id);
        let own = self.format.map(file_format);
        if named.or(written).is_some() && [named, written].into_iter().flatten().all(|format| Some(file_format(format)) == own) {
            return false;
        }
        let resolved = ResolvedFile::new(target);
        resolved.real().is_some() && resolved.is(&self.file) && !self.is_own_path(target)
    }

    /// Whether `target` is the path of the drawing itself: the same name in the same folder.
    fn is_own_path(&self, target: &str) -> bool {
        let (own, target) = (absolute_path(&self.file), absolute_path(target));
        let (own, target) = (Path::new(&own), Path::new(&target));
        let folder = |path: &Path| path.parent().map(|folder| real_path(&folder.to_string_lossy()));
        own.file_name() == target.file_name() && folder(own) == folder(target)
    }
}

/// The files a document was read from that hold something it lacks, and its own file, for a write
/// checked after the document may have changed or closed ([`super::lossy_source`]).
#[derive(Clone, Debug)]
pub struct LossySource {
    files: Vec<FileLosses>,
    unlisted: Vec<String>,
    replaced: Vec<String>,
    acknowledged: Vec<String>,
    drawing: Option<OpenDrawing>,
    /// The id of the format the write has, when its name may give another one or none.
    written: Option<&'static str>,
}

impl LossySource {
    /// The protected files of `st`, with any file-specific acknowledgments from `p`. When
    /// `acknowledge_loss` is true, only an independently protected drawing is kept.
    pub(super) fn of(st: &DocState, p: &Value, acknowledge_loss: bool) -> Option<Self> {
        let asks = !acknowledge_loss;
        let files: Vec<FileLosses> =
            lossy_files(st).filter(|_| asks).map(|(file, losses)| FileLosses { file: file.to_string(), losses: losses.to_vec() }).collect();
        let OtherLosses { unlisted, replaced, .. } = &st.other_losses;
        let source = Self {
            files,
            unlisted: if asks { unlisted.clone() } else { Vec::new() },
            replaced: replaced.clone(),
            acknowledged: acknowledged_files(p),
            drawing: OpenDrawing::of(st),
            written: None,
        };
        (source.has_losses() || source.drawing.is_some()).then_some(source)
    }

    /// The protected files of `st` for a write of something else than the drawing, which has no
    /// `acknowledgeLoss`. Only the listed files count: with files no longer listed, every file that is
    /// there would be refused.
    pub(super) fn for_data_file(st: &DocState) -> Option<Self> {
        let mut source = Self::of(st, &Value::Null, false)?.writing(Some(DATA_FILE));
        source.unlisted.clear();
        Some(source)
    }

    /// These, for a write in the format with the id `format`. With None, the target's name gives the
    /// format.
    pub fn writing(mut self, format: Option<&'static str>) -> Self {
        self.written = format;
        self
    }

    /// The document's own file alone, for a caller that asks about the losses itself.
    pub(super) fn without_losses(mut self) -> Option<Self> {
        self.files.clear();
        self.unlisted.clear();
        self.drawing.is_some().then_some(self)
    }

    /// Whether reading some file left something out. An acknowledgment of single files doesn't count
    /// here: [`Self::lost`] checks one target.
    pub fn has_losses(&self) -> bool {
        !self.files.is_empty() || !self.unlisted.is_empty()
    }

    /// Refuses to write `target` when it is another name of the document's file, such as a link to
    /// it, and the write has another format: it would replace the drawing.
    pub fn check_drawing(&self, target: &str) -> std::result::Result<(), String> {
        self.check_drawing_as(target, self.written)
    }

    /// Refuses another name of the drawing if either the written format or a format given by
    /// the target's name differs from the drawing's format.
    pub fn check_drawing_as(&self, target: &str, written: Option<&str>) -> std::result::Result<(), String> {
        if self.drawing.as_ref().is_some_and(|drawing| drawing.is_replaced_by(target, written)) {
            return Err(format!(
                "{target} leads to the file this document was opened from or saved to, and writing it would replace the drawing with another format. Write another file instead"
            ));
        }
        Ok(())
    }

    /// The files that reading left something out of, the ones acknowledged by path included.
    pub fn files(&self) -> &[FileLosses] {
        &self.files
    }

    /// Whether [`Self::files`] has every file, so that no other one asks.
    pub(crate) fn lists_every_file(&self) -> bool {
        self.unlisted.is_empty()
    }

    /// What writing the file `target` would lose ([`lost_in`]).
    pub(crate) fn losses(&self, target: &str) -> Option<&[String]> {
        self.lost_in(target).map(|(_, losses)| losses)
    }

    /// The file that writing `target` would replace, and what the write would lose.
    /// `acknowledgeLoss` names the resolved path of that file, which is absolute also when the file is
    /// gone ([`check_acknowledge_loss`]).
    pub fn lost(&self, target: &str) -> Option<FileLosses> {
        let (listed, losses) = self.lost_in(target)?;
        Some(FileLosses { file: absolute_path(&real_path(listed.unwrap_or(target))), losses: losses.to_vec() })
    }

    /// Adds what writing the file `target` would lose of `other`, the files of another document, so
    /// that one question names the losses of both.
    pub fn add_losses(&mut self, target: &str, other: &Self) {
        let Some(added) = other.losses(target) else { return };
        let mut losses = self.losses(target).unwrap_or_default().to_vec();
        for loss in added {
            if !losses.contains(loss) {
                losses.push(loss.clone());
            }
        }
        // The first entry with the real path of the file is the one that `lost_in` finds.
        self.files.insert(0, FileLosses { file: real_path(target), losses });
    }

    fn lost_in(&self, target: &str) -> Option<(Option<&str>, &[String])> {
        let files = self.files.iter().map(|f| (f.file.as_str(), f.losses.as_slice()));
        lost_in(files, &self.unlisted, &self.replaced, &self.acknowledged, target)
    }
}

/// Refuses an `acknowledgeLoss` in the params `p` of `cmd` that is not true or false or, where the
/// command takes `lists`, a list of at most [`MAX_ACKNOWLEDGED`] absolute file paths. A null is a
/// value left out. In a saved step that plays ([`crate::cmd::reading_saved_step`]), any value passes
/// and is read as before the check: the paths of a list count ([`acknowledged_files`]), and any other
/// value is false.
pub fn check_acknowledge_loss(p: &Value, cmd: &str, lists: bool) -> Result<()> {
    let absolute = |file: &Value| file.as_str().is_some_and(|file| Path::new(file).is_absolute());
    match p.get("acknowledgeLoss") {
        None | Some(Value::Null | Value::Bool(_)) => Ok(()),
        Some(Value::Array(files)) if lists && files.len() <= MAX_ACKNOWLEDGED && files.iter().all(absolute) => Ok(()),
        Some(_) if is_reading_saved_step() => Ok(()),
        Some(_) if lists => {
            Err(bad(cmd, format!("`acknowledgeLoss` must be true, false or a list of at most {MAX_ACKNOWLEDGED} absolute file paths")))
        }
        Some(_) => Err(bad(cmd, "`acknowledgeLoss` must be true or false")),
    }
}

/// The files whose losses the write with params `p` accepts: `acknowledgeLoss` with a list of paths
/// accepts those of these files alone, where `true` accepts those of every file. The files past the
/// first [`MAX_ACKNOWLEDGED`] still ask.
fn acknowledged_files(p: &Value) -> Vec<String> {
    let files = p.get("acknowledgeLoss").and_then(Value::as_array).into_iter().flatten();
    // test-lint: allow silent-cut a file past the limit is not accepted, so writing it still asks and names what is lost
    files.filter_map(Value::as_str).take(MAX_ACKNOWLEDGED).map(str::to_string).collect()
}

/// What writing the file `target` for document `st` with params `p` would lose ([`lost_in`]).
pub(super) fn document_losses<'a>(st: &'a DocState, target: &str, p: &Value) -> Option<&'a [String]> {
    let OtherLosses { unlisted, replaced, .. } = &st.other_losses;
    lost_in(lossy_files(st), unlisted, replaced, &acknowledged_files(p), target).map(|(_, losses)| losses)
}

/// Each file `st` was read from that holds something it lacks, and what.
fn lossy_files(st: &DocState) -> impl Iterator<Item = (&str, &[String])> {
    // The files of one import share its losses.
    let imported = st.imported_from.iter().chain(&st.also_imported_from).filter(|_| !st.import_losses.is_empty());
    imported
        .map(|file| (file.as_str(), st.import_losses.as_slice()))
        .chain(st.other_losses.files.iter().map(|f| (f.file.as_str(), f.losses.as_slice())))
}

/// The one of `files` that is the file `target`, and its losses. A file in a folder of `files` has the
/// losses of that folder (then the first part is none). With `unlisted` not empty, any other
/// file that is there may be one no longer listed (the first part is none too), except those of
/// `replaced`, which are real paths. Nothing for a file of `acknowledged`, or with that list for a
/// file that is gone since: its real path, which the list may name, can't be found any more.
///
/// A canonical name in `acknowledged` counts only while it still resolves to itself.
fn lost_in<'a>(
    files: impl Iterator<Item = (&'a str, &'a [String])>,
    unlisted: &'a [String],
    replaced: &[String],
    acknowledged: &[String],
    target: &str,
) -> Option<(Option<&'a str>, &'a [String])> {
    let mut files = files.peekable();
    if files.peek().is_none() && unlisted.is_empty() {
        return None;
    }
    let target = ResolvedFile::new(target);
    let real = target.real().and_then(Path::to_str);
    let names_it = |files: &[String]| real.is_some_and(|real| files.iter().any(|file| file == real));
    // Prefer a source's own losses when another source path links to it.
    let mut linked = None;
    let mut folder = None;
    let listed = files.find(|entry| {
        if !target.is(entry.0) {
            if folder.is_none() && target.is_inside(entry.0) {
                folder = Some(entry.1);
            }
            return false;
        }
        if std::fs::symlink_metadata(entry.0).is_ok_and(|meta| meta.file_type().is_symlink()) {
            linked.get_or_insert(*entry);
            return false;
        }
        true
    });
    let lost = match listed.or(linked) {
        Some((file, losses)) => (Some(file), losses),
        None if let Some(losses) = folder => (None, losses),
        None if unlisted.is_empty() || target.real().is_none() || names_it(replaced) => return None,
        None => (None, unlisted),
    };
    let gone = !acknowledged.is_empty() && target.real().is_none();
    let accepted = gone || names_it(acknowledged) || acknowledged.iter().any(|file| target.is_canonical(file));
    (!accepted).then_some(lost)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::Session;

    /// The list keeps the files read last. A file it no longer has can't be told from any other, so
    /// every other file that is there asks until a save replaces it, but not a new one.
    #[test]
    fn past_the_most_files_any_other_file_there_asks() {
        let dir = TempDir::new("losses-many");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        for name in ["0.svg", "1.svg", "own.svg", "unrelated.svg"] {
            std::fs::write(path(name), b"art").unwrap();
        }
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let st = s.doc_mut().unwrap();
        for i in 0..MAX_OTHER_FILES {
            st.other_losses.read(&path(&format!("{i}.svg")), vec![format!("art {i}")]);
        }
        let none = json!({});
        assert_eq!(document_losses(st, &path("0.svg"), &none), Some(&["art 0".to_string()][..]));
        assert_eq!(document_losses(st, &path("unrelated.svg"), &none), None);

        st.other_losses.read(&path("last.svg"), vec!["the last art".into()]);
        assert_eq!(st.other_losses.files.len(), MAX_OTHER_FILES);
        assert_eq!(document_losses(st, &path("own.svg"), &none), Some(&[UNLISTED.to_string()][..]));
        st.other_losses.forget(&[path("own.svg")]);
        let source = crate::cmd::fileio::lossy_source(st, &none).unwrap();
        for (name, lost) in [
            ("0.svg", Some(UNLISTED)),
            ("unrelated.svg", Some(UNLISTED)),
            ("1.svg", Some("art 1")),
            ("last.svg", Some("the last art")),
            ("own.svg", None),
            ("new.svg", None),
        ] {
            let lost = lost.map(|l| vec![l.to_string()]);
            assert_eq!(document_losses(st, &path(name), &none), lost.as_deref(), "{name}");
            assert_eq!(source.losses(&path(name)), lost.as_deref(), "{name}, checked later");
        }
        // A data file can't be acknowledged, so only the listed files refuse one.
        let source = LossySource::for_data_file(st).unwrap();
        assert_eq!(source.losses(&path("unrelated.svg")), None);
        assert_eq!(source.losses(&path("1.svg")), Some(&["art 1".to_string()][..]));
        let source = crate::cmd::fileio::lossy_source(st, &none).unwrap();
        // The path it names answers for that file alone.
        let answer = json!({"acknowledgeLoss": [source.lost(&path("0.svg")).unwrap().file]});
        assert_eq!(document_losses(st, &path("0.svg"), &answer), None);
        assert_eq!(document_losses(st, &path("unrelated.svg"), &answer), Some(&[UNLISTED.to_string()][..]));
        // Read again with something left out, a file that was replaced asks as any other does.
        st.other_losses.read(&path("own.svg"), vec!["new art".into()]);
        assert_eq!(document_losses(st, &path("own.svg"), &none), Some(&["new art".to_string()][..]));
        assert!(st.other_losses.replaced.is_empty(), "{:?}", st.other_losses.replaced);
    }

    /// A list of files accepts the losses of those alone, also by another spelling of the path.
    /// A path that has come to lead to another file by the time of the write is not accepted.
    #[test]
    fn a_list_of_files_acknowledges_those_alone() {
        let dir = TempDir::new("losses-acknowledged");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        std::fs::write(path("a.svg"), b"a").unwrap();
        std::fs::write(path("b.svg"), b"b").unwrap();
        std::fs::hard_link(path("a.svg"), path("link.svg")).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(path("a.svg"));
        st.import_losses = vec!["hidden layers".into()];
        st.other_losses.read(&path("b.svg"), vec!["hidden layers".into()]);

        let real = |name: &str| std::fs::canonicalize(path(name)).unwrap();
        let lost = crate::cmd::fileio::lossy_source(st, &json!({})).unwrap().lost(&path("link.svg")).unwrap();
        assert_eq!((Path::new(&lost.file), lost.losses.as_slice()), (real("a.svg").as_path(), &["hidden layers".to_string()][..]));
        let source = crate::cmd::fileio::lossy_source(st, &json!({"acknowledgeLoss": [lost.file]})).unwrap();
        assert_eq!(source.lost(&path("link.svg")), None);
        assert_eq!(source.lost(&path("a.svg")), None);
        assert_eq!(source.lost(&path("b.svg")).map(|lost| lost.file.into()), Some(real("b.svg")));
        std::fs::remove_file(path("link.svg")).unwrap();
        std::fs::hard_link(path("b.svg"), path("link.svg")).unwrap();
        assert_eq!(source.lost(&path("link.svg")).map(|lost| lost.file.into()), Some(real("b.svg")));
        std::fs::remove_file(path("a.svg")).unwrap();
        assert_eq!(source.lost(&path("a.svg")), None, "nothing is left to lose");
    }

    /// The file that a question names is one that the list takes, also for a relative path to a file
    /// that is gone.
    #[test]
    fn a_file_that_is_gone_is_named_by_an_absolute_path() {
        let gone = "vectorcraft-losses-gone/a.svg";
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(gone.into());
        st.import_losses = vec!["hidden layers".into()];
        let lost = crate::cmd::fileio::lossy_source(st, &json!({})).unwrap().lost(gone).unwrap();
        assert!(Path::new(&lost.file).is_absolute() && Path::new(&lost.file).ends_with(gone), "{}", lost.file);
        let answer = json!({"acknowledgeLoss": [lost.file]});
        assert_eq!(check_acknowledge_loss(&answer, "document.save", true).map_err(|e| e.to_string()), Ok(()));
        assert_eq!(document_losses(st, gone, &answer), None);
    }

    /// A step that an older version saved with a wrong value plays, and the write still asks.
    #[test]
    fn a_wrong_value_in_a_saved_step_reads_as_false() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some("a.svg".into());
        st.import_losses = vec!["hidden layers".into()];
        let step = json!({"acknowledgeLoss": "true"});
        let check = || check_acknowledge_loss(&step, "document.export", false).map_err(|e| e.to_string());
        assert_eq!(crate::cmd::reading_saved_step(true, check), Ok(()));
        assert!(check().unwrap_err().contains("must be true or false"));
        assert_eq!(super::super::overwrite_losses(st, "a.svg", &step), Some(&["hidden layers".to_string()][..]));
    }

    #[cfg(unix)]
    #[test]
    fn an_acknowledged_path_that_becomes_a_symlink_asks_again() {
        let dir = TempDir::new("losses-acknowledged-symlink");
        let first = dir.join("a.svg");
        let second = dir.join("b.svg");
        std::fs::write(&first, b"a").unwrap();
        std::fs::write(&second, b"b").unwrap();
        let path = first.to_str().unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(path.into());
        st.import_losses = vec!["hidden layers".into()];
        st.other_losses.read(second.to_str().unwrap(), vec!["hidden text".into()]);

        let lost = crate::cmd::fileio::lossy_source(st, &json!({})).unwrap().lost(path).unwrap();
        let answer = json!({"acknowledgeLoss": [lost.file]});
        assert_eq!(document_losses(st, path, &answer), None);
        std::fs::remove_file(&first).unwrap();
        std::os::unix::fs::symlink(&second, &first).unwrap();

        let source = crate::cmd::fileio::lossy_source(st, &answer).unwrap();
        let fresh = source.lost(path).unwrap();
        assert_eq!(Path::new(&fresh.file), std::fs::canonicalize(&second).unwrap().as_path());
        assert_eq!(fresh.losses, ["hidden text"]);
        assert_eq!(document_losses(st, path, &answer), Some(fresh.losses.as_slice()));
        assert!(source.lost(second.to_str().unwrap()).is_some());
        let fresh_answer = json!({"acknowledgeLoss": [fresh.file]});
        assert_eq!(document_losses(st, path, &fresh_answer), None);
    }

    /// The files of one save all count as replaced, the document's own among them.
    #[test]
    fn a_save_with_a_file_per_artboard_keeps_its_own_file_among_the_replaced() {
        let mut losses = OtherLosses { unlisted: vec![UNLISTED.to_string()], ..Default::default() };
        let written: Vec<String> = (0..=crate::cmd::newdoc::MAX_ARTBOARDS).map(|i| format!("not-there/{i}.eps")).collect();
        losses.forget(&written);
        assert_eq!(losses.replaced, written);
    }

    /// A list read from a file is cut to the same length.
    #[test]
    fn a_longer_list_read_from_a_file_is_limited() {
        let files: Vec<_> = (0..MAX_OTHER_FILES + 5).map(|i| json!({"file": format!("{i}.svg"), "losses": ["art"]})).collect();
        let read: OtherLosses = serde_json::from_value(json!({ "files": files })).unwrap();
        let limited = read.limited();
        assert_eq!(limited.files.len(), MAX_OTHER_FILES);
        assert_eq!(limited.files[0].file, "5.svg");
        assert_eq!(limited.unlisted, [UNLISTED]);
    }
}
