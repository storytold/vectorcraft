//! The version of a document's own file that the app last read or wrote. A save or an export that
//! nobody can answer a question about refuses to replace a file that another program changed since.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use serde_json::Value;

use super::access::{file_sha256, source_stamp};
use super::load::{entry_identity, links_in};
use super::{folder_of, same_file};
use crate::{DocState, EngineError, Result, Session, SourceStamp};

/// The largest file whose contents are read again as it opens, in bytes.
const MAX_COMPARED: u64 = 64 << 20;

/// A version of a document's own file ([`DocState::own_file_at`]).
#[derive(Clone, Debug)]
pub struct OwnFile {
    path: String,
    /// The stamp of the version read or written. `None` when the file changed during the read.
    stamp: Option<SourceStamp>,
    /// The SHA-256 of its contents; `None` when it isn't known.
    digest: Option<[u8; 32]>,
}

/// The stamp of the file at `path` now, also where automation may not read. `None` when no file is there.
fn current(path: &str) -> Option<SourceStamp> {
    crate::file_access::unconfined(|| source_stamp(path))
}

impl OwnFile {
    /// The version at `path` now, whose contents aren't read. `None` when no file is there.
    pub fn now(path: &str) -> Option<Self> {
        Some(Self { path: path.to_string(), stamp: Some(current(path)?), digest: None })
    }

    /// Records that the file at `path` changed during the read.
    pub(crate) fn changed_during_read(path: &str) -> Self {
        Self { path: path.to_string(), stamp: None, digest: None }
    }

    /// The version at `path` that was read when it had `stamp`.
    pub(crate) fn read(path: &str, stamp: Option<SourceStamp>) -> Option<Self> {
        let stamp = stamp?;
        let digest = (stamp.size <= MAX_COMPARED).then(|| file_sha256(path)).flatten();
        if current(path).is_none_or(|now| now != stamp || now.id != stamp.id) {
            return Some(Self::changed_during_read(path));
        }
        Some(Self { path: path.to_string(), stamp: Some(stamp), digest })
    }

    /// The version at `path` that a write left, with the `size` and time (`modified`) of the file
    /// written and the SHA-256 of the bytes written, when it is known.
    pub fn written(path: &str, size: u64, modified: Option<SystemTime>, digest: Option<[u8; 32]>) -> Self {
        Self { path: path.to_string(), stamp: Some(SourceStamp::new(size, modified)), digest }
    }

    /// The version at `path` that a write of bytes with the SHA-256 `digest` just left. `None` when no
    /// file is there.
    pub fn just_written(path: &str, digest: [u8; 32]) -> Option<Self> {
        // Another program may have replaced the file already: only the contents tell.
        Some(Self { path: path.to_string(), stamp: Some(SourceStamp { id: None, ..current(path)? }), digest: Some(digest) })
    }

    /// The path of the file, as the document names it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether `target` names this file, also through `..` or a link.
    pub fn is_at(&self, target: &str) -> bool {
        self.path == target || same_file(&self.path, target)
    }

    /// The hard links and symbolic links to this file in the folders of `paths`, spelled as an export spells
    /// the files that it writes beside those paths. A folder where automation may not write is not searched.
    pub fn links_beside<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut folders: BTreeSet<&str> = paths.into_iter().map(folder_of).collect();
        folders.retain(|folder| crate::file_access::check_write_unguarded(if folder.is_empty() { "." } else { folder }).is_ok());
        folders.into_iter().flat_map(|folder| links_in(folder, &self.path)).collect()
    }

    /// Refuses a write over the file when another program changed it since this version
    /// ([`Self::changed`]).
    pub fn check(&self) -> Result<()> {
        if self.changed() { Err(EngineError::ChangedOnDisk) } else { Ok(()) }
    }

    /// [`Self::check`] for a write to `path`, which led to this file before: another program may have put
    /// another file there since, for example in the place of a hard link.
    pub fn check_at(&self, path: &str) -> Result<()> {
        Self { path: path.to_string(), ..self.clone() }.check()
    }

    /// Whether another program changed the file since this version. A file that is gone, or that has
    /// the same contents under another time, has not changed. Neither has one that automation may not
    /// write: the writer refuses it, and no answer tells the state of the file.
    pub fn changed(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if super::access::may_write(&self.path).is_err() {
            return false;
        }
        let Some(now) = current(&self.path) else { return false };
        let Some(stamp) = self.stamp else { return true };
        if now == stamp && now.id.is_some() && now.id == stamp.id {
            return false;
        }
        if now.size != stamp.size {
            return true;
        }
        // Automation may write to a folder that it may not read: only the comparison leaves this function.
        let contents = |digest| Some((digest, crate::file_access::unconfined(|| file_sha256(&self.path))?));
        if let Some((digest, contents)) = self.digest.and_then(contents) {
            return digest != contents;
        }
        // The contents are not known: another file has another device or inode.
        let other_file =
            now.id.zip(stamp.id).is_some_and(|([device, inode, ..], [was_device, was_inode, ..])| (device, inode) != (was_device, was_inode));
        now != stamp || other_file
    }
}

/// Whether the paths have the same text or their entries have the same identity.
/// A symbolic link at either path is compared as an entry itself.
pub fn one_file(a: &str, b: &str) -> bool {
    a == b || matches!((entry_identity(a.as_ref()), entry_identity(b.as_ref())), (Some(a), Some(b)) if a == b)
}

/// The version of a document's own file, which the document shares with its writes in the background:
/// a write behind another one compares the file with what that one wrote.
#[derive(Clone, Debug, Default)]
pub struct OwnFileCell(Arc<Mutex<Option<OwnFile>>>);

impl OwnFileCell {
    /// The version it holds.
    pub fn get(&self) -> Option<OwnFile> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Replaces the version it holds, for the document and for each write that shares it.
    pub fn set(&self, file: Option<OwnFile>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = file;
    }
}

impl DocState {
    /// The version of the document's own file that the app last read or wrote; `None` when it isn't known.
    pub fn own_file(&self) -> Option<OwnFile> {
        self.own_file.get().filter(|file| self.path.as_deref() == Some(file.path()))
    }

    /// [`Self::own_file`] when `target` names that file ([`OwnFile::is_at`]).
    pub fn own_file_at(&self, target: &str) -> Option<OwnFile> {
        self.own_file().filter(|file| file.is_at(target))
    }

    /// The cell that holds [`Self::own_file`], for a write in the background.
    pub fn own_file_cell(&self) -> OwnFileCell {
        self.own_file.clone()
    }
}

impl Session {
    /// Records that the app wrote the version `written` of `target` for document `uid`, when that is the
    /// document's own file.
    pub fn note_own_file(&mut self, uid: u64, target: &str, written: OwnFile) {
        let Some(st) = self.document_mut(uid) else { return };
        let Some(own) = st.path.clone().filter(|own| own == target || same_file(own, target)) else { return };
        // The writes that wait for the file the document had before go on comparing that one.
        if st.own_file.get().is_some_and(|file| file.path != own) {
            st.own_file = OwnFileCell::default();
        }
        st.own_file.set(Some(OwnFile { path: own, ..written }));
    }
}

/// The document's own file while a command writes the front document ([`over_own_file_at`]).
struct Writing {
    /// The version the app last read or wrote, also one that the command wrote.
    file: OwnFile,
    /// The command wrote it.
    written: bool,
    /// The paths that led to it and that the command has not written yet, each with the version known then.
    #[cfg(not(target_arch = "wasm32"))]
    reached: Vec<(String, OwnFile)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Writing {
    /// The version that a write to `path` may replace: the one known now when `path` leads to the file, else
    /// the one that was known when it did earlier in the command. `None` when it never led there.
    fn replaceable(&mut self, path: &str) -> Option<OwnFile> {
        if self.file.is_at(path) {
            self.reached.retain(|(reached, _)| reached != path);
            self.reached.push((path.to_string(), self.file.clone()));
        }
        self.reached.iter().find(|(reached, _)| one_file(reached, path)).map(|(_, file)| file.clone())
    }

    /// Stops comparing the file at `path`, unless it leads to the document's file again.
    fn forget(&mut self, path: &str) {
        self.reached.retain(|(reached, _)| !one_file(reached, path));
    }
}

thread_local! {
    static WRITING: RefCell<Option<Writing>> = const { RefCell::new(None) };
}

/// Ends the comparison when the command ends, also by a panic.
struct EndWriting;

impl Drop for EndWriting {
    fn drop(&mut self) {
        WRITING.set(None);
    }
}

/// Runs `write`, a command that writes the front document to files. The engine's writers refuse to
/// replace the document's own file there when another program changed it, whichever name the command
/// gives the file. The version it writes is the document's. A `path` in the command's `params` that leads
/// to the file is compared as that file also when it leads to another one once the document is encoded.
pub(crate) fn over_own_file_at(s: &mut Session, params: &Value, write: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    over_own_file(s, |s| {
        if let Some(path) = params.get("path").and_then(Value::as_str) {
            will_write(path);
        }
        write(s)
    })
}

/// Notes, before the document is encoded, that the command writes the file at `path`: when it is the one
/// of [`over_own_file_at`], [`may_replace`] compares the file at `path` also once another one is there.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn will_write(path: &str) {
    WRITING.with_borrow_mut(|writing| writing.as_mut().and_then(|writing| writing.replaceable(path)));
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub(super) fn will_write(_: &str) {}

/// [`will_write`] for the files that the command writes into the folders of `paths` under names that are known
/// only once the document is encoded: each link there to the file of [`over_own_file_at`] is noted.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn will_write_beside<'a>(paths: impl IntoIterator<Item = &'a str>) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            let links = writing.file.links_beside(paths);
            writing.reached.retain(|(reached, _)| !links.contains(reached));
            writing.reached.extend(links.into_iter().map(|link| (link, writing.file.clone())));
        }
    });
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn will_write_beside<'a>(_: impl IntoIterator<Item = &'a str>) {}

/// Refuses to write the files at `paths`, before the first of them is written, when one of them leads to the
/// file of [`over_own_file_at`] and another program changed it ([`may_replace`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_own_file_among<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    paths.into_iter().try_for_each(|path| may_replace(path).map(drop))
}

/// The web replaces no files.
#[cfg(target_arch = "wasm32")]
pub(crate) fn check_own_file_among<'a>(_: impl IntoIterator<Item = &'a str>) -> Result<()> {
    Ok(())
}

/// [`over_own_file_at`] without the command's path.
fn over_own_file(s: &mut Session, write: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    let own = s.active().and_then(|st| Some((st.uid, st.own_file()?)));
    let Some((uid, file)) = own.filter(|_| WRITING.with_borrow(Option::is_none)) else { return write(s) };
    let _end = EndWriting;
    WRITING.set(Some(Writing {
        file,
        written: false,
        #[cfg(not(target_arch = "wasm32"))]
        reached: Vec::new(),
    }));
    let out = write(s);
    if let Some(Writing { file, written: true, .. }) = WRITING.take() {
        // Also when the command failed at a later file.
        let path = file.path.clone();
        s.note_own_file(uid, &path, file);
    }
    out
}

/// Whether `path` leads to the file of [`over_own_file_at`], or did earlier in the command; an error when
/// another program changed the file at `path`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn may_replace(path: &str) -> Result<bool> {
    let file = WRITING.with_borrow_mut(|writing| writing.as_mut().and_then(|writing| writing.replaceable(path)));
    let Some(file) = file else { return Ok(false) };
    file.check_at(path)?;
    Ok(true)
}

/// Records that the file at `path` was written, when it is the one of [`over_own_file_at`]: `metadata` is
/// that of the file written and `digest` the SHA-256 of its bytes.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn replaced(path: &str, metadata: &std::fs::Metadata, digest: [u8; 32]) {
    WRITING.with_borrow_mut(|writing| {
        let Some(writing) = writing.as_mut() else { return };
        // The file written in the place of a hard link is another one than the document's own.
        writing.forget(path);
        if writing.file.is_at(path) {
            writing.file.stamp = Some(SourceStamp::of(metadata));
            writing.file.digest = Some(digest);
            writing.written = true;
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use serde_json::json;

    use super::super::access::{write_file, write_file_with};
    use super::*;

    /// A document with an own file that the app wrote, and that file's path.
    fn saved(folder: &vectorcraft_testkit::TempDir) -> Result<(Session, String)> {
        let path = folder.join("own.svg").to_string_lossy().to_string();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 50, "height": 50}))?;
        s.execute("document.save", &json!({"path": path}))?;
        Ok((s, path))
    }

    #[test]
    fn one_file_matches_paths_without_following_symbolic_links() {
        let folder = vectorcraft_testkit::TempDir::new("one-file");
        let a = folder.join("a");
        let b = folder.join("b");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let a = a.to_str().unwrap();
        assert!(one_file(a, a));
        assert!(!one_file(a, b.to_str().unwrap()));

        #[cfg(any(unix, windows))]
        {
            let hard_link = folder.join("hard-link");
            std::fs::hard_link(a, &hard_link).unwrap();
            assert!(one_file(a, hard_link.to_str().unwrap()));

            let link = folder.join("link");
            #[cfg(unix)]
            std::os::unix::fs::symlink(a, &link).unwrap();
            #[cfg(windows)]
            if let Err(error) = std::os::windows::fs::symlink_file(a, &link) {
                const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
                assert_eq!(error.raw_os_error(), Some(ERROR_PRIVILEGE_NOT_HELD), "{error}");
                return;
            }
            let link = link.to_str().unwrap();
            assert!(one_file(link, link));
            assert!(!one_file(link, a));
            assert!(!one_file(a, link));
            if std::fs::File::open(folder.join("A")).is_ok() {
                assert!(one_file(link, folder.join("LINK").to_str().unwrap()));
            }
        }
    }

    #[test]
    fn a_file_changed_during_read_stays_changed_with_its_original_stamp() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-read");
        let path = folder.join("own.svg").to_string_lossy().into_owned();
        let original = b"original";
        std::fs::write(&path, original).unwrap();
        let stamp = source_stamp(&path).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, b"another version").unwrap();
        let read = OwnFile::read(&path, Some(stamp)).unwrap();
        std::fs::write(&path, original).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        assert_eq!(source_stamp(&path), Some(stamp));
        assert!(matches!(read.check(), Err(EngineError::ChangedOnDisk)));
    }

    /// Another program writes the file while the export is encoded: its version stays.
    #[test]
    fn a_version_written_during_the_encoding_is_kept() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-late");
        let (mut s, path) = saved(&folder).unwrap();
        let r = over_own_file(&mut s, |_| {
            write_file_with(&path, &mut |w| {
                w.write_all(b"export")?;
                std::fs::write(&path, "another program's version")
            })?;
            Ok(Value::Null)
        });
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "another program's version");
    }

    /// Another program puts its file in the place of a hard link to the document's file, before or while the
    /// writer of an export through that link runs: its file stays.
    #[test]
    fn a_file_put_in_the_place_of_a_hard_link_is_kept() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-hard-link");
        let (mut s, own) = saved(&folder).unwrap();
        let link = folder.join("link.svg").to_string_lossy().to_string();
        let replace_link = || std::fs::remove_file(&link).and_then(|()| std::fs::write(&link, "another program's version"));
        for staged in [false, true] {
            let _ = std::fs::remove_file(&link);
            std::fs::hard_link(&own, &link).unwrap();
            let r = over_own_file_at(&mut s, &json!({"path": link}), |_| {
                if staged {
                    write_file_with(&link, &mut |w| {
                        w.write_all(b"export")?;
                        replace_link()
                    })?;
                } else {
                    replace_link().unwrap();
                    write_file(&link, b"export")?;
                }
                Ok(Value::Null)
            });
            assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "staged: {staged}, {r:?}");
            assert_eq!(std::fs::read_to_string(&link).unwrap(), "another program's version", "staged: {staged}");
        }
    }

    /// The names that an export gives its files after the encoding can be hard links to the document's file:
    /// another program's file in the place of one stays, and none of the export's files is written. The link
    /// itself is replaced.
    #[test]
    fn a_file_put_in_the_place_of_an_artboards_hard_link_is_kept() {
        const OTHER: &str = "another program's version";
        let folder = vectorcraft_testkit::TempDir::new("own-file-artboard-link");
        let (mut s, own) = saved(&folder).unwrap();
        s.execute("artboard.new", &json!({"x": 100, "y": 0, "width": 50, "height": 50})).unwrap();
        let export = json!({"path": folder.join("sheet.png").to_string_lossy(), "format": "png", "range": "all"});
        let files = s.execute("document.export", &export).unwrap()["files"].clone();
        let [first, link] = [0, 1].map(|i| files[i].as_str().expect("a file per artboard").to_string());
        for path in [&first, &link] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::hard_link(&own, &link).unwrap();
        let late = link.clone();
        let encoding = std::rc::Rc::new(move |_, _, _: &str| {
            std::fs::remove_file(&late).and_then(|()| std::fs::write(&late, OTHER)).unwrap();
        });
        let r = crate::cancel::scope(&crate::cancel::CancelToken::new(), Some(encoding), || s.execute("document.export", &export));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), OTHER, "{r:?}");
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert!(!std::fs::exists(&first).unwrap(), "the first file is not written");
        std::fs::remove_file(&link).unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        s.execute("document.export", &export).unwrap();
        assert!(std::fs::read(&link).unwrap().starts_with(b"\x89PNG"), "the link is replaced");
        s.execute("document.save", &json!({})).unwrap();
    }

    /// Save for Web leaves a version of the document's file that another program wrote, also one that it puts in
    /// the place of a hard link with the name of a page's image while the image is encoded.
    #[test]
    fn a_web_export_keeps_another_programs_version() {
        const OTHER: &str = "another program's version";
        let folder = vectorcraft_testkit::TempDir::new("own-file-web");
        let (mut s, own) = saved(&folder).unwrap();
        std::fs::create_dir(folder.join("images")).unwrap();
        let (page, link) = (folder.join("page.html"), folder.join("images/page.gif"));
        std::fs::hard_link(&own, &link).unwrap();
        let late = link.clone();
        // Called for each file once all of them are encoded.
        s.replace_check = Some(Arc::new(move |path| {
            if std::path::Path::new(path) == late {
                std::fs::remove_file(&late).and_then(|()| std::fs::write(&late, OTHER)).unwrap();
            }
            false
        }));
        let r = s.execute("document.exportForWeb", &json!({"path": page.to_string_lossy(), "output": "html"}));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), OTHER, "{r:?}");
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
        assert!(!std::fs::exists(&page).unwrap(), "the page is not written");
        s.replace_check = None;
        std::fs::write(&own, OTHER).unwrap();
        for id in ["document.exportForWeb", "document.exportForWeb.saveColorTable"] {
            let r = s.execute(id, &json!({"path": own, "format": "gif"}));
            assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER, "{id}: {r:?}");
            assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{id}: {r:?}");
        }
        // The refusal comes before the question whether to replace the file.
        s.replace_check = Some(Arc::new(|_| true));
        let r = s.execute("document.exportForWeb", &json!({"path": own, "format": "gif"}));
        assert!(matches!(r, Err(EngineError::ChangedOnDisk)), "{r:?}");
    }

    /// Hard links and symbolic links to the file are found in the folders of the paths, other files are not.
    #[cfg(unix)]
    #[test]
    fn links_beside_a_path_are_found_where_writing_is_allowed() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-links-beside");
        let own = folder.join("own.svg");
        for name in ["out", "in"] {
            std::fs::create_dir(folder.join(name)).unwrap();
        }
        std::fs::write(&own, "own").unwrap();
        std::fs::write(folder.join("out/other.svg"), "other").unwrap();
        for link in ["out/symbolic.svg", "in/symbolic.svg"] {
            std::os::unix::fs::symlink(&own, folder.join(link)).unwrap();
        }
        let file = OwnFile::now(own.to_str().unwrap()).unwrap();
        let at = |name: &str| folder.join(name).to_string_lossy().to_string();
        let paths = [at("out/sheet.png"), at("in/sheet.png")];
        let links = || {
            let mut links = file.links_beside(paths.iter().map(String::as_str));
            links.sort();
            links
        };
        assert_eq!(links(), [at("in/symbolic.svg"), at("out/symbolic.svg")]);
        std::fs::hard_link(&own, folder.join("out/hard.svg")).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[&folder.join("in")], &[&folder.join("out")]).unwrap();
        assert_eq!(crate::file_access::confine(roots.as_ref(), links), [at("out/hard.svg"), at("out/symbolic.svg")]);
    }

    /// A hard link that is gone by the time it is written, and one that the command writes twice, are no
    /// other program's version.
    #[test]
    fn exports_through_a_hard_link_go_on_without_another_programs_file() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-hard-link-free");
        let (mut s, own) = saved(&folder).unwrap();
        let link = folder.join("link.svg").to_string_lossy().to_string();
        std::fs::hard_link(&own, &link).unwrap();
        over_own_file_at(&mut s, &json!({"path": link}), |_| {
            std::fs::remove_file(&link).unwrap();
            write_file(&link, b"first")?;
            write_file(&link, b"second")?;
            Ok(Value::Null)
        })
        .unwrap();
        assert_eq!(std::fs::read(&link).unwrap(), b"second");
        s.execute("document.save", &json!({})).unwrap();
    }

    /// The document knows the version a command wrote before it failed at a later file.
    #[test]
    fn a_command_that_fails_after_the_file_leaves_no_other_version() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-partial");
        let (mut s, path) = saved(&folder).unwrap();
        let r = over_own_file(&mut s, |_| {
            write_file(&path, b"first file")?;
            Err(EngineError::Other("the second file".into()))
        });
        assert!(r.is_err(), "{r:?}");
        assert!(!s.active().unwrap().own_file().unwrap().changed());
        s.execute("document.save", &json!({})).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_flush_failure_keeps_the_version_written() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-flush");
        let (mut s, path) = saved(&folder).unwrap();
        for export in [false, true] {
            let before = std::fs::read(&path).unwrap();
            s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
            vectorcraft_format::fail_next_folder_flush();
            let result = if export {
                over_own_file(&mut s, |_| {
                    write_file_with(&path, &mut |w| w.write_all(b"export"))?;
                    Ok(Value::Null)
                })
            } else {
                s.execute("document.save", &json!({}))
            };
            assert!(result.unwrap_err().to_string().contains("injected folder flush failure"));
            assert_ne!(std::fs::read(&path).unwrap(), before);
            let own = s.active().unwrap().own_file().unwrap();
            assert!(!own.changed());
            assert_eq!(own.digest, Some(file_sha256(&path).unwrap()));
            s.execute("document.save", &json!({})).unwrap();
        }
    }

    /// Automation that may not write the file learns nothing about its state from the comparison.
    #[test]
    fn a_file_outside_the_write_folders_is_not_compared() {
        let folder = vectorcraft_testkit::TempDir::new("own-file-outside");
        let (s, path) = saved(&folder).unwrap();
        std::fs::write(&path, "another program's version").unwrap();
        let file = s.active().unwrap().own_file().unwrap();
        assert!(file.changed());
        crate::file_access::confine(Some(&crate::file_access::AutomationRoots::none()), || assert!(!file.changed()));
    }
}
