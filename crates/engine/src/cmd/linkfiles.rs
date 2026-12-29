//! Looking for the files of linked images and placed documents in a folder the user picks, and its
//! subfolders (`links.findFiles`, searched on separate threads: [`super::findfiles`]). A file with
//! a linked file's name, in any letter case, is ranked by what the link saved
//! ([`vectorcraft_doc::LinkInfo`]): the same file (its size and hash), the same size (when the link
//! saved no hash, or the search ended while the file was hashed), or the name only.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use super::findfiles::{self, Limits, Visitor};
use super::{CommandSpec, EngineError, NodeId, Result, Session, always, bad, cmd, ids_param, recorded_switch_or};

/// The most linked files one search looks for.
const MAX_LINKS: usize = 1_000;
/// The longest folder path given (bytes).
const MAX_PATH: usize = 4096;

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "links.findFiles",
        "Find Linked Files",
        [],
        None,
        "{folder?: an absolute path, ids?: [image or placed document ids] (default: the active document's missing links), maxSeconds?: 60 (1 to 600), stop?: false (true: stop the last search)} with folder: look in it and its subfolders, on separate threads, for files with the names of the linked files (in any letter case), and answer at once with the search's state (searching while it runs); without folder: the last search's state, with the files found so far. Each linked file's files come best first: same (the size and hash saved with the link), size (the saved size, where there is no saved hash or the search ended while it compared the file), then name. Within each kind, a file whose name has the link's letter case comes first. Then each file's folder names are compared with the saved path's, from the innermost outward up to the first one that differs, and a file with more matching names comes first; files that still tie are listed by path. Before the comparison, the saved path's parent-folder steps (.., or the empty components of a classic Mac :: run) are resolved, and . components in a slash path are skipped. A search looks for at most 1000 linked files and keeps the first 10 files of each one's name, and up to 10 that are the same file; it ends once every linked file has its same file, and searches only the folders text.findFontFiles may search, with the same maxSeconds, depth and count limits. With automation read roots, a reply leaves out the files found outside the caller's roots, a link's path outside them, and the folder when it is outside them (error then gives the reason without the path); none on the web → {id (absent while idle), state: idle|searching|done|stopped|failed, folder?, links: [{name, path?, ids, files: [{path, size, match: same|size|name, caseDiffers?: true}]}], searched?: {folders, files, read}, skipped?, unreadable?, stopped?: stop|time|limit, error?, seconds?}",
        always,
        find
    )]
}

/// A linked file a search looks for: a file and content the objects `ids` show.
#[derive(Clone, Debug)]
pub(crate) struct Sought {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) ids: Vec<u64>,
    /// The file's size and hash when it was last read.
    pub(crate) size: Option<u64>,
    pub(crate) hash: Option<String>,
}

/// The session's last search for linked files (`links.findFiles`).
pub(crate) struct LinkSearch {
    /// The search's number in the session; [`stop`] takes it.
    pub(crate) id: u64,
    /// The folder as given.
    pub(crate) folder: String,
    /// The path of the document the links were taken from, which a relative link path starts from.
    pub(crate) doc: Option<String>,
    /// The walker visitor and its records of files found so far.
    pub(crate) files: Arc<LinkFiles>,
    pub(crate) search: findfiles::Search,
}

/// What a search saw of a file.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    size: u64,
    /// False while hashing or if the search interrupted it.
    hashed: bool,
    /// The hash when the read reached the recorded size.
    hash: Option<String>,
}

impl Seen {
    /// The same-file items for links whose saved size and hash match this file.
    fn same_items<'a>(&'a self, of_name: &'a [usize], links: &'a [Sought]) -> impl Iterator<Item = usize> + 'a {
        of_name.iter().copied().filter_map(move |i| {
            let link = &links[i];
            (self.hashed && self.hash.is_some() && link.size == Some(self.size) && link.hash == self.hash).then_some(links.len() + i)
        })
    }
}

/// The files read, by the path the search reports ([`findfiles::plain`]).
pub(crate) type Sizes = Arc<Mutex<HashMap<PathBuf, Seen>>>;

/// A file read until the search ends, which is an error of the read.
struct Until<'a, R> {
    r: R,
    stop: &'a dyn Fn() -> bool,
    /// Set when the search ended.
    cut_short: &'a Cell<bool>,
}

impl<R: Read> Read for Until<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.stop)() {
            self.cut_short.set(true);
            return Err(std::io::Error::other("the search ended"));
        }
        self.r.read(buf)
    }
}

/// The files a search for linked files reads: those with a linked file's name. Linked file `i` is
/// item `i` (a file of its name) and item `n + i` (the same file), of `n` linked files.
pub(crate) struct LinkFiles {
    /// The linked files' names in lowercase, each with the linked files of that name.
    names: HashMap<String, Vec<usize>>,
    links: Vec<Sought>,
    sizes: Sizes,
}

impl LinkFiles {
    /// Indexes the linked files by lowercase name for the walker and late results.
    pub(crate) fn new(links: Vec<Sought>, sizes: Sizes) -> Self {
        let mut names: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, l) in links.iter().enumerate() {
            names.entry(l.name.to_lowercase()).or_default().push(i);
        }
        Self { names, links, sizes }
    }
}

impl Visitor for LinkFiles {
    fn wants(&self, name: &str) -> bool {
        self.names.contains_key(&name.to_lowercase())
    }
    fn items(&self, path: &Path) -> Vec<usize> {
        self.items_until(path, &|| false)
    }
    fn items_until(&self, path: &Path, stop: &dyn Fn() -> bool) -> Vec<usize> {
        let Some(of_name) = path.file_name().and_then(|n| n.to_str()).and_then(|n| self.names.get(&n.to_lowercase())) else { return vec![] };
        let Ok(meta) = std::fs::symlink_metadata(path) else { return vec![] };
        let size = meta.len();
        let reported_path = findfiles::plain(path.to_path_buf());
        // Read once if any link with this name has a hash for this size.
        let cut_short = Cell::new(false);
        let read_hash = || {
            let file = Until { r: std::fs::File::open(path).ok()?, stop, cut_short: &cut_short };
            let (hash, read) = vectorcraft_doc::links::hash_reader_within(file, size).ok()?;
            (read == size).then_some(hash)
        };
        let hash = if of_name.iter().any(|&i| self.links[i].size == Some(size) && self.links[i].hash.is_some()) {
            lock(&self.sizes).insert(reported_path.clone(), Seen { size, hashed: false, hash: None });
            read_hash()
        } else {
            None
        };
        let seen = Seen { size, hashed: !cut_short.get(), hash };
        let mut items = of_name.clone();
        items.extend(seen.same_items(of_name, &self.links));
        lock(&self.sizes).insert(reported_path, seen);
        items
    }
}

/// The sizes map, also when a thread that held it panicked (entries are inserted whole).
fn lock(sizes: &Mutex<HashMap<PathBuf, Seen>>) -> MutexGuard<'_, HashMap<PathBuf, Seen>> {
    sizes.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The `maxSeconds` of a search for files, 60 when it is left out. A number outside 1 to 600 and a value of
/// another type are errors, except in a saved step, which uses the nearest end or 60 as when it was recorded.
pub(super) fn seconds_param(p: &Value, cmd: &str) -> Result<f64> {
    if super::is_reading_saved_step() {
        return Ok(p.get("maxSeconds").and_then(Value::as_f64).map_or(60.0, |seconds| seconds.clamp(1.0, 600.0)));
    }
    let seconds = super::number_or(p, "maxSeconds", 60.0, cmd)?;
    if !(1.0..=600.0).contains(&seconds) {
        return Err(bad(cmd, format!("`maxSeconds` must be from 1 to 600, not {seconds}")));
    }
    Ok(seconds)
}

fn find(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "links.findFiles";
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if recorded_switch_or(p, "stop", false, C)? {
        if let Some(l) = &s.link_search {
            l.search.stop();
        }
        return Ok(state(s));
    }
    let Some(folder) = p.get("folder").filter(|f| !f.is_null()) else { return Ok(state(s)) };
    let seconds = seconds_param(p, C)?;
    // Only checked here: the folder is read on a walker thread.
    let folder = folder
        .as_str()
        .filter(|f| !f.is_empty() && f.len() <= MAX_PATH && !f.contains(['\0', '\u{FFFD}']) && Path::new(f).is_absolute())
        .ok_or_else(|| bad(C, "`folder` must be an absolute folder path"))?
        .to_string();
    let st = s.active().ok_or_else(|| bad(C, "open a document to look for its linked files"))?;
    let ids = match p.get("ids") {
        None | Some(Value::Null) => None,
        Some(_) => {
            // Images and placed documents in opacity-mask art and in the art of symbols, graph
            // designs, patterns and stored brushes are named by their ids too (`links.list`).
            let ids = ids_param(p, "ids", C)?.unwrap_or_default();
            let doc = super::links::with_brush_art(&st.doc);
            let kind = |id: &NodeId| doc.stored_node(*id).map(|(n, _)| &n.kind);
            if let Some(value) = ids.iter().find(|id| kind(id).is_none()).map(|id| id.0) {
                return Err(bad(C, format!("no such object id {value}")));
            }
            let linkable = |id: &NodeId| matches!(kind(id), Some(NodeKind::Image(_) | NodeKind::PlacedDocument(_)));
            if let Some(id) = ids.iter().find(|id| !linkable(id)) {
                return Err(bad(C, format!("object {} is not an image or a linked file", id.0)));
            }
            Some(ids)
        }
    };
    let links: Vec<Sought> = super::links::files_to_find(st, ids.as_deref())
        .into_iter()
        .take(MAX_LINKS)
        .map(|(link, ids)| Sought {
            name: link.name().to_string(),
            ids: ids.iter().map(|id| id.0).collect(),
            size: link.size,
            hash: link.hash,
            path: link.path,
        })
        .collect();
    if links.is_empty() {
        return Err(bad(C, if ids.is_some() { "these objects show no linked files" } else { "no linked files are missing" }));
    }
    let doc = super::links::LinkBase::of(st).doc.map(str::to_string);
    // A new search stops the last one.
    s.link_search = None;
    let threads = s.search_threads.unwrap_or_else(findfiles::threads);
    let limits = Limits { seconds, ..Limits::default() };
    let files = Arc::new(LinkFiles::new(links, Sizes::default()));
    let search = findfiles::start(PathBuf::from(&folder), s.search_rules.clone(), limits, threads, 2 * files.links.len(), files.clone())
        .map_err(EngineError::Other)?;
    s.link_search = Some(LinkSearch { id: NEXT.fetch_add(1, Ordering::Relaxed), folder, doc, files, search });
    Ok(state(s))
}

/// How many folder names the file at `found` has in common with the saved path `saved` (whichever
/// system's separators it uses, [`vectorcraft_doc::links::path_separators`]), counted from the
/// innermost out up to the first that differs, compared in lowercase. The saved path's parent
/// components are resolved first: `..` in a `/` or `\` path, and each colon after the first in a
/// run of colons in a classic Mac OS path (`Disk:Projects:Art::photo.png` is in `Projects`).
fn shared_folders(saved: &str, found: &Path) -> usize {
    let separators = vectorcraft_doc::links::path_separators(saved);
    let classic = separators == [':'];
    let mut up = 0usize;
    let saved = saved.rsplit(separators).skip(1).filter(move |c| {
        let parent = if classic { c.is_empty() } else { *c == ".." };
        if parent {
            up += 1;
            return false;
        }
        if c.is_empty() || *c == "." && !classic {
            return false;
        }
        if up > 0 {
            up -= 1;
            return false;
        }
        true
    });
    let found = found.parent().into_iter().flat_map(|p| p.components().rev()).map_while(|c| match c {
        Component::Normal(n) => n.to_str(),
        _ => None,
    });
    saved.zip(found).take_while(|(a, b)| a.to_lowercase() == b.to_lowercase()).count()
}

/// Adds the files of `sizes` that an ended search's threads have not given yet to its `hits`, in path
/// order and up to the most files a search keeps.
fn add_late(hits: &mut Vec<(PathBuf, Vec<usize>)>, sizes: &HashMap<PathBuf, Seen>, links: &[Sought], names: &HashMap<String, Vec<usize>>) {
    let most = Limits::default();
    let mut counts: HashMap<usize, usize> = HashMap::new();
    for i in hits.iter().flat_map(|(_, items)| items) {
        *counts.entry(*i).or_default() += 1;
    }
    let given: HashSet<&PathBuf> = hits.iter().map(|(path, _)| path).collect();
    let mut late: Vec<(&PathBuf, &Seen)> = sizes.iter().filter(|(path, _)| !given.contains(path)).collect();
    late.sort_by_key(|(path, _)| *path);
    for (path, seen) in late {
        if hits.len() >= most.hits {
            break;
        }
        let Some(of_name) = path.file_name().and_then(|n| n.to_str()).and_then(|n| names.get(&n.to_lowercase())) else { continue };
        let items: Vec<usize> =
            of_name.iter().copied().chain(seen.same_items(of_name, links)).filter(|i| counts.get(i).is_none_or(|n| *n < most.per_item)).collect();
        for i in &items {
            *counts.entry(*i).or_default() += 1;
        }
        if !items.is_empty() {
            hits.push((path.clone(), items));
        }
    }
}

/// Where the session's last search stands (`links.findFiles` without `folder`).
fn state(s: &Session) -> Value {
    let Some(l) = &s.link_search else { return json!({ "state": "idle", "links": [] }) };
    let mut p = l.search.progress();
    let sizes = lock(&l.files.sizes).clone();
    let links = &l.files.links;
    let n = links.len();
    if p.end.is_some() {
        add_late(&mut p.hits, &sizes, links, &l.files.names);
    }
    // Only what the caller asking now may read: a search another caller started can hold more.
    let (folder, error) = p.keep_readable(&l.folder);
    // Per linked file: the files found, each with whether it is the same file.
    let mut found: Vec<Vec<(&Path, bool)>> = vec![vec![]; n];
    for (path, items) in &p.hits {
        let mut of: Vec<(usize, bool)> = vec![];
        for i in items {
            let (k, same) = if *i < n { (*i, false) } else { (i - n, true) };
            match of.iter_mut().find(|(j, _)| *j == k) {
                Some((_, s)) => *s |= same,
                None => of.push((k, same)),
            }
        }
        for (k, same) in of {
            if let Some(v) = found.get_mut(k) {
                v.push((path, same));
            }
        }
    }
    let links: Vec<Value> = links
        .iter()
        .zip(found)
        .map(|(link, files)| {
            let mut files: Vec<(u8, bool, usize, &Path, Option<u64>)> = files
                .into_iter()
                .map(|(path, same)| {
                    let seen = sizes.get(path);
                    let size = seen.map(|s| s.size);
                    // Compared by hash where the link saved one, unless the search ended meanwhile.
                    let hashed = link.hash.is_some() && seen.is_some_and(|s| s.hashed);
                    let rank = if same {
                        0
                    } else if size.is_some() && size == link.size && !hashed {
                        1
                    } else {
                        2
                    };
                    let case_differs = path.file_name().and_then(|f| f.to_str()) != Some(link.name.as_str());
                    (rank, case_differs, shared_folders(&link.path, path), path, size)
                })
                .collect();
            files.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)).then(a.3.cmp(b.3)));
            let files: Vec<Value> = files
                .into_iter()
                .map(|(rank, case_differs, _, path, size)| {
                    let kind = match rank {
                        0 => "same",
                        1 => "size",
                        _ => "name",
                    };
                    let mut f = json!({ "path": path.to_string_lossy(), "size": size, "match": kind });
                    if case_differs {
                        f["caseDiffers"] = json!(true);
                    }
                    f
                })
                .collect();
            let mut row = json!({ "name": link.name, "ids": link.ids, "files": files });
            super::links::note_path(&mut row, "path", &link.path, l.doc.as_deref());
            row
        })
        .collect();
    let mut out = json!({
        "id": l.id, "state": p.state(), "links": links,
        "searched": { "folders": p.folders, "files": p.files, "read": p.read },
        "skipped": p.skipped, "unreadable": p.unreadable, "seconds": (p.seconds * 10.0).round() / 10.0,
    });
    if let Some(folder) = folder {
        out["folder"] = json!(folder);
    }
    if let Some(why) = p.stopped() {
        out["stopped"] = json!(why);
    }
    if let Some(e) = error {
        out["error"] = json!(e);
    }
    out
}

/// Stop the session's search when it is the one numbered `id` (`links.findFiles`'s `id`): a newer
/// search, started by someone else, goes on.
pub fn stop(s: &mut Session, id: u64) {
    if let Some(l) = s.link_search.as_ref().filter(|l| l.id == id) {
        l.search.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_search_clamps_its_time_limit() {
        for (seconds, expected) in [(json!(0), 1.0), (json!(900), 600.0), (json!("90"), 60.0), (json!(null), 60.0)] {
            let p = json!({"maxSeconds": seconds});
            let got = crate::cmd::reading_saved_step(true, || seconds_param(&p, "links.findFiles")).unwrap();
            assert_eq!(got, expected);
        }
    }

    /// Reads files as [`LinkFiles`] does in a search that ends after `reads` reads of each.
    struct Ending(Arc<LinkFiles>, usize);

    impl Visitor for Ending {
        fn wants(&self, name: &str) -> bool {
            self.0.wants(name)
        }
        fn items(&self, path: &Path) -> Vec<usize> {
            let left = Cell::new(self.1);
            self.0.items_until(path, &|| left.replace(left.get().saturating_sub(1)) == 0)
        }
    }

    /// Finds no file, as a search whose threads have not given the files they read.
    struct Nothing;

    impl Visitor for Nothing {
        fn wants(&self, _: &str) -> bool {
            false
        }
        fn items(&self, _: &Path) -> Vec<usize> {
            vec![]
        }
    }

    fn finished_search(root: &Path, files: Arc<LinkFiles>, visitor: Arc<dyn Visitor>) -> Value {
        let rules = findfiles::Rules { user_content: vec![root.to_path_buf()], ..Default::default() };
        let search = findfiles::start(root.to_path_buf(), Some(rules), Limits::default(), 1, 2 * files.links.len(), visitor).unwrap();
        vectorcraft_testkit::wait_until("the search", || search.progress().end.is_some());
        let mut s = Session::new();
        s.link_search = Some(LinkSearch { id: 1, folder: root.to_string_lossy().into_owned(), doc: None, files, search });
        state(&s)
    }

    /// A file of the size a link saved is hashed whatever its length, and until the search ends: a file
    /// whose hash isn't known by then has the same size only, also before its thread has given it.
    #[test]
    fn a_file_is_hashed_until_the_search_ends() {
        let dir = vectorcraft_testkit::TempDir::new("linkfiles-hash-stop");
        let root = findfiles::plain(std::fs::canonicalize(&*dir).unwrap());
        let bytes = vec![7; 200_000];
        let file = root.join("a.png");
        std::fs::write(&file, &bytes).unwrap();
        let hash = Some(vectorcraft_doc::links::hash_bytes(&bytes));
        let links = vec![Sought { name: "a.png".into(), path: "/gone/a.png".into(), ids: vec![], size: Some(200_000), hash }];
        let ending = |reads: usize| {
            let files = Arc::new(LinkFiles::new(links.clone(), Sizes::default()));
            let visitor: Arc<dyn Visitor> = Arc::new(Ending(files.clone(), reads));
            (files, visitor)
        };
        let reading = Arc::new(LinkFiles::new(links.clone(), Sizes::default()));
        lock(&reading.sizes).insert(file, Seen { size: 200_000, hashed: false, hash: None });
        let nothing: Arc<dyn Visitor> = Arc::new(Nothing);
        for ((files, visitor), kind) in [(ending(2), "size"), (ending(100), "same"), ((reading, nothing), "size")] {
            let found = finished_search(&root, files, visitor);
            assert_eq!((&found["links"][0]["files"][0]["match"], &found["links"][0]["files"][0]["size"]), (&json!(kind), &json!(200_000)), "{found}");
        }
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_walker_visitor_sees_the_search_stop_during_a_file() {
        use std::sync::{OnceLock, atomic::AtomicBool};
        use vectorcraft_testkit::{TempDir, wait_until};

        #[derive(Default)]
        struct Paused {
            before_stop: OnceLock<bool>,
            resume: AtomicBool,
            after_stop: OnceLock<bool>,
        }

        impl Visitor for Paused {
            fn wants(&self, name: &str) -> bool {
                name == "a.png"
            }

            fn items(&self, _: &Path) -> Vec<usize> {
                vec![]
            }

            fn items_until(&self, _: &Path, stop: &dyn Fn() -> bool) -> Vec<usize> {
                self.before_stop.get_or_init(stop);
                wait_until("the test to resume the visitor", || self.resume.load(Ordering::Acquire));
                self.after_stop.get_or_init(stop);
                vec![]
            }
        }

        let dir = TempDir::new("linkfiles-walker-stop");
        let root = findfiles::plain(std::fs::canonicalize(&*dir).unwrap());
        std::fs::write(root.join("a.png"), b"image").unwrap();
        let rules = findfiles::Rules { user_content: vec![root.clone()], ..Default::default() };
        let visitor = Arc::new(Paused::default());
        let limits = Limits { seconds: 600.0, ..Limits::default() };
        let search = findfiles::start(root, Some(rules), limits, 1, 1, visitor.clone()).unwrap();
        wait_until("the visitor to begin reading the file", || visitor.before_stop.get().is_some());
        search.stop();
        visitor.resume.store(true, Ordering::Release);
        wait_until("the visitor to check whether the search stopped", || visitor.after_stop.get().is_some());
        assert_eq!(visitor.before_stop.get(), Some(&false));
        assert_eq!(visitor.after_stop.get(), Some(&true));
    }

    /// Files added late stay within the most files a search keeps of a name.
    #[test]
    fn late_files_keep_to_the_limit_of_a_name() {
        let most = Limits::default().per_item;
        let links = ["a.png", "b.png"].map(|name| Sought { name: name.into(), path: format!("/gone/{name}"), ids: vec![], size: None, hash: None });
        let files = LinkFiles::new(links.into(), Sizes::default());
        let sizes = (0..most + 2).map(|i| (PathBuf::from(format!("{i:03}/a.png")), Seen { size: 1, hashed: true, hash: None })).collect();
        let mut hits = vec![(PathBuf::from("011/a.png"), vec![0]), (PathBuf::from("b.png"), vec![1])];
        add_late(&mut hits, &sizes, &files.links, &files.names);
        let of_name: Vec<&Path> = hits.iter().filter(|(_, items)| items.contains(&0)).map(|(path, _)| path.as_path()).collect();
        assert_eq!((of_name.len(), of_name[0], of_name[most - 1]), (most, Path::new("011/a.png"), Path::new("008/a.png")));
    }

    /// A file whose hash is known when the search ends is found before its thread gives it.
    #[test]
    fn a_finished_file_is_reported_before_the_walker_gives_it() {
        let dir = vectorcraft_testkit::TempDir::new("linkfiles-finished");
        let root = findfiles::plain(std::fs::canonicalize(&*dir).unwrap());
        let file = root.join("a.png");
        let bytes = b"image";
        let size = bytes.len() as u64;
        std::fs::write(&file, bytes).unwrap();
        let hash = Some(vectorcraft_doc::links::hash_bytes(bytes));
        let links = vec![Sought { name: "a.png".into(), path: "/gone/a.png".into(), ids: vec![], size: Some(size), hash: hash.clone() }];
        let files = Arc::new(LinkFiles::new(links, Sizes::default()));
        assert_eq!(files.items(&file), [0, 1]);
        assert_eq!(lock(&files.sizes).get(&file).unwrap().hash, hash);
        let found = finished_search(&root, files, Arc::new(Nothing));
        assert_eq!(found["links"][0]["files"], json!([{ "path": file.to_string_lossy(), "size": size, "match": "same" }]));
    }

    /// Late files use case-insensitive names and match content only when both size and hash agree.
    /// Files already reported keep the items the walker supplied.
    #[test]
    fn late_files_match_links_from_their_names_sizes_and_hashes() {
        let link = |name: &str, size, hash: &str| Sought {
            name: name.into(),
            path: format!("/gone/{name}"),
            ids: vec![],
            size: Some(size),
            hash: Some(hash.into()),
        };
        let links =
            vec![link("a.png", 5, "same"), link("A.PNG", 5, "same"), link("a.png", 6, "same"), link("a.png", 5, "other"), link("b.png", 5, "same")];
        let files = LinkFiles::new(links, Sizes::default());
        let given = PathBuf::from("given/A.png");
        let late = PathBuf::from("late/A.png");
        let pending = PathBuf::from("pending/A.png");
        let seen = Seen { size: 5, hashed: true, hash: Some("same".into()) };
        let sizes =
            HashMap::from([(given.clone(), seen.clone()), (late.clone(), seen), (pending.clone(), Seen { size: 5, hashed: false, hash: None })]);
        let mut hits = vec![(given.clone(), vec![1])];
        add_late(&mut hits, &sizes, &files.links, &files.names);
        assert_eq!(hits, [(given, vec![1]), (late, vec![0, 1, 2, 3, 5, 6]), (pending, vec![0, 1, 2, 3])]);
    }
}
