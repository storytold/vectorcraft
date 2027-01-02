//! The folders automation may read and write (#832).
//!
//! `vectorcraft-cli mcp --automation-read-root <dir> --automation-write-root <dir>`, and
//! `vectorcraft --control <port>` with the same flags, confine the files an agent's commands
//! reach; each flag may be given more than once (#3546). [`AutomationRoots`] holds the folders of
//! each kind. While they are in force, every path a command reads goes through [`check_read`] and
//! every path it writes through [`check_write`]:
//!
//! - The path is made absolute against the working directory, as the file system reads it. Its
//!   links are followed: for a file that doesn't exist yet, the links of its nearest existing
//!   folder, the rest of the path being plain names (`..` below a missing folder is refused, and so
//!   is a link that leads nowhere).
//! - The result must lie inside one of the roots of its kind, compared by whole components
//!   (`/work2` isn't inside `/work`), exactly apart from the case of a Windows drive or share prefix.
//! - Read and write access are separate: a root given alone grants only its own kind of access.
//!
//! Roots are in force on a thread inside [`confine`], and in the whole process after
//! [`confine_process`] (`vectorcraft-cli mcp`, the desktop app with a control port), except inside
//! [`unconfined`]: what the person at the keyboard does, and the app's own folders (preferences,
//! Data Recovery, the library folders, VectorCraft's Fonts folder), which no agent names. Without
//! roots nothing is checked.
//!
//! A path is checked, then opened: a process that can change the folders in between (swapping in
//! a link) can still win that race. The roots keep an agent to the files it was given; they don't
//! guard against other programs on the computer. Plug-in files, the documents the desktop window opens
//! from a path and the font files that `text.findFontFiles` and `text.addFontFiles` read are also
//! checked once open, by the real path of the open file (`check_read_real`). The OK of import options
//! that placing a file asks for places the bytes read when they opened, and the real path of the file
//! those bytes were read from is checked too.
//!
//! [`ScriptScope`] holds the folders a running script's own files (its includes and `$.evalFile`)
//! are read from, and the places its `File` and `Folder` objects read and write, inside the roots.
//! [`ScriptGate`] holds the same places for the commands the script runs with `vc.run`, with the
//! files of the open documents, and for reading, the files the documents open when the run began
//! link to, each as the person last left the document.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use vectorcraft_doc::placed_document::ReadAccess;
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_doc::source;

/// Read access or write access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// The folders automation may read and write; a kind with no root grants no access of its kind.
#[derive(Debug)]
pub struct AutomationRoots {
    read: RootSet,
    write: RootSet,
    /// Every file of the computer, whatever the folders above ([`AutomationRoots::any_file`]).
    any_file: bool,
    /// Nothing is granted unless each of these says yes.
    while_on: Vec<StaysOn>,
}

/// Whether a person's setting is on now ([`AutomationRoots::any_file`]): asked again for each path.
#[derive(Clone)]
struct StaysOn(Arc<dyn Fn() -> bool + Send + Sync>);

// The function only answers yes or no, and a panic in it grants nothing, so roots may cross a caught panic.
impl std::panic::UnwindSafe for StaysOn {}
impl std::panic::RefUnwindSafe for StaysOn {}

impl std::fmt::Debug for StaysOn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StaysOn({})", (self.0)())
    }
}

/// The control method that an agent session started without folders sends each of its requests in, as
/// `{method, params}`: the window runs the request with any file while “Let agents use files outside their folders” is
/// on there, and refuses it with [`ANY_FILE_OFF`] while it is off.
pub const ANY_FILE_METHOD: &str = "agent.anyFile";

/// Why a request of a session started without folders is refused while the setting is off.
pub const ANY_FILE_OFF: &str = "this session was started without folders, and “Let agents use files outside their folders” is off in VectorCraft's Preferences › AI Integrations: start `mcp` with --automation-read-root and --automation-write-root, or a person turns the setting on there; nothing was run";

/// Why a path is refused after the setting that let automation use any file was turned off.
pub const ANY_FILE_TURNED_OFF: &str =
    "automation filesystem access is not granted: “Let agents use files outside their folders” was turned off in Preferences › AI Integrations";

#[derive(Clone, Debug, Default)]
struct RootSet {
    folders: Vec<Root>,
    /// Shares this scope may look up, from the given and resolved root names.
    shares: HashSet<String>,
}

impl RootSet {
    fn add(&mut self, root: Root, given: &Path) {
        self.shares.extend([given, &root.resolved].into_iter().filter_map(|path| match elsewhere(&path.to_string_lossy()) {
            Some(Elsewhere::Share(share)) => Some(share),
            _ => None,
        }));
        if !self.folders.iter().any(|r| r.resolved == root.resolved) {
            self.folders.push(root);
        }
    }

    fn contains(&self, other: &Self) -> bool {
        (!cfg!(windows) || other.shares.is_subset(&self.shares))
            && other.folders.iter().all(|o| self.folders.iter().any(|r| inside(&o.resolved, &r.resolved)))
    }
}

#[derive(Clone, Debug)]
struct Root {
    /// The folder made absolute, links followed: what paths are compared with.
    resolved: PathBuf,
    /// The same without Windows' `\\?\` prefix, for people.
    shown: PathBuf,
}

impl Root {
    /// The folder at `path`, which must exist.
    fn open(path: &Path, access: Access) -> Result<Self, String> {
        let kind = match access {
            Access::Read => "read",
            Access::Write => "write",
        };
        let resolved = std::fs::canonicalize(path)
            .and_then(|p| if p.is_dir() { Ok(p) } else { Err(std::io::ErrorKind::NotADirectory.into()) })
            .map_err(|e| format!("cannot open the automation {kind} root `{}`: {e}", path.display()))?;
        Ok(Self { shown: crate::paths::plain(resolved.clone()), resolved })
    }

    /// Walks the absolute `path` down from this folder, written `written` in it, to its first link.
    /// `None` when `path` isn't inside the folder, something in it doesn't exist, or a link has taken
    /// the place of the folder or of one above it.
    #[cfg(not(target_arch = "wasm32"))]
    fn walk(&self, path: &Path, written: &Path) -> Option<Walked> {
        let mut parts = path.components();
        if !written.components().all(|r| parts.next().is_some_and(|p| same_component(p, r))) {
            return None;
        }
        // A link put in the folder's place, or above it, since it was granted leads elsewhere.
        let above: Vec<&Path> = self.resolved.ancestors().collect();
        for folder in above.into_iter().rev() {
            note_lookup(folder);
            if std::fs::symlink_metadata(folder).ok()?.file_type().is_symlink() {
                return None;
            }
        }
        let mut at = self.resolved.clone();
        while let Some(part) = parts.next() {
            match part {
                Component::Normal(name) => at.push(name),
                // No link leads to `at`, so its parent is the folder that holds it.
                Component::ParentDir if at != self.resolved => {
                    at.pop();
                    continue;
                }
                _ => return None,
            }
            note_lookup(&at);
            let found = std::fs::symlink_metadata(&at).ok()?;
            if found.file_type().is_symlink() {
                let target = std::fs::read_link(&at).ok()?;
                return Some(Walked::Link(at.parent()?.join(target).join(parts.as_path())));
            }
            // Nothing is below a file, not even its parent folder as `..`.
            if !found.is_dir() && parts.clone().next().is_some() {
                return None;
            }
        }
        Some(Walked::Place(at))
    }
}

/// How far [`Root::walk`] came.
#[cfg(not(target_arch = "wasm32"))]
enum Walked {
    /// To the end: the path has no link.
    Place(PathBuf),
    /// To a link: the path with the link's target in its place, not looked up.
    Link(PathBuf),
}

impl AutomationRoots {
    /// The roots `read` and `write`, which must be existing folders (one given twice counts once);
    /// `None` when neither kind has any (nothing is confined then).
    pub fn new(read: &[&Path], write: &[&Path]) -> Result<Option<Arc<Self>>, String> {
        if read.is_empty() && write.is_empty() {
            return Ok(None);
        }
        let open = |paths: &[&Path], access: Access| -> Result<RootSet, String> {
            let mut roots = RootSet::default();
            for path in paths {
                roots.add(Root::open(path, access)?, path);
            }
            Ok(roots)
        };
        Ok(Some(Self::of_sets(open(read, Access::Read)?, open(write, Access::Write)?)))
    }

    fn of_sets(read: RootSet, write: RootSet) -> Arc<Self> {
        Arc::new(Self { read, write, any_file: false, while_on: Vec::new() })
    }

    /// Roots that grant every file of the computer while `on` says yes, and none once it says no. `on` is asked for each
    /// path, so work that is still running loses its access too. They count as roots in force ([`current`]): what asks
    /// whether automation is confined still finds that it is.
    pub fn any_file(on: impl Fn() -> bool + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { read: RootSet::default(), write: RootSet::default(), any_file: true, while_on: vec![StaysOn(Arc::new(on))] })
    }

    /// Whether these are [`Self::any_file`] roots, even when the setting is off.
    pub fn is_any_file(&self) -> bool {
        self.any_file
    }

    /// Whether these roots grant every file now ([`AutomationRoots::any_file`]).
    pub fn grants_any_file(&self) -> bool {
        self.any_file && self.is_on()
    }

    /// Whether each setting these roots depend on is on now.
    fn is_on(&self) -> bool {
        self.while_on.iter().all(|on| (on.0)())
    }

    /// Roots that grant no access of either kind: inside [`confine`] with them, every path a
    /// command reads or writes is refused.
    pub fn none() -> Arc<Self> {
        Self::of_sets(RootSet::default(), RootSet::default())
    }

    /// Roots that grant reading inside `real`, a folder's path with its links followed already. It
    /// is not looked up again, so a link put in its place since leads outside it. A path that isn't
    /// absolute grants nothing.
    pub fn reading(real: &Path) -> Arc<Self> {
        if !real.is_absolute() {
            return Self::none();
        }
        let mut read = RootSet::default();
        read.add(Root { resolved: real.to_path_buf(), shown: crate::paths::plain(real.to_path_buf()) }, real);
        Self::of_sets(read, RootSet::default())
    }

    /// May the file or folder at `path` be read (or written)? It must lie inside one of the roots
    /// of that kind. `Err` says why not.
    pub fn check(&self, path: &(impl AsRef<Path> + ?Sized), access: Access) -> Result<(), String> {
        self.check_resolved(path, access).map(drop)
    }

    /// [`AutomationRoots::check`] → `path` with its links followed, as it was compared with the
    /// roots. Looked up again, `path` may lead to a place that was not checked.
    pub fn check_resolved(&self, path: &(impl AsRef<Path> + ?Sized), access: Access) -> Result<PathBuf, String> {
        self.resolve_inside(path.as_ref(), access)
    }

    /// [`AutomationRoots::check_resolved`] for a [`Path`].
    fn resolve_inside(&self, path: &Path, access: Access) -> Result<PathBuf, String> {
        self.check_on()?;
        if self.any_file {
            // Asking the system about a device opens it.
            if cfg!(windows) && elsewhere(&path.to_string_lossy()) == Some(Elsewhere::Device) {
                let path = path.display();
                return Err(format!("automation path rejected: reserved device names are not allowed: {path}"));
            }
            return resolve(path);
        }
        let set = self.of(access);
        let roots = &set.folders;
        if roots.is_empty() {
            return Err(refused(roots, path, access));
        }
        // Resolving a path on another computer connects to it, and resolving a device opens it: unless
        // a root is on the same network share, such a path is refused by its name before anything is
        // looked up.
        if !cfg!(windows) || may_look_up(&path.to_string_lossy(), set) {
            let resolved = resolve(path)?;
            if roots.iter().any(|r| inside(&resolved, &r.resolved)) {
                return Ok(resolved);
            }
        }
        Err(refused(roots, path, access))
    }

    /// [`AutomationRoots::check`] for `real`, a path whose links have been followed already: it is
    /// compared with the roots as it is, and not looked up again.
    #[cfg(any(unix, windows))]
    pub fn check_real(&self, real: &Path, access: Access) -> Result<(), String> {
        self.check_on()?;
        let roots = &self.of(access).folders;
        if self.any_file || roots.iter().any(|r| inside(real, &r.resolved)) { Ok(()) } else { Err(refused(roots, real, access)) }
    }

    /// Where `path`, saved by an earlier caller, is with its links followed, when these roots allow
    /// looking it up. It is walked one name at a time, and a link is read, not opened: `None` when
    /// the path, or a link in it, leads outside the roots, or when something in it doesn't exist. No
    /// place outside the roots is asked about.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn locate_saved(&self, path: &Path, access: Access) -> Option<PathBuf> {
        /// The links followed at most, as many as Linux follows.
        const MAX_LINKS: usize = 40;
        if self.any_file || !self.is_on() {
            return self.check_resolved(path, access).ok().filter(|place| place.exists());
        }
        let mut path = std::path::absolute(path).ok()?;
        for _ in 0..=MAX_LINKS {
            match self.of(access).folders.iter().find_map(|r| r.walk(&path, &r.resolved).or_else(|| r.walk(&path, &r.shown)))? {
                Walked::Place(place) => return Some(place),
                Walked::Link(next) => path = next,
            }
        }
        None
    }

    /// `Err` once a setting these roots depend on is off.
    fn check_on(&self) -> Result<(), String> {
        if self.is_on() { Ok(()) } else { Err(ANY_FILE_TURNED_OFF.into()) }
    }

    /// The folders of the kind `access`, as people read them; none for roots that grant every file.
    pub fn folders(&self, access: Access) -> impl Iterator<Item = &Path> {
        self.of(access).folders.iter().map(|r| r.shown.as_path())
    }

    /// The roots of the kind `access`.
    fn of(&self, access: Access) -> &RootSet {
        match access {
            Access::Read => &self.read,
            Access::Write => &self.write,
        }
    }

    /// The roots that grant only what both `self` and `other` grant: for each kind, every root of
    /// one that lies inside a root of the other. A kind left with none grants no access of its kind.
    pub fn intersect(&self, other: &Self) -> Arc<Self> {
        let both = |a: &RootSet, b: &RootSet| {
            let mut folders: Vec<Root> = Vec::new();
            for r in a
                .folders
                .iter()
                .filter(|r| b.folders.iter().any(|o| inside(&r.resolved, &o.resolved)))
                .chain(b.folders.iter().filter(|o| a.folders.iter().any(|r| inside(&o.resolved, &r.resolved))))
            {
                if !folders.iter().any(|o| o.resolved == r.resolved) {
                    folders.push(r.clone());
                }
            }
            let shares = if folders.is_empty() { HashSet::new() } else { a.shares.intersection(&b.shares).cloned().collect() };
            RootSet { folders, shares }
        };
        let (read, write) = match (self.any_file, other.any_file) {
            (true, _) => (other.read.clone(), other.write.clone()),
            (false, true) => (self.read.clone(), self.write.clone()),
            (false, false) => (both(&self.read, &other.read), both(&self.write, &other.write)),
        };
        let mut while_on = self.while_on.clone();
        while_on.extend(other.while_on.iter().filter(|on| !self.while_on.iter().any(|own| Arc::ptr_eq(&own.0, &on.0))).cloned());
        Arc::new(Self { read, write, any_file: self.any_file && other.any_file, while_on })
    }

    /// Whether these roots grant everything `other` grants: each root of `other` lies inside one of
    /// these roots of the same kind and, on Windows, these roots allow lookup on each network share
    /// that `other` does.
    pub fn contains(&self, other: &Self) -> bool {
        self.contains_kind(other, Access::Read) && self.contains_kind(other, Access::Write)
    }

    /// [`AutomationRoots::contains`] for one kind of access. Roots without a folder of that kind, and those whose setting
    /// is off, grant nothing, which any roots contain.
    fn contains_kind(&self, other: &Self, access: Access) -> bool {
        if !other.is_on() || (!other.any_file && other.of(access).folders.is_empty()) {
            return true;
        }
        self.is_on() && (self.any_file || (!other.any_file && self.of(access).contains(other.of(access))))
    }

    /// Whether these roots and `other` let the same files be read: each read root of either lies
    /// inside a read root of the other and, on Windows, both allow lookup on the same network shares.
    pub fn same_reads(&self, other: &Self) -> bool {
        self.contains_kind(other, Access::Read) && other.contains_kind(self, Access::Read)
    }

    /// The roots for people: `read A, B; write C` (`none` for a kind without any).
    pub fn describe(&self) -> String {
        if self.grants_any_file() {
            return "read any file; write any file".to_string();
        }
        let list = |roots: &[Root]| {
            if roots.is_empty() { "none".to_string() } else { roots.iter().map(|r| r.shown.display().to_string()).collect::<Vec<_>>().join(", ") }
        };
        format!("read {}; write {}", list(&self.read.folders), list(&self.write.folders))
    }
}

/// Why `path` is refused `access` under `roots`, the roots of that kind.
fn refused(roots: &[Root], path: &Path, access: Access) -> String {
    let path = path.display();
    // The messages are spelled out whole, as the translation catalogs match them.
    if roots.is_empty() {
        return match access {
            Access::Read => format!("automation filesystem access is not granted: read authority is absent: {path}"),
            Access::Write => format!("automation filesystem access is not granted: write authority is absent: {path}"),
        };
    }
    let shown: Vec<String> = roots.iter().map(|r| r.shown.display().to_string()).collect();
    match (shown.as_slice(), access) {
        ([root], Access::Read) => format!("automation path rejected: outside the read root {root}: {path}"),
        ([root], Access::Write) => format!("automation path rejected: outside the write root {root}: {path}"),
        (_, Access::Read) => format!("automation path rejected: outside the read roots {roots}: {path}", roots = shown.join(", ")),
        (_, Access::Write) => format!("automation path rejected: outside the write roots {roots}: {path}", roots = shown.join(", ")),
    }
}

/// Where the roots are in force on a thread ([`confine`], [`unconfined`]).
#[derive(Clone, Debug)]
enum Scope {
    Confined(Arc<AutomationRoots>),
    Unconfined,
}

thread_local! {
    /// This thread's scope; `None`: the process's roots ([`confine_process`]).
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// The roots in force in every thread outside [`confine`] and [`unconfined`].
static PROCESS: OnceLock<Arc<AutomationRoots>> = OnceLock::new();

/// Put `roots` in force in the whole process, for good. `false` when roots were in force already
/// (they stay as they were).
pub fn confine_process(roots: Arc<AutomationRoots>) -> bool {
    PROCESS.set(roots).is_ok()
}

/// Puts the scope it replaced back when dropped (also when `f` panics).
struct Restore(Option<Scope>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        SCOPE.with(|s| *s.borrow_mut() = previous);
    }
}

/// Tells the document model that what this thread may read has just changed, for as long as the
/// answer is kept: to every file, or to the files that the roots and the script gate allow.
fn changed_reads() -> ReadAccess {
    let ungated = GATE_READS_EXEMPT.with(std::cell::Cell::get) || !in_script_command();
    if ungated && current().is_none() { ReadAccess::every_file() } else { ReadAccess::some_files() }
}

fn with_scope<T>(scope: Option<Scope>, f: impl FnOnce() -> T) -> T {
    let _restore = Restore(SCOPE.with(|s| s.replace(scope)));
    let _reads = changed_reads();
    f()
}

/// Run `f` with `roots` in force on this thread (`None`: as things stand).
pub fn confine<T>(roots: Option<&Arc<AutomationRoots>>, f: impl FnOnce() -> T) -> T {
    match roots {
        Some(r) => with_gate_reads_exempt(false, || with_scope(Some(Scope::Confined(r.clone())), f)),
        None => f(),
    }
}

/// Run `f` with no roots in force on this thread: what the person at the keyboard does, and the
/// app's own folders.
pub fn unconfined<T>(f: impl FnOnce() -> T) -> T {
    with_gate_reads_exempt(true, || with_scope(Some(Scope::Unconfined), f))
}

/// Run `f`, a read of a file in one of the app's own folders, with reads exempt from the gate of
/// the script command this thread runs. Unlike [`unconfined`], the roots in force still apply.
pub fn app_folder_read<T>(f: impl FnOnce() -> T) -> T {
    with_gate_reads_exempt(true, f)
}

thread_local! {
    /// Are reads on this thread exempt from the gate of the script command it runs? Only inside an
    /// [`unconfined`] or an [`app_folder_read`] entered after the gate was put in force
    /// ([`with_script_gate`]).
    static GATE_READS_EXEMPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Puts the exemption it replaced back when dropped (also when `f` panics).
struct RestoreExempt(bool);

impl Drop for RestoreExempt {
    fn drop(&mut self) {
        GATE_READS_EXEMPT.with(|e| e.set(self.0));
    }
}

fn with_gate_reads_exempt<T>(exempt: bool, f: impl FnOnce() -> T) -> T {
    let _restore = RestoreExempt(GATE_READS_EXEMPT.with(|e| e.replace(exempt)));
    let _reads = changed_reads();
    f()
}

/// `scope`, or for a thread without one, the `process` roots in force now (none: unconfined).
fn resolved(scope: Option<Scope>, process: Option<&Arc<AutomationRoots>>) -> Scope {
    scope.unwrap_or_else(|| match process {
        Some(r) => Scope::Confined(r.clone()),
        None => Scope::Unconfined,
    })
}

/// This thread's scope, with the gate of the script command it runs, to carry to work it hands to
/// another thread ([`ScopeHandle::run`]).
#[derive(Clone, Debug)]
pub struct ScopeHandle(Option<Scope>, Option<Arc<ScriptGate>>, bool);

impl ScopeHandle {
    /// The scope of the calling thread.
    pub fn capture() -> Self {
        Self(SCOPE.with(|s| s.borrow().clone()), GATE.with(|g| g.borrow().clone()), GATE_READS_EXEMPT.with(std::cell::Cell::get))
    }

    /// The automation roots of the calling thread, without the gate of the script command it runs.
    pub fn capture_roots() -> Self {
        Self(SCOPE.with(|s| s.borrow().clone()), None, false)
    }

    /// Whether automation roots are in force in this scope.
    pub fn is_confined(&self) -> bool {
        self.roots().is_some()
    }

    /// [`ScopeHandle::capture`], except that a thread with no scope of its own takes the process's
    /// roots as they are now ([`confine_process`]): work captured before the process is confined
    /// stays unconfined on the thread that runs it, as it would have been had it run on the calling
    /// thread at once.
    pub fn capture_now() -> Self {
        let scope = resolved(SCOPE.with(|s| s.borrow().clone()), PROCESS.get());
        Self(Some(scope), GATE.with(|g| g.borrow().clone()), GATE_READS_EXEMPT.with(std::cell::Cell::get))
    }

    /// Whether this scope allows everything `other` allows: its roots are none, or each root of
    /// `other` lies inside one of its roots of the same kind, and its script gate is none or the
    /// same gate.
    fn covers(&self, other: &Self) -> bool {
        let gate = match (&self.1, &other.1) {
            (None, _) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (Some(_), None) => false,
        };
        gate && self.roots_cover(other)
    }

    /// Whether this scope's roots are none, or each root of `other` lies inside one of its roots
    /// of the same kind.
    fn roots_cover(&self, other: &Self) -> bool {
        match (self.roots(), other.roots()) {
            (None, _) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(&a, &b) || a.contains(&b),
            (Some(_), None) => false,
        }
    }

    /// Whether this scope allows everything the calling thread's scope allows
    /// ([`ScopeHandle::covers`]) and the calling thread's roots cover this scope's roots too, so
    /// work run in the calling thread's scope reaches the same files this scope reaches.
    pub fn matches_current(&self) -> bool {
        let current = Self::capture();
        self.covers(&current) && current.roots_cover(self)
    }

    /// Whether this scope and `other` allow the same: each covers the other, and reads are exempt
    /// from the gate in both or in neither.
    pub fn same(&self, other: &Self) -> bool {
        self.2 == other.2 && self.covers(other) && other.covers(self)
    }

    /// Whether this scope and `other` let the same files be read: script gates that let the same
    /// files be read ([`ScriptGate::same_reads`]), reads exempt from them in both or in neither, and
    /// read roots that each lie inside the other's ([`AutomationRoots::same_reads`]). Write roots are
    /// not compared.
    pub fn same_reads(&self, other: &Self) -> bool {
        let gates = same_gate_reads(self.1.as_ref(), other.1.as_ref());
        let roots = match (self.roots(), other.roots()) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(&a, &b) || a.same_reads(&b),
            _ => false,
        };
        gates && self.2 == other.2 && roots
    }

    /// Run `f` in the captured scope.
    pub fn run<T>(self, f: impl FnOnce() -> T) -> T {
        let Self(scope, gate, exempt) = self;
        with_gate(gate, || with_gate_reads_exempt(exempt, || with_scope(scope, f)))
    }

    /// The roots in force in this scope, if any (as [`current`] gives them on its thread).
    fn roots(&self) -> Option<Arc<AutomationRoots>> {
        match &self.0 {
            Some(Scope::Confined(r)) => Some(r.clone()),
            Some(Scope::Unconfined) => None,
            None => PROCESS.get().cloned(),
        }
    }

    /// Whether each setting that the roots of this scope depend on is on now ([`AutomationRoots::any_file`]).
    fn is_on(&self) -> bool {
        self.roots().is_none_or(|roots| roots.is_on())
    }

    /// The captured scope narrowed to what the calling thread may reach as well: the roots of both
    /// are in force ([`AutomationRoots::intersect`]), and without roots in either, none are. The
    /// script gates of both are in force too, and reads are exempt from them only where both are.
    pub fn within_current(self) -> Self {
        let here = Self::capture();
        let gate = match (self.1.clone(), here.1.clone()) {
            (None, None) => None,
            (Some(g), None) | (None, Some(g)) => Some(g),
            (Some(a), Some(b)) if Arc::ptr_eq(&a, &b) => Some(a),
            (Some(a), Some(b)) => Some(Arc::new(a.followed_by(b))),
        };
        let exempt = self.2 && here.2;
        let scope = match (self.roots(), here.roots()) {
            (None, None) => self.0,
            (Some(r), None) | (None, Some(r)) => Some(Scope::Confined(r)),
            (Some(a), Some(b)) if Arc::ptr_eq(&a, &b) => Some(Scope::Confined(a)),
            (Some(a), Some(b)) => Some(Scope::Confined(a.intersect(&b))),
        };
        Self(scope, gate, exempt)
    }
}

/// Whether two scopes with these gates (`None`: no gate) let the same files be read, as far as the
/// gates go ([`ScriptGate::same_reads`]).
fn same_gate_reads(a: Option<&Arc<ScriptGate>>, b: Option<&Arc<ScriptGate>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.same_reads(b),
        _ => false,
    }
}

/// What a caller may read. The document model notes it with each file that it read for that caller
/// ([`vectorcraft_doc::placed_document::set_read_scope`]).
#[derive(Debug)]
pub struct CallerScope {
    scope: ScopeHandle,
    /// Whether each setting that the roots of the scope depend on was on when it was captured
    /// ([`AutomationRoots::any_file`]).
    on: bool,
}

impl CallerScope {
    /// The caller on the calling thread, in its scope as it is now ([`ScopeHandle::capture_now`]).
    pub fn capture() -> Self {
        let scope = ScopeHandle::capture_now();
        let on = scope.is_on();
        Self { scope, on }
    }
}

impl vectorcraft_doc::placed_document::ReadScope for CallerScope {
    fn same_here(&self) -> bool {
        let here = ScopeHandle::capture_now();
        // The scopes are compared by what their roots grant now, so the settings of both have to be as they were.
        self.scope.same_reads(&here) && [&self.scope, &here].into_iter().all(|scope| scope.is_on() == self.on)
    }

    fn could_read(&self) -> bool {
        self.on
    }
}

/// What a command a running script runs (`vc.run`) may read and write: the places the script's
/// `File` and `Folder` objects may ([`ScriptScope`]), and the files the documents open in the app
/// were opened from or saved to by the person (`DocState::as_person_left`). Reading, and
/// only reading, the files the documents link to as the person left them when the run began is
/// allowed as well ([`ScriptGate::linked`]). The automation roots apply as well. A path refused by
/// its name alone ([`ScriptScope::refused_by_name`]) is refused here too.
#[derive(Clone, Debug)]
pub struct ScriptGate {
    pub read: ScriptScope,
    pub write: ScriptScope,
    /// The paths of the open documents' files, as the documents held them when the person last
    /// opened or saved them. A document a script's command opened has none here.
    pub documents: Vec<String>,
    /// The real paths of the files the script's `File` objects hold open for writing, which a
    /// command does not write: the run's end would write the objects' bytes over them.
    pub held: Vec<PathBuf>,
    /// The files the documents link to as the person left them when the run began: readable, not
    /// writable.
    pub linked: LinkedFiles,
    /// Another gate a path must pass as well ([`ScopeHandle::within_current`]).
    pub also: Option<Arc<ScriptGate>>,
}

/// The files the commands a script runs may only read because the documents open when the run
/// began link to them as the person left them ([`ScriptGate::linked`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkedFiles {
    /// The real paths of the files, as they were when the run's first command was run, sorted. A
    /// path that leads to another file now is not one of them.
    files: Arc<[PathBuf]>,
}

impl LinkedFiles {
    /// These files and the files at `paths` ([`ScriptGate::real_files`]).
    pub fn with(&self, paths: impl IntoIterator<Item = String>) -> Self {
        let mut files = [&*self.files, &*ScriptGate::real_files(paths).files].concat();
        files.sort();
        files.dedup();
        Self { files: files.into() }
    }

    /// Is `real`, a real path, one of the files?
    fn has(&self, real: &Path) -> bool {
        self.files.binary_search_by(|f| f.as_path().cmp(real)).is_ok()
    }
}

impl ScriptGate {
    /// The real paths of the files at `paths` that are files now, each once, for
    /// [`ScriptGate::linked`]. A path refused by its name alone, and one that cannot be resolved,
    /// is left out.
    pub fn real_files(paths: impl IntoIterator<Item = String>) -> LinkedFiles {
        let mut real: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !ScriptScope::refused_by_name(Path::new(p)))
            .filter_map(|p| resolve(&p).ok())
            .filter(|p| p.is_file())
            .collect();
        real.sort();
        real.dedup();
        LinkedFiles { files: real.into() }
    }

    /// This gate with `next` at the end of its chain of `also` gates, so a path must pass every
    /// gate already in the chain as well as `next`.
    fn followed_by(&self, next: Arc<ScriptGate>) -> ScriptGate {
        let also = match &self.also {
            None => next,
            Some(also) if Arc::ptr_eq(also, &next) => next,
            Some(also) => Arc::new(also.followed_by(next)),
        };
        ScriptGate { also: Some(also), ..self.clone() }
    }

    /// Whether this gate and `other` let the same files be read: they are made from the same places,
    /// documents and linked files, as those of two commands of one script are while it changes none.
    fn same_reads(&self, other: &Self) -> bool {
        self.read == other.read
            && self.write == other.write
            && self.documents == other.documents
            && self.linked == other.linked
            && same_gate_reads(self.also.as_ref(), other.also.as_ref())
    }

    /// May `path` be read (or written) through this gate?
    pub fn check(&self, path: &(impl AsRef<Path> + ?Sized), access: Access) -> Result<(), String> {
        self.check_path(path.as_ref(), access)
    }

    /// [`ScriptGate::check`] for a [`Path`].
    fn check_path(&self, path: &Path, access: Access) -> Result<(), String> {
        if let Some(also) = &self.also {
            also.check_path(path, access)?;
        }
        let real = if ScriptScope::refused_by_name(path) { None } else { resolve(path).ok() };
        if real.is_some_and(|real| self.allows_real(&real, access)) { Ok(()) } else { Err(format!("Script file access denied: {}", path.display())) }
    }

    /// [`ScriptGate::check`] for `real`, a path whose links have been followed already: it is
    /// compared as it is, and not looked up again.
    #[cfg(any(unix, windows))]
    pub fn check_real(&self, real: &Path, access: Access) -> Result<(), String> {
        if let Some(also) = &self.also {
            also.check_real(real, access)?;
        }
        if !ScriptScope::refused_by_real_name(real) && self.allows_real(real, access) {
            Ok(())
        } else {
            Err(format!("Script file access denied: {}", real.display()))
        }
    }

    /// May the place at the real path `real` be read (or written) through this gate alone?
    fn allows_real(&self, real: &Path, access: Access) -> bool {
        let scoped = match access {
            Access::Read => self.read.allows(real) || self.write.allows(real),
            Access::Write => self.write.allows(real),
        };
        // A read-only file is not written over, also where a rename could replace it.
        let read_only = matches!(access, Access::Write) && std::fs::metadata(real).is_ok_and(|m| m.is_file() && m.permissions().readonly());
        let held = matches!(access, Access::Write) && self.held.iter().any(|h| h == real);
        let linked = matches!(access, Access::Read) && self.linked.has(real) && !self.read.keeps_out(real);
        !read_only && !held && (scoped || self.documents.iter().any(|d| resolve(d).is_ok_and(|d| d == real)) || linked)
    }
}

thread_local! {
    /// The gate of the script command this thread runs ([`with_script_gate`]).
    static GATE: RefCell<Option<Arc<ScriptGate>>> = const { RefCell::new(None) };
}

/// Puts the gate it replaced back when dropped (also when `f` panics).
struct RestoreGate(Option<Arc<ScriptGate>>);

impl Drop for RestoreGate {
    fn drop(&mut self) {
        let previous = self.0.take();
        GATE.with(|g| *g.borrow_mut() = previous);
    }
}

fn with_gate<T>(gate: Option<Arc<ScriptGate>>, f: impl FnOnce() -> T) -> T {
    let _restore = RestoreGate(GATE.with(|g| g.replace(gate)));
    let _reads = changed_reads();
    f()
}

/// Runs `f`, a command a script runs, with `gate` in force on this thread: every path it reads or
/// writes must pass the gate as well as the automation roots, also when the run itself is
/// [`unconfined`] (one the person started). Reads of the app's own folders, inside an
/// [`unconfined`] the command enters, are not checked; writes there are, so a script's command
/// does not save into the app's libraries.
pub fn with_script_gate<T>(gate: ScriptGate, f: impl FnOnce() -> T) -> T {
    with_gate(Some(Arc::new(gate)), || with_gate_reads_exempt(false, f))
}

/// May `path` be read (or written) by the script command this thread runs? Always outside one,
/// and for a read inside an [`unconfined`] the command entered.
fn check_gate(path: &Path, access: Access) -> Result<(), String> {
    if matches!(access, Access::Read) && GATE_READS_EXEMPT.with(std::cell::Cell::get) {
        return Ok(());
    }
    GATE.with(|g| g.borrow().clone()).map_or(Ok(()), |g| g.check(path, access))
}

/// Whether this thread runs a command a script runs ([`with_script_gate`]).
pub fn in_script_command() -> bool {
    GATE.with(|g| g.borrow().is_some())
}

/// The roots in force on this thread, if any.
pub fn current() -> Option<Arc<AutomationRoots>> {
    match SCOPE.with(|s| s.borrow().clone()) {
        Some(Scope::Confined(r)) => Some(r),
        Some(Scope::Unconfined) => None,
        None => PROCESS.get().cloned(),
    }
}

/// May `path` be read here? Always, without roots in force and outside a script's command
/// ([`with_script_gate`]). Give a path as it is: the text of a name that is not valid Unicode names
/// another file, and no check takes what [`Path::to_string_lossy`] gives.
pub fn check_read(path: &(impl AsRef<Path> + ?Sized)) -> Result<(), String> {
    check_here(path.as_ref(), Access::Read)
}

/// May `path` be read (or written) with the roots and the script gate in force on this thread?
fn check_here(path: &Path, access: Access) -> Result<(), String> {
    current().map_or(Ok(()), |r| r.check(path, access))?;
    check_gate(path, access)
}

/// [`check_read`] for `real`, the real path of a file opened already, as the system names the open
/// file: it is compared as it is, and not looked up again.
#[cfg(any(unix, windows))]
pub fn check_read_real(real: &Path) -> Result<(), String> {
    current().map_or(Ok(()), |r| r.check_real(real, Access::Read))?;
    if GATE_READS_EXEMPT.with(std::cell::Cell::get) {
        return Ok(());
    }
    GATE.with(|g| g.borrow().clone()).map_or(Ok(()), |g| g.check_real(real, Access::Read))
}

/// What [`check_read_unnamed`] says about a file the system failed to name.
#[cfg(any(unix, windows))]
const UNNAMED_OPEN_FILE: &str = "the system did not give the real path of the open file";

/// [`check_read_real`] for a file opened already whose real path the system failed to give: it is
/// refused under read roots and under the running command's script gate (unless the gate exempts
/// the read), as it can't be compared, and passes where reads are not checked.
#[cfg(any(unix, windows))]
pub fn check_read_unnamed() -> Result<(), String> {
    if current().is_some() {
        return Err(format!("automation path rejected: {UNNAMED_OPEN_FILE}"));
    }
    if GATE_READS_EXEMPT.with(std::cell::Cell::get) || GATE.with(|g| g.borrow().is_none()) {
        return Ok(());
    }
    Err(format!("Script file access denied: {UNNAMED_OPEN_FILE}"))
}

/// Is `path`, under a read root, written as an absolute path of another platform: outside Windows, one
/// that starts with a drive (`C:`) or a `\`? [`check_read`] reads it as a name in the working folder.
pub fn written_elsewhere(path: &str) -> bool {
    let foreign = path.starts_with('\\') || matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    !cfg!(windows) && foreign && current().is_some()
}

/// May `path` be written here? Always, without roots in force and outside a script's command
/// ([`with_script_gate`]).
pub fn check_write(path: &(impl AsRef<Path> + ?Sized)) -> Result<(), String> {
    check_write_unrecorded(path)?;
    record_write(path.as_ref());
    Ok(())
}

/// Adds `path` to the paths recorded on this thread, when they are ([`start_recording_writes`]).
fn record_write(path: &Path) {
    WRITES.with(|w| {
        if let Some(paths) = w.borrow_mut().as_mut()
            && !paths.iter().any(|(p, _)| p == path)
        {
            paths.push((path.to_path_buf(), stamp(path)));
        }
    });
}

/// A check every write on this thread must pass as well, given the path as written or, at the
/// moment a checked write commits on Unix, the opened folder's real path with the file's name
/// ([`with_write_guard`]).
pub type WriteGuard = std::rc::Rc<dyn Fn(&Path) -> Result<(), String>>;

thread_local! {
    static WRITE_GUARD: RefCell<Option<WriteGuard>> = const { RefCell::new(None) };
}

/// Puts the write guard it replaced back when dropped (also when `f` panics).
struct RestoreWriteGuard(Option<WriteGuard>);

impl Drop for RestoreWriteGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        WRITE_GUARD.with(|g| *g.borrow_mut() = previous);
    }
}

/// Runs `f` with `guard` checked on every write it makes on this thread, again at the moment each
/// checked write commits, so a destination that is changed after an earlier check is checked as it
/// is then. A guard already in force is checked too, after `guard`, so a write must pass both.
pub fn with_write_guard<T>(guard: WriteGuard, f: impl FnOnce() -> T) -> T {
    let guard = match WRITE_GUARD.with(|g| g.borrow().clone()) {
        Some(outer) => std::rc::Rc::new(move |path: &Path| guard(path).and_then(|()| outer(path))) as WriteGuard,
        None => guard,
    };
    let _restore = RestoreWriteGuard(WRITE_GUARD.with(|g| g.replace(Some(guard))));
    f()
}

fn check_write_guard(path: &Path) -> Result<(), String> {
    WRITE_GUARD.with(|g| g.borrow().clone()).map_or(Ok(()), |g| g(path))
}

/// Given the path of each file the engine's file writers put in place on this thread
/// ([`with_write_record`]).
#[cfg(not(target_arch = "wasm32"))]
pub type WriteRecord = std::rc::Rc<dyn Fn(&Path)>;

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static WRITE_RECORD: RefCell<Option<WriteRecord>> = const { RefCell::new(None) };
}

/// Puts the write record it replaced back when dropped (also when `f` panics).
#[cfg(not(target_arch = "wasm32"))]
struct RestoreWriteRecord(Option<WriteRecord>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for RestoreWriteRecord {
    fn drop(&mut self) {
        let previous = self.0.take();
        WRITE_RECORD.with(|r| *r.borrow_mut() = previous);
    }
}

/// Runs `f` with `record` given the path of every file that the engine's file writers
/// (`write_file`, `write_new_file` and the writers built on them) put in place on this thread,
/// as each write completes. A write that fails, or a path that is only checked, is not given. A
/// record already in force is given each path too, after `record`.
#[cfg(not(target_arch = "wasm32"))]
pub fn with_write_record<T>(record: WriteRecord, f: impl FnOnce() -> T) -> T {
    let outer = WRITE_RECORD.with(|r| r.borrow().clone());
    let record: WriteRecord = match outer {
        Some(outer) => std::rc::Rc::new(move |path: &Path| {
            record(path);
            outer(path);
        }),
        None => record,
    };
    let _restore = RestoreWriteRecord(WRITE_RECORD.with(|r| r.replace(Some(record))));
    f()
}

/// Gives `path`, where a file writer has just put a file, to this thread's write record
/// ([`with_write_record`]). The contents noted for the file before ([`note_contents`]) are forgotten.
#[cfg(not(target_arch = "wasm32"))]
pub fn note_written(path: &Path) {
    forget_noted(path, true, true);
    let record = WRITE_RECORD.with(|r| r.borrow().clone());
    if let Some(record) = record {
        record(path);
    }
}

/// Forgets the contents noted ([`note_contents`]) for the file that a write to `path` was changing
/// when it failed. A link at `path` is followed.
#[cfg(not(target_arch = "wasm32"))]
pub fn forget_overwritten(path: &Path) {
    forget_noted(path, true, true);
}

/// Forgets the contents noted ([`note_contents`]) for the file at the real path `real`, also when
/// they were noted under another name (hard link) of that file. A link at `real` is not followed:
/// the notes of the file it leads to stay. For a change that no file writer made, such as a script's
/// copy, which is not given to the write record.
#[cfg(not(target_arch = "wasm32"))]
pub fn forget_contents(real: &Path) {
    forget_noted(real, false, true);
}

/// Forgets the contents noted at the real path `real`, or for every file in the folder there, after
/// a rename or removal, which leaves the bytes of the file as they were: a note of the same file
/// under another name (hard link) stays. `real` may be gone, and a link there is not followed.
#[cfg(not(target_arch = "wasm32"))]
pub fn forget_name(real: &Path) {
    forget_noted(real, false, false);
}

/// Forgets the contents noted for the file at `path`, or for every file in the folder there, and with
/// `every_name` those noted for the same file under another name. A link at `path` is followed when
/// `follow` is set.
#[cfg(not(target_arch = "wasm32"))]
fn forget_noted(path: &Path, follow: bool, every_name: bool) {
    WRITTEN_CONTENTS.with(|w| {
        let mut contents = w.borrow_mut();
        let Some(contents) = contents.as_mut().filter(|contents| !contents.is_empty()) else { return };
        let follow = follow || !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
        let given = crate::paths::plain(path.to_path_buf());
        let real = if follow { contents_key(path) } else { given.clone() };
        let file = if follow && every_name { source::file_id(path) } else { None };
        contents.retain(|noted, write| {
            let named = noted.starts_with(&given) || noted.starts_with(&real);
            !named && (file.is_none() || write.file != file)
        });
    });
}

/// The last noted write to a path.
#[cfg(not(target_arch = "wasm32"))]
struct NotedWrite {
    /// The SHA-256 digest of the bytes written.
    digest: [u8; 32],
    /// The file written ([`source::file_id`]).
    file: Option<source::FileId>,
}

/// The last noted write to each path ([`contents_key`]).
#[cfg(not(target_arch = "wasm32"))]
type WrittenContents = std::collections::HashMap<PathBuf, NotedWrite>;

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static WRITTEN_CONTENTS: RefCell<Option<WrittenContents>> = const { RefCell::new(None) };
}

/// Ends the noting of contents for [`with_written_contents`] on drop (also when `f` panics).
#[cfg(not(target_arch = "wasm32"))]
struct ForgetWrittenContents;

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ForgetWrittenContents {
    fn drop(&mut self) {
        WRITTEN_CONTENTS.with(|w| *w.borrow_mut() = None);
    }
}

/// Runs `f` with [`note_contents`] recording writes for [`wrote_contents`]. A call inside another
/// shares what the outer one keeps.
#[cfg(not(target_arch = "wasm32"))]
pub fn with_written_contents<T>(f: impl FnOnce() -> T) -> T {
    let nested = WRITTEN_CONTENTS.with(|w| w.borrow().is_some());
    if nested {
        return f();
    }
    WRITTEN_CONTENTS.with(|w| *w.borrow_mut() = Some(WrittenContents::new()));
    let _forget = ForgetWrittenContents;
    f()
}

/// The key a file's contents are kept under: its real path, or the path as given when the system
/// cannot tell that.
#[cfg(not(target_arch = "wasm32"))]
fn contents_key(path: &Path) -> PathBuf {
    crate::paths::real_path(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Records a completed write of `bytes` to `path` inside [`with_written_contents`]. Elsewhere it
/// does nothing.
#[cfg(not(target_arch = "wasm32"))]
pub fn note_contents(path: &str, bytes: &[u8]) {
    use sha2::Digest as _;

    WRITTEN_CONTENTS.with(|w| {
        if let Some(contents) = w.borrow_mut().as_mut() {
            let path = Path::new(path);
            let write = NotedWrite { digest: sha2::Sha256::digest(bytes).into(), file: source::file_id(path) };
            contents.insert(contents_key(path), write);
        }
    });
}

/// Whether the last noted write to `path` is of `bytes`, with no later change to that file by the
/// engine or a script, and the file there has the identity of the one written ([`source::file_id`]). A
/// file that another program put in its place is noticed only when that differs. This says nothing
/// about the file's current contents.
#[cfg(not(target_arch = "wasm32"))]
pub fn wrote_contents(path: &str, bytes: &[u8]) -> bool {
    use sha2::Digest as _;

    WRITTEN_CONTENTS.with(|w| {
        let contents = w.borrow();
        let path = Path::new(path);
        let Some(write) = contents.as_ref().and_then(|contents| contents.get(&contents_key(path))) else { return false };
        let digest: [u8; 32] = sha2::Sha256::digest(bytes).into();
        write.digest == digest && write.file == source::file_id(path)
    })
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static WRITING_AGAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Restores the previous flag on drop (also when `f` panics).
#[cfg(not(target_arch = "wasm32"))]
struct RestoreWritingAgain(bool);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for RestoreWritingAgain {
    fn drop(&mut self) {
        WRITING_AGAIN.with(|a| a.set(self.0));
    }
}

/// Runs `f` with the write-again flag set to `again`, restoring its previous value on exit.
#[cfg(not(target_arch = "wasm32"))]
pub fn writing_again<T>(again: bool, f: impl FnOnce() -> T) -> T {
    let _restore = RestoreWritingAgain(WRITING_AGAIN.with(|a| a.replace(again)));
    f()
}

/// Whether the current write is a repeat of a noted write of the same bytes.
#[cfg(not(target_arch = "wasm32"))]
pub fn is_writing_again() -> bool {
    WRITING_AGAIN.with(|a| a.get())
}

/// [`check_write`] without adding `path` to the files a script run reports as written, for a
/// check made before anything is written.
pub fn check_write_unrecorded(path: &(impl AsRef<Path> + ?Sized)) -> Result<(), String> {
    check_write_unguarded(path)?;
    check_write_guard(path.as_ref())
}

/// [`check_write_unrecorded`] without the write guard in force ([`with_write_guard`]), for finding
/// which names are taken. The write itself is still checked by the guard.
pub fn check_write_unguarded(path: &(impl AsRef<Path> + ?Sized)) -> Result<(), String> {
    check_here(path.as_ref(), Access::Write)?;
    check_name(path)
}

/// On Windows, an error when the system would write `path` somewhere else than its name says
/// ([`changed_by_windows`]). Every write is checked: [`check_write`] calls this, and a writer that does
/// not call that one calls this itself.
pub fn check_name(path: &(impl AsRef<Path> + ?Sized)) -> Result<(), String> {
    if !cfg!(windows) {
        return Ok(());
    }
    let path = path.as_ref();
    let absolute = std::path::absolute(path).ok();
    match changed_by_windows(&path.to_string_lossy(), absolute.as_deref().map(Path::to_string_lossy).as_deref()) {
        Some(why) => Err(format!("{}: {why}", path.display())),
        None => Ok(()),
    }
}

/// [`check_write_unrecorded`] for `real`, the path of a file in a folder whose links have been
/// followed already (the folder a checked write has opened): it is compared as it is, so the folder
/// is not looked up again by its path.
#[cfg(unix)]
pub fn check_write_real(real: &Path) -> Result<(), String> {
    current().map_or(Ok(()), |r| r.check_real(real, Access::Write))?;
    GATE.with(|g| g.borrow().clone()).map_or(Ok(()), |g| g.check_real(real, Access::Write))?;
    check_write_guard(real)
}

/// Whether a write here is checked: roots are in force, a script's command runs, or a write guard
/// is in force ([`with_write_guard`]).
#[cfg(not(target_arch = "wasm32"))]
pub fn writes_checked() -> bool {
    current().is_some() || in_script_command() || WRITE_GUARD.with(|g| g.borrow().is_some())
}

/// A file's modification time and length; `None` when there is no file at `path`.
type Stamp = Option<(Option<std::time::SystemTime>, u64)>;

fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).map(|m| (m.modified().ok(), m.len()))
}

thread_local! {
    /// The paths [`check_write`] allowed on this thread while they are being recorded, each with
    /// its file's stamp at that moment.
    static WRITES: std::cell::RefCell<Option<Vec<(PathBuf, Stamp)>>> = const { std::cell::RefCell::new(None) };
}

/// Starts recording the paths [`check_write`] allows on this thread.
pub fn start_recording_writes() {
    WRITES.with(|w| *w.borrow_mut() = Some(Vec::new()));
}

/// Ends recording → the recorded paths whose file exists now: after a command that `succeeded`,
/// all of them; after one that failed, those made or changed since they were allowed.
pub fn finish_recording_writes(succeeded: bool) -> Vec<PathBuf> {
    let recorded = WRITES.with(|w| w.borrow_mut().take()).unwrap_or_default();
    recorded.into_iter().filter(|(path, before)| stamp(path).is_some_and(|now| succeeded || Some(now) != *before)).map(|(path, _)| path).collect()
}

/// `path` made absolute with its links followed; for a path that doesn't exist (yet), its nearest
/// existing folder's links followed and the rest appended.
pub fn resolve(path: &(impl AsRef<Path> + ?Sized)) -> Result<PathBuf, String> {
    resolve_path(path.as_ref())
}

/// [`resolve`] for a [`Path`].
fn resolve_path(given: &Path) -> Result<PathBuf, String> {
    if given.as_os_str().is_empty() {
        return Err("automation path rejected: path is empty".into());
    }
    let path = given.display();
    // Checked as given: making `…\NUL` absolute gives the device path `\\.\NUL` on Windows.
    if cfg!(windows)
        && let Some(why) = windows_name_refusal(&given.to_string_lossy())
    {
        return Err(format!("automation path rejected: {why}: {path}"));
    }
    let absolute = std::path::absolute(given).map_err(|e| format!("automation path rejected: cannot resolve {path}: {e}"))?;
    note_lookup(&absolute);
    // The names below the nearest existing folder, last first.
    let mut missing: Vec<OsString> = vec![];
    let mut at = absolute.as_path();
    loop {
        match std::fs::canonicalize(at) {
            Ok(mut found) => {
                found.extend(missing.iter().rev());
                return Ok(found);
            }
            Err(e) => match std::fs::symlink_metadata(at) {
                Ok(m) if m.file_type().is_symlink() => return Err(format!("automation path rejected: a link that leads nowhere: {path}")),
                // There, yet its real path can't be had (no permission): nothing to compare.
                Ok(_) => return Err(format!("automation path rejected: cannot resolve {path}: {e}")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("automation path rejected: cannot resolve {path}: {e}")),
            },
        }
        let parent = at.parent();
        match (at.components().next_back(), parent) {
            (Some(Component::Normal(name)), Some(parent)) => {
                missing.push(name.to_os_string());
                at = parent;
            }
            (Some(Component::ParentDir), _) => {
                return Err(format!("automation path rejected: parent traversal below a folder that doesn't exist: {path}"));
            }
            // Down to the root (or drive) and it doesn't exist either.
            _ => {
                let e = std::io::Error::from(std::io::ErrorKind::NotFound);
                return Err(format!("automation path rejected: cannot resolve {path}: {e}"));
            }
        }
    }
}

/// Is `path` (resolved) `root` or inside it, component by component (without regard to case in a
/// Windows drive or share prefix only: resolved folder names have their real case, and a folder that differs
/// in case alone may be another, on a case-sensitive Windows folder)?
fn inside(path: &Path, root: &Path) -> bool {
    let mut path = path.components();
    root.components().all(|r| path.next().is_some_and(|p| same_component(p, r)))
}

/// Is `path` `root` or inside it, both with their links followed, compared as [`AutomationRoots`]
/// compares them?
pub fn path_inside(path: &Path, root: &Path) -> bool {
    inside(path, root)
}

/// Are `a` and `b`, both with their links followed, one folder? Their paths are the same, or both
/// exist with one identity: the device and inode on Unix, the volume and file index on Windows.
#[cfg(not(target_arch = "wasm32"))]
pub fn same_folder(a: &Path, b: &Path) -> bool {
    if same_path(a, b) {
        return true;
    }
    note_lookup(a);
    note_lookup(b);
    same_identity(a, b)
}

/// Are `a` and `b`, both with their links followed, one path? Neither is looked up.
#[cfg(not(target_arch = "wasm32"))]
pub fn same_path(a: &Path, b: &Path) -> bool {
    inside(a, b) && inside(b, a)
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// The paths [`resolve`], [`same_folder`] and [`AutomationRoots::locate_saved`] asked the file
    /// system about on this thread.
    static LOOKUPS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// Notes for the tests that the file system is asked about `path`.
fn note_lookup(path: &Path) {
    #[cfg(any(test, feature = "test-access"))]
    LOOKUPS.with(|l| l.borrow_mut().push(path.to_path_buf()));
    #[cfg(not(any(test, feature = "test-access")))]
    let _ = path;
}

/// The paths looked up on this thread since this was last called.
#[cfg(any(test, feature = "test-access"))]
pub fn take_lookups() -> Vec<PathBuf> {
    LOOKUPS.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

#[cfg(unix)]
fn same_identity(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let identity = |path: &Path| std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
    identity(a).is_some_and(|a| identity(b) == Some(a))
}

#[cfg(windows)]
fn same_identity(a: &Path, b: &Path) -> bool {
    ::same_file::is_same_file(a, b).unwrap_or(false)
}

#[cfg(all(not(target_arch = "wasm32"), not(unix), not(windows)))]
fn same_identity(_: &Path, _: &Path) -> bool {
    false
}

fn same_component(a: Component, b: Component) -> bool {
    if a == b {
        return true;
    }
    if !cfg!(windows) || !matches!((a, b), (Component::Prefix(_), Component::Prefix(_))) {
        return false;
    }
    match (a.as_os_str().to_str(), b.as_os_str().to_str()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => false,
    }
}

/// A Windows device name (`CON`, `NUL`, `COM1`, `COM¹`… also with an extension), which names no file.
pub fn is_device_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component).trim_end_matches(' ').to_ascii_uppercase();
    let numbered =
        |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}

/// Where a Windows path leads when it is not a file or folder on one of this computer's drives.
#[derive(Debug, PartialEq)]
enum Elsewhere {
    /// Another computer: `server\share`, in small letters (`\\server\share\…`, `\\?\UNC\…`).
    Share(String),
    /// A device, or a name that the system gives to one (`\\.\pipe\…`, `\\?\GLOBALROOT\…`, `\??\…`).
    Device,
}

/// Where the Windows path `path` leads when it is not on one of this computer's drives. (Judged by name
/// alone, so it can be tested on any platform; the callers apply it on Windows only.)
fn elsewhere(path: &str) -> Option<Elsewhere> {
    let p = path.replace('/', "\\").to_lowercase();
    if p.starts_with(r"\??\") {
        return Some(Elsewhere::Device);
    }
    let share = |rest: &str| {
        let mut names = rest.split('\\').filter(|name| !name.is_empty());
        Elsewhere::Share(format!("{}\\{}", names.next().unwrap_or_default(), names.next().unwrap_or_default()))
    };
    let rest = p.strip_prefix(r"\\")?;
    let Some(named) = rest.strip_prefix(r"?\").or_else(|| rest.strip_prefix(r".\")) else { return Some(share(rest)) };
    // The exact extended prefix preserves trailing dots and spaces.
    let parent = if let Some(extended) = path.strip_prefix(r"\\?\") {
        extended.split('\\').any(|name| name == "..")
    } else {
        named.split('\\').any(|name| name.starts_with("..") && name.trim_end_matches(['.', ' ']).is_empty())
    };
    if parent {
        return Some(Elsewhere::Device);
    }
    if let Some(rest) = named.strip_prefix(r"unc\") {
        return Some(share(rest));
    }
    let on_drive = matches!(named.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic());
    // A volume's own name, for one without a drive letter.
    let on_volume = named.strip_prefix("volume{").is_some_and(|rest| rest.contains(r"}\"));
    (!on_drive && !on_volume).then_some(Elsewhere::Device)
}

/// May the file system be asked about the Windows path `path` to compare it with `roots`? Not about a
/// device, nor about another computer's share that holds none of the roots.
fn may_look_up(path: &str, roots: &RootSet) -> bool {
    match elsewhere(path) {
        None => true,
        Some(Elsewhere::Device) => false,
        Some(Elsewhere::Share(share)) => roots.shares.contains(&share),
    }
}

/// Why Windows would not take `path` as an ordinary file name, for the first of its components
/// that is a device name, or holds a `:` (a drive letter's own colon belongs to the prefix, not to
/// a name, so only a stream such as `x.svg:evil` has one). (Judged by name alone, so it can be
/// tested on any platform; `resolve` applies it on Windows only.)
fn windows_name_refusal(path: &str) -> Option<&'static str> {
    Path::new(path).components().find_map(|c| match c {
        Component::Normal(n) if is_device_name(&n.to_string_lossy()) => Some("reserved device names are not allowed"),
        Component::Normal(n) if n.to_string_lossy().contains(':') => Some("alternate data streams are not allowed"),
        _ => None,
    })
}

/// Why Windows would not write a file at `path` under that name
/// (<https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file>): a `:` starts the name of
/// a stream of the file before it, a dot or a space at the end is dropped, and a device name leads to
/// the device. A folder's name loses a single dot at its end; spaces and several dots stay
/// (<https://learn.microsoft.com/en-us/dotnet/standard/io/file-path-formats#trim-characters>).
/// `absolute` is the full path the system gives for `path`: which names lead to a device
/// depends on the version of Windows, and such a path begins with `\\.\`. A path that begins with
/// `\\?\` names a file exactly, so only its `:` counts. With `/` in that prefix the names change as in
/// other paths. (Judged by name alone, so it can be tested on any platform; [`check_name`] applies it
/// on Windows only.)
fn changed_by_windows(path: &str, absolute: Option<&str>) -> Option<&'static str> {
    let exact = path.starts_with(r"\\?\");
    let path = path.replace('/', "\\");
    if !exact && [Some(path.as_str()), absolute].into_iter().flatten().any(|p| p.starts_with(r"\\.\")) {
        return Some("Windows reserves this name for a device");
    }
    let prefixed = path.strip_prefix(r"\\?\");
    let named = prefixed.unwrap_or(&path);
    let named = if matches!(named.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()) { named.get(2..).unwrap_or_default() } else { named };
    if named.contains(':') {
        return Some("a file name cannot contain a colon (:) on Windows");
    }
    if exact {
        return None;
    }
    // `\\server\share`: these two names are taken as they are.
    let before_names = if prefixed.is_none() && named.starts_with(r"\\") { 4 } else { 0 };
    let names: Vec<&str> = named.split('\\').skip(before_names).collect();
    let (last, folders) = names.split_last()?;
    if folders.iter().any(|name| name.ends_with('.') && !name.ends_with("..") && *name != ".") {
        return Some("a folder name cannot end with a dot on Windows");
    }
    (last.ends_with(['.', ' ']) && !matches!(*last, "." | "..")).then_some("a file name cannot end with a dot or a space on Windows")
}

/// The folders a running script's own files are read from: the files its `#include` lines name and
/// the files it passes to `$.evalFile` (`Scope::Script`'s reads). VectorCraft's own rules: a script
/// run from a file may read inside that file's folder and the folders below it, and a script given as
/// text may read none. A path is refused when it has a `..` component, a Windows device name or
/// stream, or names a computer on the network, or when it leads (through its links, junctions
/// included) out of every granted folder. The automation roots ([`check_read`]) apply as well.
///
/// The file opened is the path with its links followed, and after reading, the path is followed
/// again and must still lead to the same place: a process that changes the folders twice in between
/// can still win that race.
///
/// A scope can also be given more folders ([`ScriptScope::add`]) and single files
/// ([`ScriptScope::add_file`]), and folders it keeps out even inside a granted folder
/// ([`ScriptScope::fence`]), each but the places inside it that stay open. A granted file grants its
/// own path only, also when a folder later takes its place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptScope {
    /// The granted folders, made absolute with their links followed.
    roots: Vec<PathBuf>,
    /// The granted files, made absolute with their links followed.
    files: Vec<PathBuf>,
    /// The folders kept out, with their links followed.
    fenced: Vec<PathBuf>,
    /// The places inside a fenced folder that are not kept out.
    open: Vec<PathBuf>,
}

/// Why a script's file was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptRead {
    /// There is no such file.
    Missing,
    /// The scope does not let the script read it.
    Refused,
    /// The file has more than the bytes asked for.
    TooLarge,
    /// The file system gave this error.
    Failed(String),
}

impl ScriptScope {
    /// The scope of a script run from a file in folder `dir`: that folder.
    pub fn of_folder(dir: &Path) -> Self {
        Self { roots: std::fs::canonicalize(dir).ok().into_iter().collect(), ..Self::default() }
    }

    /// Grants the folder `real`, a path with its links followed, with everything inside it.
    pub fn add(&mut self, real: PathBuf) {
        if !self.roots.contains(&real) {
            self.roots.push(real);
        }
    }

    /// Grants the file `real`, a path with its links followed: that path and nothing below it.
    pub fn add_file(&mut self, real: PathBuf) {
        if !self.files.contains(&real) {
            self.files.push(real);
        }
    }

    /// Takes back the grant of the folder (`folder`) or file `real` that [`ScriptScope::add`] or
    /// [`ScriptScope::add_file`] gave.
    pub fn remove(&mut self, real: &Path, folder: bool) {
        if folder { self.roots.retain(|r| r != real) } else { self.files.retain(|r| r != real) }
    }

    /// Is nothing granted?
    fn is_empty(&self) -> bool {
        self.roots.is_empty() && self.files.is_empty()
    }

    /// Keeps the folder `real` (links followed) and everything in it out, but for `open` and the
    /// places inside it.
    pub fn fence(&mut self, real: PathBuf, open: &[PathBuf]) {
        self.fenced.push(real);
        self.open.extend(open.iter().cloned());
    }

    /// Leaves the place `real` (links followed) and everything in it open inside a fenced folder.
    pub fn fence_open(&mut self, real: PathBuf) {
        self.open.push(real);
    }

    /// The granted folders, with their links followed.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Is the real path `real` a granted file or inside a granted folder, and not kept out? A place
    /// left open counts only inside the fenced folder: one that holds the fenced folder opens none of it.
    pub fn allows(&self, real: &Path) -> bool {
        (self.files.iter().any(|f| inside(real, f) && real.components().count() == f.components().count())
            || self.roots.iter().any(|r| inside(real, r)))
            && !self.keeps_out(real)
    }

    /// Is the real path `real` in a folder kept out ([`ScriptScope::fence`]), and not in a place
    /// left open there?
    fn keeps_out(&self, real: &Path) -> bool {
        self.fenced.iter().any(|f| inside(real, f) && !self.open.iter().any(|o| inside(o, f) && inside(real, o)))
    }

    /// The scope of a script run from a file in the folder whose real path, with its links already
    /// followed, is `real`: that folder, which is not looked up again.
    pub fn of_real_folder(real: PathBuf) -> Self {
        Self { roots: vec![real], ..Self::default() }
    }

    /// Is `path` refused by its name alone: a `..` component, a NUL, a Windows device name or
    /// stream, a device path or a computer on the network?
    pub fn refused_by_name(path: &Path) -> bool {
        let text = path.to_string_lossy();
        text.contains('\0')
            || path.components().any(|c| c == Component::ParentDir)
            || (cfg!(windows) && (windows_name_refusal(&text).is_some() || elsewhere(&text).is_some()))
    }

    /// [`ScriptScope::refused_by_name`] for `real`, the real path the system gives a file or folder:
    /// a `..` component, a NUL, or a Windows device name or stream. A real path on the network
    /// (`\\?\UNC\…`, also for a mapped drive) is not refused by its name, as the real path
    /// [`ScriptGate::check`] compares after following a path's links is not.
    #[cfg(any(unix, windows))]
    fn refused_by_real_name(real: &Path) -> bool {
        let text = real.to_string_lossy();
        text.contains('\0') || real.components().any(|c| c == Component::ParentDir) || (cfg!(windows) && windows_name_refusal(&text).is_some())
    }

    /// The real path of the file at `path` and its first `max` bytes, at most.
    pub fn read(&self, path: &Path, max: usize) -> Result<(PathBuf, Vec<u8>), ScriptRead> {
        match self.read_unless(path, max, |_| false)? {
            (real, Some(bytes)) => Ok((real, bytes)),
            (_, None) => Err(ScriptRead::Failed("the file was not read".to_string())),
        }
    }

    /// [`ScriptScope::read`], except that a file whose real path `known` accepts is not opened:
    /// → its real path and no bytes.
    pub fn read_unless(&self, path: &Path, max: usize, known: impl Fn(&Path) -> bool) -> Result<(PathBuf, Option<Vec<u8>>), ScriptRead> {
        use std::io::Read;
        if self.is_empty() || Self::refused_by_name(path) || check_read(path).is_err() {
            return Err(ScriptRead::Refused);
        }
        let real = match std::fs::canonicalize(path) {
            Ok(real) => real,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // A link whose target is missing is there all the same: it is not followed.
                return Err(if std::fs::symlink_metadata(path).is_ok() { ScriptRead::Refused } else { ScriptRead::Missing });
            }
            Err(e) => return Err(ScriptRead::Failed(e.to_string())),
        };
        if !self.allows(&real) {
            return Err(ScriptRead::Refused);
        }
        if known(&real) {
            return Ok((real, None));
        }
        let file = std::fs::File::open(&real).map_err(|e| ScriptRead::Failed(e.to_string()))?;
        let meta = file.metadata().map_err(|e| ScriptRead::Failed(e.to_string()))?;
        if !meta.is_file() {
            return Err(ScriptRead::Missing);
        }
        if meta.len() > max as u64 {
            return Err(ScriptRead::TooLarge);
        }
        let mut bytes = Vec::new();
        // One byte more than asked for shows a file that grew while it was read.
        file.take(max as u64 + 1).read_to_end(&mut bytes).map_err(|e| ScriptRead::Failed(e.to_string()))?;
        if bytes.len() > max {
            return Err(ScriptRead::TooLarge);
        }
        if std::fs::canonicalize(path).ok().as_ref() != Some(&real) {
            return Err(ScriptRead::Refused);
        }
        Ok((real, Some(bytes)))
    }

    /// The first granted folder, as people read it (`None` for a script given as text).
    pub fn folder(&self) -> Option<PathBuf> {
        self.roots.first().map(|r| crate::paths::plain(r.clone()))
    }

    /// Does the absolute path `path` name a granted file, a granted folder or a place inside one,
    /// by its names alone, without regard to case? A path that does not is refused before the file
    /// system is asked anything about it.
    fn names_inside(&self, path: &Path) -> bool {
        let lower = |c: Component| c.as_os_str().to_string_lossy().to_lowercase();
        let names_under = |r: &PathBuf| {
            let root = crate::paths::plain(r.clone());
            let mut names = path.components();
            root.components().all(|c| names.next().is_some_and(|n| lower(n) == lower(c)))
        };
        path.is_absolute() && (self.roots.iter().any(names_under) || self.files.iter().any(names_under))
    }

    /// The real path of the file or folder at `path`, which must be absolute: refused as
    /// [`ScriptScope::read`] refuses a path, and also when its names alone place it outside every
    /// granted folder, in which case the file system is not asked about it.
    pub fn locate(&self, path: &Path) -> Result<PathBuf, ScriptRead> {
        if self.is_empty() || Self::refused_by_name(path) || !self.names_inside(path) {
            return Err(ScriptRead::Refused);
        }
        probed();
        if check_read(path).is_err() {
            return Err(ScriptRead::Refused);
        }
        let real = match std::fs::canonicalize(path) {
            Ok(real) => real,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(path).is_ok() || !self.missing_inside(path) {
                    return Err(ScriptRead::Refused);
                }
                return Err(ScriptRead::Missing);
            }
            Err(e) => return Err(ScriptRead::Failed(e.to_string())),
        };
        if !self.allows(&real) {
            return Err(ScriptRead::Refused);
        }
        Ok(real)
    }

    /// The real path that writing to `path` writes: `path` with its links followed (the last
    /// name's too only when `follow`), and for a path that does not exist yet, its nearest existing
    /// folder's links followed and the rest appended. Refused as [`ScriptScope::locate`] refuses a
    /// path, also when a link on the way leads nowhere, and when the automation write roots in force
    /// ([`check_write`]) do not take it.
    pub fn target(&self, path: &Path, follow: bool) -> Result<PathBuf, ScriptRead> {
        if self.is_empty() || Self::refused_by_name(path) || !self.names_inside(path) {
            return Err(ScriptRead::Refused);
        }
        probed();
        if check_write(path).is_err() {
            return Err(ScriptRead::Refused);
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(ScriptRead::Refused) };
        let real = match std::fs::symlink_metadata(path) {
            Ok(_) if follow => std::fs::canonicalize(path).map_err(|_| ScriptRead::Refused)?,
            Ok(m) => {
                // Where case does not matter, the name given can differ in case from the name the
                // file system keeps, so a file or folder that is not a link is checked under the
                // kept name too.
                if !m.file_type().is_symlink() && !std::fs::canonicalize(path).is_ok_and(|kept| self.allows(&kept)) {
                    return Err(ScriptRead::Refused);
                }
                std::fs::canonicalize(parent).map_err(|_| ScriptRead::Refused)?.join(name)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut missing = vec![name.to_os_string()];
                let mut at = parent;
                loop {
                    match std::fs::symlink_metadata(at) {
                        Ok(_) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            missing.push(at.file_name().ok_or(ScriptRead::Refused)?.to_os_string());
                            at = at.parent().ok_or(ScriptRead::Refused)?;
                        }
                        Err(e) => return Err(ScriptRead::Failed(e.to_string())),
                    }
                }
                let mut real = std::fs::canonicalize(at).map_err(|_| ScriptRead::Refused)?;
                real.extend(missing.iter().rev());
                real
            }
            Err(e) => return Err(ScriptRead::Failed(e.to_string())),
        };
        // The automation write roots take the place written as well as the path named.
        if !self.allows(&real) || check_write(&crate::paths::plain(real.clone())).is_err() {
            return Err(ScriptRead::Refused);
        }
        Ok(real)
    }

    /// Is the missing `path` inside a granted place: with the links of the nearest folder above it
    /// that exists followed, and the rest of its names appended, is it granted? On a file system
    /// where case matters, `MAIN/x` beside the granted `main` is outside, whether `MAIN` exists or
    /// not. A link above it that leads to nothing is outside too, so a script cannot tell whether
    /// the folder a link leads to exists.
    fn missing_inside(&self, path: &Path) -> bool {
        let Some(found) = path.ancestors().skip(1).find(|a| std::fs::symlink_metadata(a).is_ok()) else { return false };
        let (Ok(real), Ok(rest)) = (std::fs::canonicalize(found), path.strip_prefix(found)) else { return false };
        self.allows(&real.join(rest))
    }

    /// What the file or folder at `path` is, located as [`ScriptScope::locate`] locates it. Whether
    /// it is hidden is a link's own, and the rest is what the link leads to.
    pub fn stat(&self, path: &Path) -> Result<ScriptEntry, ScriptRead> {
        let real = self.locate(path)?;
        let meta = std::fs::metadata(&real).map_err(|e| ScriptRead::Failed(e.to_string()))?;
        let own = std::fs::symlink_metadata(path).ok().filter(|m| m.file_type().is_symlink());
        let link = own.is_some();
        #[cfg(windows)]
        let hidden = std::os::windows::fs::MetadataExt::file_attributes(own.as_ref().unwrap_or(&meta)) & 2 != 0;
        #[cfg(not(windows))]
        let hidden = if link { path.file_name() } else { real.file_name() }.is_some_and(|n| n.to_string_lossy().starts_with('.'));
        Ok(ScriptEntry {
            dir: meta.is_dir(),
            file: meta.is_file(),
            len: meta.len(),
            created: meta.created().ok(),
            modified: meta.modified().ok(),
            hidden,
            readonly: meta.permissions().readonly(),
            link,
        })
    }

    /// The names in the folder at `path` that `keep` keeps, with whether each is a folder, in the
    /// order of their names. A name whose links lead out of every granted folder, or out of the
    /// automation read roots in force, is left out. More
    /// than `max` names kept, or more than [`MAX_LISTED`] names looked at, is
    /// [`ScriptRead::TooLarge`].
    pub fn list(&self, path: &Path, max: usize, keep: impl Fn(&str) -> bool) -> Result<Vec<(String, bool)>, ScriptRead> {
        let real = self.locate(path)?;
        let entries = std::fs::read_dir(&real).map_err(|e| ScriptRead::Failed(e.to_string()))?;
        let mut out = Vec::new();
        for (n, entry) in entries.enumerate() {
            if n >= MAX_LISTED {
                return Err(ScriptRead::TooLarge);
            }
            let Ok(entry) = entry else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if !keep(&name) {
                continue;
            }
            let Ok(target) = std::fs::canonicalize(entry.path()) else { continue };
            if !self.allows(&target) || check_read(&entry.path()).is_err() {
                continue;
            }
            if out.len() >= max {
                return Err(ScriptRead::TooLarge);
            }
            out.push((name, target.is_dir()));
        }
        out.sort();
        Ok(out)
    }
}

/// The most names [`ScriptScope::list`] looks at in one folder.
pub const MAX_LISTED: usize = 65_536;

/// A file or folder as [`ScriptScope::stat`] gives it.
#[derive(Clone, Debug)]
pub struct ScriptEntry {
    pub dir: bool,
    /// A regular file.
    pub file: bool,
    pub len: u64,
    pub created: Option<std::time::SystemTime>,
    pub modified: Option<std::time::SystemTime>,
    pub hidden: bool,
    pub readonly: bool,
    /// The path itself is a symbolic link.
    pub link: bool,
}

thread_local! {
    /// How many paths [`ScriptScope::locate`] has asked the file system about on this thread.
    static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn probed() {
    PROBES.with(|p| p.set(p.get().saturating_add(1)));
}

/// How many paths [`ScriptScope::locate`] has asked the file system about on this thread.
#[cfg(any(test, feature = "test-access"))]
pub fn script_probes() -> usize {
    PROBES.with(std::cell::Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("../../engine/src/tests/support/file_access/tests.rs");

    /// A file the caller already has is not opened: its size is not checked and no byte is read.
    #[test]
    fn a_known_script_file_is_not_read_again() {
        let (base, _) = folders("known");
        std::fs::write(base.join("in/big.js"), "x".repeat(64)).unwrap();
        let scope = ScriptScope::of_folder(&base.join("in"));
        let path = base.join("in/big.js");
        assert_eq!(scope.read(&path, 16).map(|(_, b)| b.len()), Err(ScriptRead::TooLarge));
        let real = std::fs::canonicalize(&path).unwrap();
        assert_eq!(scope.read_unless(&path, 16, |r| r == real), Ok((real.clone(), None)));
        assert_eq!(scope.read_unless(&path, 64, |_| false).map(|(_, b)| b.map(|b| b.len())), Ok(Some(64)));
        assert_eq!(scope.read_unless(&base.join("outside/secret.svg"), 64, |_| true), Err(ScriptRead::Refused));
        let _ = std::fs::remove_dir_all(base);
    }

    /// What was chosen for a caller by the files it may read is chosen again wherever that changes:
    /// the document model's number for the access is another in each, and as before after it. It is
    /// the same wherever every file may be read, as in one frame of the app after another.
    #[test]
    fn a_change_of_scope_or_gate_is_another_read_access() {
        use vectorcraft_doc::placed_document::read_access;
        let (base, roots) = folders("read-access");
        let outside = read_access();
        let confined = confine(Some(&roots), read_access);
        assert_ne!(confined, outside);
        assert_ne!(confine(Some(&roots), read_access), confined, "entered again");
        assert_eq!(confine(None, read_access), outside, "nothing changes");
        let every_file = unconfined(read_access);
        assert_eq!(unconfined(read_access), every_file, "every file, as before");
        confine(Some(&roots), || {
            let here = read_access();
            assert_ne!(here, every_file);
            assert_ne!(with_gate(None, read_access), here);
            assert_ne!(app_folder_read(read_access), every_file, "the roots still apply");
            assert_eq!(unconfined(read_access), every_file);
            assert_eq!(read_access(), here, "back in the roots");
        });
        let gate = ScriptGate {
            read: ScriptScope::of_folder(&base.join("in")),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        with_script_gate(gate, || {
            assert_ne!(read_access(), every_file, "a script's command");
            assert_eq!(unconfined(read_access), every_file, "reads exempt from its gate");
        });
        assert_eq!(read_access(), outside);
        let _ = std::fs::remove_dir_all(base);
    }

    /// Roots for any file grant every path while their setting is on and none once it is off, also to a scope captured
    /// before. They count as roots in force, and folders they are narrowed by keep their limit and depend on the setting.
    #[test]
    fn roots_for_any_file_grant_it_only_while_the_setting_is_on() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (base, folders) = folders("any-file");
        let on = Arc::new(AtomicBool::new(true));
        let setting = Arc::clone(&on);
        let any = AutomationRoots::any_file(move || setting.load(Ordering::SeqCst));
        let secret = s(base.join("outside/secret.svg"));
        let new = s(base.join("outside/new.svg"));
        let both = any.intersect(&folders);
        assert!(any.is_any_file());
        assert!(!folders.is_any_file());
        assert!(!both.is_any_file());
        #[cfg(windows)]
        assert!(any.check("CON", Access::Read).is_err_and(|e| e.contains("reserved device names")));
        let captured = confine(Some(&any), || {
            assert_eq!((check_read(&secret), check_write(&new)), (Ok(()), Ok(())));
            assert!(current().is_some_and(|roots| roots.grants_any_file()));
            ScopeHandle::capture()
        });
        assert_eq!((any.contains(&folders), folders.contains(&any)), (true, false));
        assert!(!both.grants_any_file());
        assert_eq!(both.check(&s(base.join("in/a.svg")), Access::Read), Ok(()));
        assert!(both.check(&secret, Access::Read).is_err());
        on.store(false, Ordering::SeqCst);
        let refused = || Err(ANY_FILE_TURNED_OFF.to_string());
        assert_eq!(captured.run(|| (check_read(&secret), check_write(&new))), (refused(), refused()));
        assert_eq!(both.check(&s(base.join("in/a.svg")), Access::Read), refused());
        assert!(any.is_any_file());
        assert_eq!((any.grants_any_file(), any.contains(&folders), folders.contains(&any)), (false, false, true));
        // Neither grants anything, so each contains the other. One kind of folder is not contained in none.
        let none = AutomationRoots::none();
        assert_eq!((any.contains(&none), none.contains(&any), any.same_reads(&none), none.same_reads(&any)), (true, true, true, true));
        assert_eq!((none.contains(&folders), none.same_reads(&folders), any.same_reads(&folders)), (false, false, false));
        on.store(true, Ordering::SeqCst);
        assert_eq!((any.contains(&none), none.contains(&any), any.same_reads(&none)), (true, false, false));
        on.store(false, Ordering::SeqCst);
        assert_eq!(any.locate_saved(Path::new(&secret), Access::Read), None);
        let _ = std::fs::remove_dir_all(base);
    }

    /// For the document model, a caller that may read any file while a setting is on is another caller while it is off,
    /// also where folders limit it as well. Once the setting is on again, it is the same caller as before. A caller that
    /// may read no file is never one of these, also not while the setting is off.
    #[test]
    fn a_caller_is_another_one_while_its_setting_is_off() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use vectorcraft_doc::placed_document::ReadScope;
        let (base, folders) = folders("caller-setting");
        let on = Arc::new(AtomicBool::new(true));
        let setting = Arc::clone(&on);
        let any = AutomationRoots::any_file(move || setting.load(Ordering::SeqCst));
        // The roots of the caller, and whether the setting decides what it may read.
        for (roots, depends) in [(Arc::clone(&any), true), (any.intersect(&folders), true), (folders, false)] {
            confine(Some(&roots), || {
                let first = CallerScope::capture();
                assert_eq!((first.could_read(), first.same_here()), (true, true));
                on.store(false, Ordering::SeqCst);
                let second = CallerScope::capture();
                assert_eq!((second.could_read(), second.same_here(), first.same_here()), (!depends, true, !depends));
                let none = AutomationRoots::none();
                assert_eq!(confine(Some(&none), || (first.same_here(), second.same_here())), (false, false));
                on.store(true, Ordering::SeqCst);
                assert_eq!((first.same_here(), second.same_here()), (true, !depends));
            });
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// The roots both grant: the deeper of two nested roots, nothing for roots apart, and a kind
    /// only one grants is not granted.
    #[test]
    fn intersected_roots_grant_what_both_grant() {
        let (base, roots) = folders("intersect");
        let narrow = AutomationRoots::new(&[&base.join("in/sub"), &base.join("in2")], &[]).unwrap().unwrap();
        let both = roots.intersect(&narrow);
        assert_eq!(both.check(&s(base.join("in/sub/x.svg")), Access::Read), Ok(()));
        assert!(both.check(&s(base.join("in/a.svg")), Access::Read).is_err(), "only the narrow root grants it");
        assert!(both.check(&s(base.join("in2")), Access::Read).is_err(), "only the narrow roots grant it");
        assert!(both.check(&s(base.join("out/x.svg")), Access::Write).is_err(), "only the first grants writes");
        assert_eq!(both.describe(), narrow.intersect(&roots).describe(), "either order");
        let unconfined = ScopeHandle(Some(Scope::Unconfined), None, false);
        let within = |saved: ScopeHandle, here: Option<&Arc<AutomationRoots>>| {
            confine(here, || saved.within_current()).run(|| current().map(|r| r.describe()))
        };
        assert_eq!(within(unconfined.clone(), Some(&narrow)), Some(narrow.describe()), "a confined caller keeps its roots");
        assert_eq!(within(ScopeHandle(Some(Scope::Confined(roots.clone())), None, false), None), Some(roots.describe()), "the saved roots stay");
        assert_eq!(within(ScopeHandle(Some(Scope::Confined(roots.clone())), None, false), Some(&narrow)), Some(both.describe()));
        assert!(unconfined.run(|| current().is_none()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A scope narrowed to the calling thread keeps the script gate of both: a script command that
    /// carries on work saved without a gate reads only what its gate allows, and with a gate saved
    /// too, only what both allow; reads are exempt only where both scopes exempt them.
    #[test]
    fn a_narrowed_scope_keeps_the_script_gates_of_both() {
        let (base, _) = folders("narrowed-gate");
        let gate = |dir: &str| ScriptGate {
            read: ScriptScope::of_folder(&base.join(dir)),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let (inside, other) = (s(base.join("in/a.svg")), s(base.join("outside/secret.svg")));
        let reads = |saved: ScopeHandle, gate_here: Option<ScriptGate>| {
            let narrowed = match gate_here {
                Some(g) => with_script_gate(g, || saved.within_current()),
                None => saved.within_current(),
            };
            narrowed.run(|| (check_read(&inside).is_ok(), check_read(&other).is_ok()))
        };
        let plain = ScopeHandle(None, None, false);
        assert_eq!(reads(plain.clone(), Some(gate("in"))), (true, false), "the confirming command's gate");
        assert_eq!(reads(ScopeHandle(None, Some(Arc::new(gate("in"))), false), None), (true, false), "the saved gate");
        assert_eq!(reads(ScopeHandle(None, Some(Arc::new(gate("in"))), false), Some(gate("outside"))), (false, false), "both gates");
        assert_eq!(reads(ScopeHandle(None, None, true), Some(gate("in"))), (true, false), "exempt only where both are");
        assert_eq!(reads(plain, None), (true, true));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A scope narrowed again and again keeps every gate it was narrowed by: a gate an earlier
    /// narrowing joined to the chain still refuses what it refused before.
    #[test]
    fn a_scope_narrowed_several_times_keeps_every_gate() {
        let (base, _) = folders("narrowed-thrice");
        let gate = |dir: &Path| ScriptGate {
            read: ScriptScope::of_folder(dir),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let (inside, other) = (s(base.join("in/a.svg")), s(base.join("outside/secret.svg")));
        let narrow = |saved: ScopeHandle, g: ScriptGate| with_script_gate(g, || saved.within_current());
        let reads = |h: &ScopeHandle| h.clone().run(|| (check_read(&inside).is_ok(), check_read(&other).is_ok()));
        let first = narrow(ScopeHandle(None, None, false), gate(&base));
        assert_eq!(reads(&first), (true, true));
        let second = narrow(first, gate(&base.join("in")));
        assert_eq!(reads(&second), (true, false), "the second gate refuses the outside file");
        let third = narrow(second, gate(&base));
        assert_eq!(reads(&third), (true, false), "the second gate is kept after a third narrowing");
        let fourth = narrow(third, gate(&base));
        assert_eq!(reads(&fourth), (true, false), "and after a fourth");
        let _ = std::fs::remove_dir_all(base);
    }

    /// Two commands of one script may read the same files, also while it holds a file open for writing.
    /// A gate for another folder, one more linked file or one more document lets other files be read.
    #[test]
    fn gates_made_from_the_same_places_let_the_same_files_be_read() {
        let (base, _) = folders("gate-reads");
        let gate = || ScriptGate {
            read: ScriptScope::of_folder(&base.join("in")),
            write: ScriptScope::default(),
            documents: vec![s(base.join("in/a.svg"))],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let secret = s(base.join("outside/secret.svg"));
        let same = |other: Option<ScriptGate>| {
            let scope = |gate: Option<ScriptGate>| ScopeHandle(Some(Scope::Unconfined), gate.map(Arc::new), false);
            scope(Some(gate())).same_reads(&scope(other))
        };
        assert!(same(Some(gate())));
        assert!(same(Some(ScriptGate { held: vec![base.join("in/a.svg")], ..gate() })));
        assert!(!same(None), "the person");
        assert!(!same(Some(ScriptGate { read: ScriptScope::of_folder(&base.join("outside")), ..gate() })), "another folder");
        assert!(!same(Some(ScriptGate { linked: ScriptGate::real_files([secret.clone()]), ..gate() })), "a linked file");
        assert!(!same(Some(ScriptGate { documents: vec![secret], ..gate() })), "another document");
        assert!(!same(Some(ScriptGate { also: Some(Arc::new(gate())), ..gate() })), "another gate as well");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A file an open document linked to when the run began is readable through the gate; its path
    /// written with `..`, writing it, a file next to it and a file that was not there when the gate
    /// was made are not allowed, and the automation roots still apply.
    #[test]
    fn a_gate_reads_only_the_linked_files_it_was_given() {
        let (base, roots) = folders("linked");
        let (secret, other) = (base.join("outside/secret.svg"), base.join("outside/other.svg"));
        std::fs::write(&other, "<svg/>").unwrap();
        let later = base.join("outside/later.svg");
        let linked = ScriptGate::real_files([s(secret.clone()), s(later.clone()), s(base.join("outside"))]);
        assert_eq!(linked.files.len(), 1, "a missing file and a folder are left out: {linked:?}");
        let gate = ScriptGate {
            read: ScriptScope::of_folder(&base.join("in")),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked,
            also: None,
        };
        std::fs::write(&later, "<svg/>").unwrap();
        let (read, write) =
            (|p: &Path| gate.check(&s(p.to_path_buf()), Access::Read).is_ok(), |p: &Path| gate.check(&s(p.to_path_buf()), Access::Write).is_ok());
        assert!(read(&secret));
        assert!(!read(&base.join("outside/../outside/secret.svg")), "a path with `..` is refused by its name");
        assert!(!write(&secret), "linked files are not written");
        assert!(!read(&other), "a file next to a linked one");
        assert!(!read(&later), "a file made after the gate");
        assert!(!read(&base.join("outside")), "the linked file's folder");
        let g = gate.clone();
        assert!(confine(Some(&roots), || with_script_gate(g, || check_read(&s(secret.clone())).is_err())), "the roots apply first");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A linked file in a folder the script's scope keeps out, such as the settings folder, is not
    /// read through the gate; one in a place left open there is.
    #[test]
    fn a_gate_reads_no_linked_file_in_a_folder_kept_out() {
        let (base, _) = folders("linked-fenced");
        let (kept, open) = (base.join("outside/kept.svg"), base.join("outside/open/a.svg"));
        std::fs::create_dir_all(base.join("outside/open")).unwrap();
        std::fs::write(&kept, "<svg/>").unwrap();
        std::fs::write(&open, "<svg/>").unwrap();
        let real = |p: &Path| resolve(&s(p.to_path_buf())).unwrap();
        let mut read = ScriptScope::of_folder(&base.join("in"));
        read.fence(real(&base.join("outside")), &[real(&base.join("outside/open"))]);
        let gate = ScriptGate {
            read,
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: ScriptGate::real_files([s(kept.clone()), s(open.clone())]),
            also: None,
        };
        assert!(gate.check(&s(kept), Access::Read).is_err(), "in the folder kept out");
        assert!(gate.check(&s(open), Access::Read).is_ok(), "in a place left open");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A path read through the linked files gives no access to the file it leads to after it is
    /// pointed elsewhere by a link in one of its folders.
    #[test]
    fn a_path_read_through_a_linked_file_gives_nothing_once_it_leads_elsewhere() {
        let (base, _) = folders("linked-redirected");
        #[cfg(unix)]
        let made = |target: &Path, link: &Path| std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        let made = |target: &Path, link: &Path| std::os::windows::fs::symlink_dir(target, link).is_ok();
        #[cfg(not(any(unix, windows)))]
        let made = |_: &Path, _: &Path| false;
        let (first, second, via) = (base.join("outside/first"), base.join("outside/second"), base.join("outside/via"));
        for dir in [&first, &second] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("a.svg"), "<svg/>").unwrap();
        }
        // Windows needs Developer Mode or elevation to make links: nothing to test without them.
        if !made(&first, &via) {
            eprintln!("skipped: symbolic links can't be made here");
            let _ = std::fs::remove_dir_all(base);
            return;
        }
        let (doc, elsewhere) = (s(via.join("a.svg")), s(second.join("a.svg")));
        let gate = ScriptGate {
            read: ScriptScope::default(),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: ScriptGate::real_files([doc.clone()]),
            also: None,
        };
        assert!(gate.check(&doc, Access::Read).is_ok(), "read through the linked file");
        std::fs::remove_dir(&via).or_else(|_| std::fs::remove_file(&via)).unwrap();
        assert!(made(&second, &via));
        for (path, access) in [(&doc, Access::Read), (&doc, Access::Write), (&elsewhere, Access::Read), (&elsewhere, Access::Write)] {
            assert!(gate.check(path, access).is_err(), "{path} {access:?}");
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// A link to a linked file read through the gate counts only while it leads to that file.
    #[cfg(unix)]
    #[test]
    fn a_gate_refuses_a_link_that_now_leads_elsewhere() {
        let (base, _) = folders("linked-moved");
        let (secret, other, link) = (base.join("outside/secret.svg"), base.join("outside/other.svg"), base.join("outside/link.svg"));
        std::fs::write(&other, "<svg/>").unwrap();
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let linked = ScriptGate::real_files([s(link.clone())]);
        let gate = ScriptGate { read: ScriptScope::default(), write: ScriptScope::default(), documents: vec![], held: vec![], linked, also: None };
        assert!(gate.check(&s(link.clone()), Access::Read).is_ok() && gate.check(&s(secret.clone()), Access::Read).is_ok());
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(gate.check(&s(link.clone()), Access::Read).is_err(), "the link leads to another file now");
        assert!(gate.check(&s(other), Access::Read).is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    /// The file name `start`, a part that is not valid Unicode and `.svg`.
    #[cfg(any(unix, windows))]
    fn not_text(start: &str) -> OsString {
        #[cfg(unix)]
        let part: OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
        #[cfg(windows)]
        let part: OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
        let mut name = OsString::from(start);
        name.push(part);
        name.push(".svg");
        name
    }

    /// Makes two links in `dir` whose names are not valid text: one to `dir/a.svg`, which it writes, and
    /// one to `outside/secret.svg`. `None` where no such links can be made: Windows needs Developer Mode
    /// or elevation to make links, and macOS has file systems that take no such name.
    #[cfg(any(unix, windows))]
    fn links_not_text(base: &Path, dir: &str) -> Option<[PathBuf; 2]> {
        let dir = base.join(dir);
        std::fs::write(dir.join("a.svg"), "<svg/>").unwrap();
        let links = [(dir.join("a.svg"), "inward"), (base.join("outside/secret.svg"), "outward")].map(|(target, start)| {
            let link = dir.join(not_text(start));
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(target, &link);
            #[cfg(windows)]
            let made = std::os::windows::fs::symlink_file(target, &link);
            match made {
                Ok(()) => Some(link),
                Err(_) if cfg!(any(windows, target_os = "macos")) => None,
                Err(e) => panic!("{}: {e}", link.display()),
            }
        });
        let [Some(inward), Some(outward)] = links else { return None };
        Some([inward, outward])
    }

    /// The roots and the gate of a script follow a link whose name is not valid text: it is read and
    /// written when the file that it leads to may be.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_link_whose_name_is_not_text_is_checked_by_where_it_leads() {
        let (base, roots) = folders("link-not-text");
        let (Some([read_in, read_out]), Some([write_in, write_out])) = (links_not_text(&base, "in"), links_not_text(&base, "out")) else {
            eprintln!("skipped: no links with such names can be made here");
            let _ = std::fs::remove_dir_all(base);
            return;
        };
        let gate = ScriptGate {
            read: ScriptScope::of_folder(&base.join("in")),
            write: ScriptScope::of_folder(&base.join("out")),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let reads = |path: &Path| [confine(Some(&roots), || check_read(path)), gate.check(path, Access::Read)];
        let writes = |path: &Path| {
            let [checked, unrecorded, unguarded] =
                confine(Some(&roots), || [check_write(path), check_write_unrecorded(path), check_write_unguarded(path)]);
            [checked, unrecorded, unguarded, gate.check(path, Access::Write)]
        };
        assert_eq!(reads(&read_in), [Ok(()), Ok(())]);
        assert_eq!(writes(&write_in), [Ok(()), Ok(()), Ok(()), Ok(())]);
        assert_eq!(reads(&read_out).map(|checked| checked.is_err()), [true; 2], "read outside the folder");
        assert_eq!(writes(&write_out).map(|checked| checked.is_err()), [true; 4], "written outside the folder");
        // The place that a path leads to keeps the names as they are.
        let (kept, secret) = (base.join("out").join(not_text("new")), base.join("outside/secret.svg"));
        assert_eq!(resolve(&kept), Ok(std::fs::canonicalize(base.join("out")).unwrap().join(not_text("new"))));
        assert_eq!(resolve(&read_out), Ok(std::fs::canonicalize(secret).unwrap()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A script whose own folders hold more than the roots gets nothing outside the roots through a link
    /// whose name is not valid text, and a list of the folder leaves that link out.
    #[cfg(any(unix, windows))]
    #[test]
    fn the_roots_hold_for_a_script_that_follows_a_link_whose_name_is_not_text() {
        let (base, roots) = folders("scope-not-text");
        let Some([inward, outward]) = links_not_text(&crate::paths::real_path(&base).unwrap(), "in") else {
            eprintln!("skipped: no links with such names can be made here");
            let _ = std::fs::remove_dir_all(base);
            return;
        };
        let scope = ScriptScope::of_folder(&base);
        let place = std::fs::canonicalize(base.join("in/a.svg")).unwrap();
        let (read, located, listed) = confine(Some(&roots), || {
            let listed = scope.list(inward.parent().unwrap(), 8, |_| true);
            ([&inward, &outward].map(|link| scope.read(link, 64)), [&inward, &outward].map(|link| scope.locate(link)), listed)
        });
        assert_eq!(read, [Ok((place.clone(), b"<svg/>".to_vec())), Err(ScriptRead::Refused)]);
        assert_eq!(located, [Ok(place), Err(ScriptRead::Refused)]);
        let names = ["a.svg", "inward\u{fffd}.svg", "sub"].map(|name| (name.to_string(), name == "sub"));
        assert_eq!(listed, Ok(names.to_vec()));
        // Without the roots the script's own folders hold both files.
        assert_eq!(scope.locate(&outward), Ok(std::fs::canonicalize(base.join("outside/secret.svg")).unwrap()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A file that was written under a name that is not valid text is reported by its path.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_recorded_write_keeps_a_name_that_is_not_text() {
        let (base, _) = folders("recorded-not-text");
        let path = base.join("out").join(not_text("new"));
        start_recording_writes();
        let allowed = check_write(&path);
        let written = std::fs::write(&path, "<svg/>");
        let recorded = finish_recording_writes(true);
        assert_eq!(allowed, Ok(()));
        if cfg!(target_os = "macos") && written.is_err() {
            eprintln!("skipped: no file with such a name can be made here");
            let _ = std::fs::remove_dir_all(base);
            return;
        }
        written.unwrap();
        assert_eq!(recorded, [path]);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_script_gate_does_not_write_over_a_read_only_file() {
        let (base, _) = folders("gate-read-only");
        let out = base.join("out/kept.svg");
        let _cleanup = ReadOnlyFixture { file: out.clone(), folder: base.clone() };
        std::fs::write(&out, "<svg/>").unwrap();
        let gate = ScriptGate {
            read: ScriptScope::default(),
            write: ScriptScope::of_folder(&base.join("out")),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let (kept, fresh) = (s(out.clone()), s(base.join("out/new.svg")));
        let check = |p: &str| with_script_gate(gate.clone(), || (check_write(p).is_ok(), check_read(p).is_ok()));
        // The open document's file is the only grant: no folder scope covers it.
        let documents = ScriptGate { write: ScriptScope::default(), documents: vec![kept.clone()], ..gate.clone() };
        let document_write = || with_script_gate(documents.clone(), || check_write(&kept).is_ok());
        assert_eq!(check(&kept), (true, true));
        assert!(document_write(), "an open document's file is written");
        let mut perms = std::fs::metadata(&out).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&out, perms).unwrap();
        assert_eq!(check(&kept), (false, true), "a read-only file is read but not written");
        assert!(check(&fresh).0, "a new file next to it is written");
        assert!(!document_write(), "also when it is an open document's file");
    }

    #[test]
    fn network_and_device_paths_are_told_by_name() {
        let share = || Some(Elsewhere::Share(r"server\share".into()));
        for p in
            [r"\\server\share\x.svg", "//server/share/x.svg", r"\\?\UNC\server\share\x.svg", r"\\?\unc\server\share", r"\\.\UNC\server\share\x.svg"]
        {
            assert_eq!(elsewhere(p), share(), "{p}");
        }
        for p in [
            r"\\.\pipe\x",
            r"\\.\PhysicalDrive0",
            r"\\.\C:",
            r"\\?\GLOBALROOT\Device\Mup\server\share\x.svg",
            r"\??\UNC\server\share\x.svg",
            r"\??\C:\x.svg",
            r"\\.\C:\..\UNC\server\share\x.svg",
            r"\\.\C:\...\x.svg",
            r"\\.\C:\.. \x.svg",
            r"\\?\C:\..\x.svg",
            "//?/C:/.. /UNC/server/share/x.svg",
            r"\\?/C:\...\x.svg",
            r"\\?\Volume{1b3b1146-4076-11e1-84aa-806e6f6e6963}",
        ] {
            assert_eq!(elsewhere(p), Some(Elsewhere::Device), "{p}");
        }
        let volume = r"\\?\Volume{1b3b1146-4076-11e1-84aa-806e6f6e6963}\x.svg";
        for p in [
            r"C:\art\x.svg",
            r"\\?\C:\art\x.svg",
            r"\\?\C:\...\x.svg",
            r"\\?\C:\.. \x.svg",
            r"\\.\C:\x",
            volume,
            r"C:\art\..\x.svg",
            "/home/me/x.svg",
            "x.svg",
            "",
        ] {
            assert_eq!(elsewhere(p), None, "{p}");
        }
    }

    /// A root on a network share lets the paths on that share be looked up, however they are written, and
    /// no path on another one.
    #[test]
    fn a_path_is_looked_up_only_on_a_share_that_holds_a_root() {
        let mut local = RootSet::default();
        local.add(Root { resolved: r"\\?\C:\art".into(), shown: r"C:\art".into() }, Path::new(r"C:\art"));
        let mut shared = RootSet { folders: local.folders.clone(), ..RootSet::default() };
        shared.add(Root { resolved: r"\\?\UNC\server\share\art".into(), shown: r"\\server\share\art".into() }, Path::new(r"\\alias\Équipe\art"));
        for (path, on_local, on_shared) in [
            (r"C:\art\x.svg", true, true),
            (r"\\server\share\art\x.svg", false, true),
            ("//SERVER/Share/x.svg", false, true),
            (r"\\ALIAS\équipe\art\x.svg", false, true),
            (r"\\alias\share\art\x.svg", false, false),
            (r"\\server\other\x.svg", false, false),
            (r"\\elsewhere\share\x.svg", false, false),
            (r"\\.\pipe\x", false, false),
        ] {
            assert_eq!((may_look_up(path, &local), may_look_up(path, &shared)), (on_local, on_shared), "{path}");
        }
    }

    #[test]
    fn intersected_roots_only_look_up_shares_allowed_by_both_scopes() {
        let scope = |alias: &str, common: &str| {
            let root = Root { resolved: r"\\?\UNC\server\share\art".into(), shown: r"\\server\share\art".into() };
            let mut read = RootSet::default();
            read.add(root.clone(), Path::new(alias));
            read.add(root, Path::new(common));
            AutomationRoots::of_sets(read, RootSet::default())
        };
        let a = scope(r"\\first\share\art", r"\\common\share\one");
        let b = scope(r"\\second\share\art", r"\\COMMON\SHARE\two");
        let ab = a.intersect(&b);
        let ba = b.intersect(&a);
        // The folders are the same; on Windows each scope also has a share the other lacks.
        assert_eq!((a.contains(&b), a.same_reads(&b)), (!cfg!(windows), !cfg!(windows)));
        assert_eq!((a.contains(&ab), ab.same_reads(&ba)), (true, true));
        for (path, first, second, both) in [
            (r"\\first\share\x.svg", true, false, false),
            (r"\\second\share\x.svg", false, true, false),
            (r"\\server\share\x.svg", true, true, true),
            (r"\\common\share\x.svg", true, true, true),
        ] {
            assert_eq!((may_look_up(path, &a.read), may_look_up(path, &b.read)), (first, second), "{path}");
            assert_eq!((may_look_up(path, &ab.read), may_look_up(path, &ba.read)), (both, both), "{path}");
        }
    }

    /// Under roots, a path on another computer and a device path are refused, and the file system is not
    /// asked about them.
    #[cfg(windows)]
    #[test]
    fn network_and_device_paths_are_refused_before_they_are_looked_up() {
        let roots = AutomationRoots::new(&[Path::new(".")], &[Path::new(".")]).unwrap().unwrap();
        for access in [Access::Read, Access::Write] {
            assert_eq!(roots.check("Cargo.toml", access), Ok(()), "a file in the root");
            assert_eq!(take_lookups().len(), 1, "it was looked up");
            for path in [r"\\host.invalid\share\x.svg", r"\\.\pipe\vectorcraft-no-such-pipe", r"\??\UNC\host.invalid\share\x.svg"] {
                let refusal = roots.check(path, access).unwrap_err();
                assert!(refusal.contains("outside the"), "{refusal}");
                assert_eq!(take_lookups(), Vec::<PathBuf>::new(), "{path}");
            }
        }
    }

    /// A saved path is found inside the roots however it is written, a relative one included.
    #[test]
    fn a_saved_path_is_located_inside_the_roots() {
        // The tests' working directory is the crate's folder.
        let roots = AutomationRoots::new(&[Path::new(".")], &[]).unwrap().unwrap();
        let src = std::fs::canonicalize("src").unwrap();
        assert_eq!(roots.locate_saved(Path::new("src"), Access::Read), Some(src.clone()), "relative");
        assert_eq!(roots.locate_saved(&src, Access::Read), Some(src.clone()), "resolved");
        assert_eq!(roots.locate_saved(&Path::new("src").join("..").join("src"), Access::Read), Some(src), "with a parent part");
        for path in ["", "..", "no-such-folder"] {
            assert_eq!(roots.locate_saved(Path::new(path), Access::Read), None, "{path:?}");
        }
    }

    /// Links that stay inside the roots are followed; one that leads out, and a link to itself, are not.
    #[cfg(unix)]
    #[test]
    fn a_saved_path_follows_links_inside_the_roots_only() {
        use std::os::unix::fs::symlink;
        let (base, roots) = folders("saved-links");
        let root = std::fs::canonicalize(base.join("in")).unwrap();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        symlink("sub", root.join("near")).unwrap();
        symlink("../near", root.join("sub/back")).unwrap();
        symlink(root.join("sub/back"), root.join("far")).unwrap();
        symlink(base.join("outside"), root.join("door")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        for link in ["near", "sub/back", "far"] {
            let found = roots.locate_saved(&root.join(link).join("deep"), Access::Read);
            assert_eq!(found, Some(root.join("sub/deep")), "{link}");
        }
        for link in ["door", "loop"] {
            assert_eq!(roots.locate_saved(&root.join(link), Access::Read), None, "{link}");
        }
        assert_eq!(roots.locate_saved(&root.join("a.svg/../sub"), Access::Read), None, "through a file");
        // A link takes the root's place.
        std::fs::create_dir_all(base.join("in2/sub")).unwrap();
        std::fs::rename(&root, base.join("was")).unwrap();
        symlink(base.join("in2"), &root).unwrap();
        assert_eq!(roots.locate_saved(&root.join("sub"), Access::Read), None, "the root is now a link");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn device_names() {
        for d in ["CON", "nul", "Com1", "LPT9.txt", "aux.svg", "NUL ", "COM¹", "Lpt²", "lpt³.txt"] {
            assert!(is_device_name(d), "{d}");
        }
        for f in ["console", "com10", "COM0", "lpt", "a.svg", "nul-x", "COM⁴", "com¹0", "lpt¹x"] {
            assert!(!is_device_name(f), "{f}");
        }
    }

    /// #3604: on Windows `x.svg:evil` writes a hidden NTFS alternate data stream of `x.svg`, which
    /// stays inside the root yet shows in no folder listing, so a `:` in any component after the
    /// drive is refused (a drive letter's own colon is not a component).
    #[test]
    fn alternate_data_streams_are_refused() {
        for p in ["x.svg:evil", "out/x.svg:evil", "out/x.svg:evil:$DATA", "out/sub:evil/x.svg", "out/x.svg::$DATA", "out/:evil"] {
            assert_eq!(windows_name_refusal(p), Some("alternate data streams are not allowed"), "{p}");
        }
        for p in ["x.svg", "out/x.svg", "out/a b.svg", "out/x.svg.evil", "out/NUL"] {
            assert_ne!(windows_name_refusal(p), Some("alternate data streams are not allowed"), "{p}");
        }
        assert_eq!(windows_name_refusal("out/NUL"), Some("reserved device names are not allowed"));
        assert_eq!(windows_name_refusal("out/x.svg"), None);
    }

    #[test]
    fn a_name_that_windows_would_change_is_refused() {
        let refused = |path: &str, absolute: Option<&str>| changed_by_windows(path, absolute).is_some();
        for path in [
            r"C:\art\bad:name.svg",
            "bad:name.svg",
            r"C:\art\x.svg::$DATA",
            r"\\?\C:\art\bad:name.svg",
            r"C:\art\a.svg.",
            r"C:\art\a.svg ",
            "a.svg. .",
            "art/...",
            r"C:\art.\a.svg",
            r"C:\art .\new\a.svg",
            "C:art./a.svg",
            r"\\server\share\art.\a.svg",
            "//?/C:/art./a.svg",
            "//?/C:/art/a.svg.",
            "//?/C:/art/bad:name.svg",
        ] {
            assert!(refused(path, None), "{path}");
        }
        for path in [
            r"C:\art\a.svg",
            "C:a.svg",
            r"C:\art.old\.hidden",
            r"C:\",
            r"C:\art\",
            "..",
            r"\\server\share\a.svg",
            r"\\?\C:\art\a.svg",
            r"\\?\UNC\server\share\a.svg",
            r"\\?\C:\art\a.svg.",
            r"\\?\C:\art.\a.svg",
            "//?/C:/art/a.svg",
            r"C:\art..\a.svg",
            r"C:\art \a.svg",
            r"C:\art\.\new\..\a.svg",
            r"\\server.\share.\a.svg",
        ] {
            assert!(!refused(path, None), "{path}");
        }
        // The system decides which names lead to a device.
        assert!(refused(r"C:\art\nul", Some(r"\\.\nul")));
        assert!(refused("//./COM1", None));
        assert!(!refused(r"C:\art\nul.vectorcraft", Some(r"C:\art\nul.vectorcraft")));
    }

    /// The check that every write passes refuses those names on Windows, without roots in force, and
    /// takes them elsewhere.
    #[test]
    fn a_write_to_a_name_that_windows_would_change_is_refused_there() {
        let folder = std::env::temp_dir();
        let checked = |name: &str| check_write(&folder.join(name)).is_ok();
        assert_eq!(["bad:name.svg", "a.svg.", "a.svg ", "nul", "art./a.svg"].map(checked), [!cfg!(windows); 5]);
        assert!(checked("a.svg"));
    }

    /// A checked write to a real path passes a script gate only inside the gate's write folder, and
    /// only when every gate chained to it passes the path too.
    #[cfg(unix)]
    #[test]
    fn a_checked_write_to_a_real_path_passes_every_chained_gate() {
        let (base, _) = folders("check-real");
        let base = std::fs::canonicalize(&base).unwrap();
        let gate = |dir: &str| ScriptGate {
            read: ScriptScope::default(),
            write: ScriptScope::of_folder(&base.join(dir)),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let (inside, outside) = (base.join("out/new.svg"), base.join("outside/new.svg"));
        let denied = |p: &Path| Err(format!("Script file access denied: {}", p.display()));
        assert_eq!(gate("out").check_real(&inside, Access::Write), Ok(()));
        assert_eq!(gate("out").check_real(&outside, Access::Write), denied(&outside));
        assert_eq!(with_script_gate(gate("out"), || check_write_real(&inside)), Ok(()), "the running command's gate passes it");
        assert_eq!(with_script_gate(gate("out"), || check_write_real(&outside)), denied(&outside), "the running command's gate refuses it");
        let chained = gate("out").followed_by(Arc::new(gate("outside")));
        assert_eq!(chained.check_real(&inside, Access::Write), denied(&inside), "the chained gate refuses it");
        assert_eq!(chained.check_real(&outside, Access::Write), denied(&outside), "the first gate refuses it");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A read of an opened file's real path passes only inside the read roots and the running
    /// command's script gate; a read the gate exempts still needs the roots.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_read_of_a_real_path_passes_the_roots_and_the_gate() {
        let (base, roots) = folders("read-real");
        let base = std::fs::canonicalize(&base).unwrap();
        // One name per `join`: a Windows `\\?\` path is not split at a `/`.
        let (inside, sub, outside) =
            (base.join("in").join("a.svg"), base.join("in").join("sub").join("b.svg"), base.join("outside").join("secret.svg"));
        assert_eq!(check_read_real(&outside), Ok(()), "nothing is checked without roots or a gate");
        let confined = |f: &dyn Fn() -> Result<(), String>| confine(Some(&roots), f);
        assert_eq!(confined(&|| check_read_real(&inside)), Ok(()));
        assert!(confined(&|| check_read_real(&outside)).is_err(), "outside the read root");
        let gate = ScriptGate {
            read: ScriptScope::of_folder(&base.join("in").join("sub")),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        let gated = |path: &Path| confine(Some(&roots), || with_script_gate(gate.clone(), || check_read_real(path)));
        assert_eq!(gated(&sub), Ok(()));
        // The refusal names the path it was given; compared as a `Path`, as Windows writes it with `\\?\`.
        let refused = gated(&inside).expect_err("outside the gate's folder");
        assert_eq!(refused.strip_prefix("Script file access denied: ").map(Path::new), Some(inside.as_path()), "{refused}");
        let exempt = |path: &Path| confine(Some(&roots), || with_script_gate(gate.clone(), || app_folder_read(|| check_read_real(path))));
        assert_eq!(exempt(&inside), Ok(()), "an app-folder read skips the gate");
        assert!(exempt(&outside).is_err(), "but not the roots");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A real path on a network share, as Windows names a file opened on a share or a mapped drive,
    /// passes a script gate that grants that share, and a device name in it is still refused. Only
    /// the paths are compared: no share is reached.
    #[cfg(windows)]
    // test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_real_path_on_a_share_passes_a_gate_that_grants_the_share() {
        let mut read = ScriptScope::default();
        read.add(PathBuf::from(r"\\?\UNC\server\share\plug-ins"));
        let gate = ScriptGate { read, write: ScriptScope::default(), documents: vec![], held: vec![], linked: LinkedFiles::default(), also: None };
        assert_eq!(gate.check_real(Path::new(r"\\?\UNC\server\share\plug-ins\a.wasm"), Access::Read), Ok(()));
        let device = Path::new(r"\\?\UNC\server\share\plug-ins\NUL.wasm");
        assert_eq!(gate.check_real(device, Access::Read), Err(format!("Script file access denied: {}", device.display())));
        let elsewhere = Path::new(r"\\?\UNC\server\other\a.wasm");
        assert_eq!(gate.check_real(elsewhere, Access::Read), Err(format!("Script file access denied: {}", elsewhere.display())));
    }

    /// Noted contents record the last noted write until another engine write to the path, another
    /// file in its place or the end of the outermost [`with_written_contents`]. The write-again flag is
    /// scoped to each call.
    #[test]
    fn noted_contents_are_known_until_the_file_is_written_again() {
        let (base, _) = folders("contents");
        let (a, b) = (s(base.join("out/a.png")), s(base.join("out/b.png")));
        let write = |path: &str, bytes: &[u8]| {
            std::fs::write(path, bytes).unwrap();
            note_written(Path::new(path));
        };
        with_written_contents(|| {
            for path in [&a, &b] {
                write(path, b"one");
                assert!(!wrote_contents(path, b"one"), "not noted yet");
                note_contents(path, b"one");
            }
            assert!(!wrote_contents(&a, b"two"), "other bytes");
            assert!(with_written_contents(|| wrote_contents(&a, b"one")), "a call inside another shares the notes");
            assert!(wrote_contents(&a, b"one"), "and keeps them");
            write(&a, b"two");
            assert!(!wrote_contents(&a, b"one") && !wrote_contents(&a, b"two"), "a file writer wrote it again");
            assert!(wrote_contents(&b, b"one"));
            // Another program puts a file of its own with the same length at the path.
            let theirs = base.join("out/theirs.png");
            std::fs::write(&theirs, b"1st").unwrap();
            std::fs::rename(&theirs, &b).unwrap();
            assert!(!wrote_contents(&b, b"one"), "the file there is not the one written");
            note_contents(&a, b"two");
            assert!(!is_writing_again());
            writing_again(wrote_contents(&a, b"two"), || {
                assert!(is_writing_again());
                writing_again(false, || {
                    assert!(!is_writing_again());
                    writing_again(true, || assert!(is_writing_again()));
                    assert!(!is_writing_again());
                });
                assert!(is_writing_again());
            });
            assert!(!is_writing_again());
        });
        assert!(!wrote_contents(&a, b"two"), "forgotten");
        note_contents(&a, b"two");
        assert!(!wrote_contents(&a, b"two"), "nothing is noted outside");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A file opened already whose real path the system failed to give is refused under read roots
    /// and under a script gate, passes a read the gate exempts when no roots are in force, and passes
    /// where nothing is checked.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_read_of_an_unnamed_open_file_passes_only_where_reads_are_not_checked() {
        let (base, roots) = folders("read-unnamed");
        assert_eq!(check_read_unnamed(), Ok(()), "nothing is checked without roots or a gate");
        let confined = confine(Some(&roots), check_read_unnamed);
        assert_eq!(confined, Err(format!("automation path rejected: {UNNAMED_OPEN_FILE}")));
        let gate = ScriptGate {
            read: ScriptScope::of_folder(&base),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        assert_eq!(with_script_gate(gate.clone(), check_read_unnamed), Err(format!("Script file access denied: {UNNAMED_OPEN_FILE}")));
        assert_eq!(with_script_gate(gate.clone(), || app_folder_read(check_read_unnamed)), Ok(()), "an app-folder read skips the gate");
        let exempt_confined = confine(Some(&roots), || with_script_gate(gate, || app_folder_read(check_read_unnamed)));
        assert!(exempt_confined.is_err(), "but not the roots");
        let _ = std::fs::remove_dir_all(base);
    }
}
