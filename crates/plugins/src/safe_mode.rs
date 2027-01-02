//! Safe Mode, disabled plug-ins and the launch marker.
//!
//! **Safe Mode**: while it is on, no plug-in code runs in this process. [`crate::Plugin::load`] and
//! every run of an installed plug-in fail with [`Error::SafeMode`], so a plug-in installed before
//! Safe Mode was turned on can't run either, and live effects draw their object's geometry
//! unchanged. The apps turn it on at launch (`--safe-mode`, or the choice after a launch that
//! stopped while a plug-in was loading) and off only when the user starts normally from that
//! choice.
//!
//! **Disabled plug-ins**: the items the user turned off. Loading skips them by file or by id
//! ([`skipped`]); nothing is uninstalled. [`set_disabled`] sets both the list this launch skips and
//! the list saved for the next one; [`set_enabled`] changes only the saved list, so turning an item
//! back on takes effect at the next launch.
//!
//! **Launch marker** (native builds): a small file in a folder the app picks, written before the
//! stored plug-ins load, updated before and after each module load and each live effect's first
//! evaluation (and each evaluation that starts while one of those is running) to name every item
//! still loading, oldest first (several threads can load at once; at most [`MAX_MARKER_ITEMS`]),
//! and removed when the app quits ([`begin_launch`], [`loading`], [`loaded`], [`end_launch`]). A
//! launch that ends while an item is still loading (a panic the app caught outside a load job
//! while a plug-in loaded) keeps its marker naming that item. A marker left behind by a launch
//! that is no longer running names the items that were loading when it stopped; any one of them,
//! or none, may be what stopped it. Until the user chooses what to do about those items
//! ([`forget_previous`]), the next launch's marker names them too and stays when that launch
//! quits, so a launch that asks nothing (`--safe-mode`) or one closed in Safe Mode leaves the
//! choice to the launch after it. Each launch has
//! its own marker and holds a lock on a file beside it, so a launch that is still running (a second
//! window) is never taken for one that stopped. A marker that is missing, empty, unreadable,
//! malformed, larger than [`MAX_MARKER_BYTES`] or of another version names nothing.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Error, Result};

/// The longest id, file or name a stored item keeps, in characters.
const MAX_FIELD_CHARS: usize = 1024;
/// The most bytes one stored item takes in JSON: three fields of [`MAX_FIELD_CHARS`] characters,
/// each written in at most 6 bytes (`\u001f`), plus keys, quotes and indentation.
const MAX_ITEM_JSON_BYTES: usize = 3 * MAX_FIELD_CHARS * 6 + 256;
/// The most items a launch marker names.
pub const MAX_MARKER_ITEMS: usize = 16;
/// The largest launch marker read, in bytes: room for [`MAX_MARKER_ITEMS`] stored items, and the
/// first of them again as `item`.
pub const MAX_MARKER_BYTES: u64 = ((MAX_MARKER_ITEMS + 1) * MAX_ITEM_JSON_BYTES + 256) as u64;
/// The longest name an item is shown with, in characters (longer ones end with "…").
pub const MAX_NAME_CHARS: usize = 64;
/// The most disabled items kept.
pub const MAX_DISABLED: usize = 1000;
/// The largest disabled-items file read, in bytes: room for [`MAX_DISABLED`] stored items.
pub const MAX_DISABLED_FILE_BYTES: u64 = (MAX_DISABLED * MAX_ITEM_JSON_BYTES + 256) as u64;
/// The `format` of a launch marker, and its version.
const MARKER_FORMAT: &str = "vectorcraft-launch";
const MARKER_VERSION: u64 = 1;

/// Why Safe Mode is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The `--safe-mode` option.
    Flag,
    /// The launch after one that stopped while a plug-in was loading, until the user chooses.
    Startup,
}

impl Source {
    /// Its name in `plugin.safeMode`.
    pub fn name(self) -> &'static str {
        match self {
            Source::Flag => "flag",
            Source::Startup => "startup",
        }
    }
}

/// 0: off; otherwise a [`Source`].
static ACTIVE: AtomicU8 = AtomicU8::new(0);

/// Turns Safe Mode on for `source`, or off with `None`.
pub fn set_active(source: Option<Source>) {
    ACTIVE.store(
        match source {
            None => 0,
            Some(Source::Flag) => 1,
            Some(Source::Startup) => 2,
        },
        Ordering::SeqCst,
    );
}

/// Why Safe Mode is on; `None` while it is off.
pub fn source() -> Option<Source> {
    match ACTIVE.load(Ordering::SeqCst) {
        1 => Some(Source::Flag),
        2 => Some(Source::Startup),
        _ => None,
    }
}

/// Is Safe Mode on?
pub fn active() -> bool {
    source().is_some()
}

/// [`Error::SafeMode`] while Safe Mode is on.
pub fn check() -> Result<()> {
    if active() { Err(Error::SafeMode) } else { Ok(()) }
}

/// A plug-in as the launch marker and the disabled list name it: its id when known, the file it
/// was loaded from, and its name. Two items are the same plug-in when their ids match, or, when
/// either has no id, their files match. An id or file longer than [`MAX_FIELD_CHARS`] characters
/// is kept, and compared, as its start followed by a hash of the whole ([`bound`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Item {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Item {
    /// The item of a module loaded from `file`, before its id is known.
    pub fn file(file: impl Into<String>) -> Self {
        Item { file: Some(file.into()), ..Item::default() }
    }

    /// The item of an installed plug-in.
    pub fn of(plugin: &crate::Plugin) -> Self {
        Item { id: Some(plugin.id().to_string()), file: plugin.source().map(str::to_string), name: Some(plugin.manifest().name.clone()) }
    }

    /// Is `other` the same plug-in?
    pub fn same(&self, other: &Item) -> bool {
        match (&self.id, &other.id) {
            (Some(a), Some(b)) => bound(a) == bound(b),
            _ => match (&self.file, &other.file) {
                (Some(a), Some(b)) => bound(a) == bound(b),
                _ => false,
            },
        }
    }

    /// Do both have an id, and not the same one?
    fn has_other_id(&self, other: &Item) -> bool {
        matches!((&self.id, &other.id), (Some(a), Some(b)) if bound(a) != bound(b))
    }

    /// The name it is shown with: its name, else its id, else its file's name, through
    /// [`display_name`].
    pub fn label(&self) -> String {
        let file_name = || self.file.as_deref().map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f));
        display_name(self.name.as_deref().filter(|n| !n.trim().is_empty()).or(self.id.as_deref()).or_else(file_name).unwrap_or(""))
    }

    /// Its fields, each at most [`MAX_FIELD_CHARS`] characters (the id and the file through
    /// [`bound`], the name cut); `None` when it has neither an id nor a file.
    fn bounded(self) -> Option<Item> {
        let keep = |s: Option<String>| s.filter(|s| !s.is_empty()).map(|s| bound(&s).into_owned());
        let name = self.name.filter(|s| !s.is_empty()).map(|s| s.chars().take(MAX_FIELD_CHARS).collect::<String>());
        let item = Item { id: keep(self.id), file: keep(self.file), name };
        (item.id.is_some() || item.file.is_some()).then_some(item)
    }

    /// As `plugin.safeMode` lists it: `{id, file, name, label}`.
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "file": self.file, "name": self.name, "label": self.label()})
    }
}

/// `s` when it has at most [`MAX_FIELD_CHARS`] characters; else its start, `#` and a hash of the
/// whole of it, [`MAX_FIELD_CHARS`] characters in all, so two long values that share a start stay
/// apart. A value made this way is its own bound.
fn bound(s: &str) -> std::borrow::Cow<'_, str> {
    if s.chars().nth(MAX_FIELD_CHARS).is_none() {
        return std::borrow::Cow::Borrowed(s);
    }
    // FNV-1a: stable across versions and platforms.
    let hash = s.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let start: String = s.chars().take(MAX_FIELD_CHARS - 17).collect();
    std::borrow::Cow::Owned(format!("{start}#{hash:016x}"))
}

/// `s` safe to show in a sentence: control characters and the characters that reorder text
/// (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) removed, at most
/// [`MAX_NAME_CHARS`] characters (a longer name ends with "…").
pub fn display_name(s: &str) -> String {
    let reorders = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let clean: Vec<char> = s.trim().chars().filter(|&c| !c.is_control() && !reorders(c)).collect();
    if clean.len() > MAX_NAME_CHARS {
        clean[..MAX_NAME_CHARS - 1].iter().chain(std::iter::once(&'…')).collect()
    } else {
        clean.into_iter().collect()
    }
}

/// The disabled items this launch skips, the ones saved for the next launch, and the changes made
/// to the saved list since this launch last read or wrote the file the apps keep it in.
struct Disabled {
    skipped: Vec<Item>,
    saved: Vec<Item>,
    changes: Vec<Change>,
    /// Counts the [`set_disabled`] calls.
    read: u64,
}

/// One change to the saved list, made again to the file's list when it is saved ([`merge_saved`]).
#[derive(Clone)]
enum Change {
    /// [`set_enabled`] (or [`disable`], turning it off).
    Enabled(Choice),
    /// [`disable_file_of`].
    FileOf(Item),
}

impl Change {
    /// Makes the change to `list` → whether it changed.
    fn apply(&self, list: &mut Vec<Item>) -> bool {
        match self {
            Change::Enabled(choice) => choice.apply(list),
            Change::FileOf(plugin) => file_of_in(list, plugin),
        }
    }

    /// Does it turn on the plug-in that the entry `off` turns off?
    fn turns_on(&self, off: &Item) -> bool {
        matches!(self, Change::Enabled(choice) if choice.enabled && choice.removes(off))
    }
}

/// A plug-in turned on or off.
#[derive(Clone)]
struct Choice {
    /// The plug-in as the request names it.
    item: Item,
    enabled: bool,
    /// `item`, and the plug-in as the saved list and the earlier unsaved choices for it name it: an
    /// entry with an id and a file is found by either.
    names: Vec<Item>,
    /// For a plug-in turned on: the items of the unsaved choices turning it off that `item` alone
    /// does not match.
    undoes: Vec<Item>,
}

impl Choice {
    /// Is it about the plug-in `item` names? Two different ids are two plug-ins, also when they
    /// came from one file.
    fn covers(&self, item: &Item) -> bool {
        !self.item.has_other_id(item) && self.names.iter().any(|n| n.same(item))
    }

    /// Does turning the plug-in on remove `entry` from a list? An entry with another id stays, also
    /// when both plug-ins came from one file.
    fn removes(&self, entry: &Item) -> bool {
        self.item.same(entry) || (!self.item.has_other_id(entry) && self.undoes.iter().any(|i| i.same(entry)))
    }

    /// Does turning the plug-in on remove an entry that has only the id of `item`, and one that has
    /// only its file?
    fn removes_each_name(&self, item: &Item) -> bool {
        let id = item.id.clone().map(|id| Item { id: Some(id), ..Item::default() });
        let file = item.file.clone().map(Item::file);
        id.iter().chain(&file).all(|name| self.removes(name))
    }

    /// Turns the plug-in on (removes every entry for it) or off (adds it unless an entry has it,
    /// within [`MAX_DISABLED`]) in `list` → whether it changed.
    fn apply(&self, list: &mut Vec<Item>) -> bool {
        let before = list.len();
        if self.enabled {
            list.retain(|i| !self.removes(i));
            return list.len() != before;
        }
        let Some(item) = self.item.clone().bounded() else { return false };
        if before >= MAX_DISABLED || list.iter().any(|s| s.same(&item)) {
            return false;
        }
        list.push(item);
        true
    }
}

impl Disabled {
    /// The unsaved choices, oldest first.
    fn choices(&self) -> impl Iterator<Item = &Choice> {
        self.changes.iter().filter_map(|change| if let Change::Enabled(choice) = change { Some(choice) } else { None })
    }

    /// Turns `item` on or off in the saved list and keeps the choice until it is saved → whether
    /// the saved list changed or an unsaved choice for the plug-in was the opposite one.
    fn choose(&mut self, item: &Item, enabled: bool) -> bool {
        let earlier: Vec<&Choice> = self.choices().filter(|c| c.covers(item)).collect();
        // The choices turning it off that no later one took back. A file can name several plug-ins,
        // each with a choice of its own.
        let taken_back = |i: usize, off: &Item| earlier[i + 1..].iter().any(|c| c.enabled && c.removes(off));
        let off = earlier.iter().enumerate().filter(|(i, c)| enabled && !c.enabled && !taken_back(*i, &c.item));
        let off: Vec<&Item> = off.map(|(_, c)| &c.item).collect();
        let overrides = if enabled { !off.is_empty() } else { earlier.last().is_some_and(|c| c.enabled) };
        let undoes = off.into_iter().filter(|i| !i.same(item)).cloned().collect();
        // Turned on by another name before: the file's list can name it by one that only `item` has.
        let other_name = enabled && earlier.last().is_some_and(|c| c.enabled && !c.removes_each_name(item));
        let entries = self.saved.iter().filter(|e| e.same(item));
        let known = entries.chain(earlier.iter().flat_map(|c| &c.names)).filter(|name| !item.has_other_id(name));
        let mut listed = HashSet::new();
        let names = std::iter::once(item).chain(known).filter(|name| listed.insert(*name)).cloned().collect();
        let choice = Choice { item: item.clone(), enabled, names, undoes };
        let changed = choice.apply(&mut self.saved) || overrides;
        if changed || other_name {
            self.changes.push(Change::Enabled(choice));
        }
        changed
    }
}

static DISABLED: RwLock<Disabled> = RwLock::new(Disabled { skipped: Vec::new(), saved: Vec::new(), changes: Vec::new(), read: 0 });

/// Sets the disabled items, for this launch and the next, as read from the file the apps keep them
/// in (at most [`MAX_DISABLED`]; one without an id or a file is dropped).
pub fn set_disabled(items: Vec<Item>) {
    let items: Vec<Item> = items.into_iter().filter_map(Item::bounded).take(MAX_DISABLED).collect();
    let mut d = DISABLED.write().unwrap_or_else(|e| e.into_inner());
    d.skipped = items.clone();
    d.saved = items;
    d.changes.clear();
    d.read += 1;
}

/// What [`merge_saved`] made: the content to write to the file, and which changes it holds.
#[derive(Debug)]
pub struct Merged {
    /// The file's new content.
    pub bytes: Vec<u8>,
    /// The changes it holds: the first `made` of them.
    made: usize,
    /// The [`set_disabled`] they follow.
    read: u64,
    /// Of those, the ones turning a plug-in off that a full list (another window's) had no room
    /// for, unless a later one turns it on: they stay to be made at the next save.
    full: Vec<usize>,
}

/// Before the saved list is written: takes in `theirs`, the list the file holds now (another
/// window sharing the preferences may have saved it since this launch read it; `None` when it
/// can't be read, and the saved list stays as it is). The changes this launch made to the saved
/// list since it last read or wrote the file ([`saved_written`]) are made again, in order, to
/// `theirs`, and the result becomes the saved list. This launch's skipped list stays as it is.
pub fn merge_saved(theirs: Option<Vec<Item>>) -> Merged {
    let mut d = DISABLED.write().unwrap_or_else(|e| e.into_inner());
    let made = d.changes.len();
    let mut full = Vec::new();
    if let Some(theirs) = theirs {
        let mut merged: Vec<Item> = theirs.into_iter().filter_map(Item::bounded).take(MAX_DISABLED).collect();
        for (i, change) in d.changes.iter().enumerate() {
            if !change.apply(&mut merged)
                && let Change::Enabled(Choice { item, enabled: false, .. }) = change
                && !merged.iter().any(|m| m.same(item))
                && !d.changes[i + 1..].iter().any(|later| later.turns_on(item))
            {
                full.push(i);
            }
        }
        d.saved = merged;
    }
    Merged { bytes: file_bytes(&d.saved), made, read: d.read, full }
}

impl Merged {
    /// Does the content hold every change? A plug-in turned off that a full list had no room for
    /// is not in it (it waits for the next save).
    pub fn complete(&self) -> bool {
        self.full.is_empty()
    }
}

/// `merged`'s content went to the file: later saves make again only the changes made after
/// [`merge_saved`], and the ones it had no room for ([`merge_saved`]).
pub fn saved_written(merged: &Merged) {
    let mut d = DISABLED.write().unwrap_or_else(|e| e.into_inner());
    if d.read != merged.read {
        return;
    }
    let made = merged.made.min(d.changes.len());
    let kept: Vec<Change> = merged.full.iter().filter_map(|&i| d.changes.get(i).filter(|_| i < made).cloned()).collect();
    d.changes.drain(..made);
    d.changes.splice(0..0, kept);
}

/// Adds `item` to the disabled items, for this launch and the next → whether the list saved for
/// the next launch has it (`false` when that list is full). This launch skips it either way.
pub fn disable(item: Item) -> bool {
    let Some(item) = item.bounded() else { return false };
    let mut d = DISABLED.write().unwrap_or_else(|e| e.into_inner());
    let d = &mut *d;
    if !d.skipped.iter().any(|s| s.same(&item)) {
        d.skipped.push(item.clone());
    }
    d.choose(&item, false);
    d.saved.iter().any(|s| s.same(&item))
}

/// The plug-ins that this process turned on or off by a change that is not saved yet, under every
/// name the changes know them by: one disabled with an id and a file, and turned on by its file, is
/// listed with both.
pub fn unsaved_choices() -> Vec<Item> {
    let d = DISABLED.read().unwrap_or_else(|e| e.into_inner());
    d.choices().flat_map(|choice| choice.names.iter().cloned()).collect()
}

/// Turns `item` on or off for the next launch, leaving this launch as it is → whether that changed
/// the saved list or replaced an unsaved choice, such as turning it off while the list was full.
pub fn set_enabled(item: &Item, enabled: bool) -> bool {
    DISABLED.write().unwrap_or_else(|e| e.into_inner()).choose(item, enabled)
}

/// `plugin`, loaded from its file and then skipped by its id: each list that disables it gets its
/// file too (the entry naming its id without a file takes it, or a new entry is added), so a later
/// load skips that file before running any of its code → whether the saved list changed.
pub fn disable_file_of(plugin: &Item) -> bool {
    let mut d = DISABLED.write().unwrap_or_else(|e| e.into_inner());
    let d = &mut *d;
    file_of_in(&mut d.skipped, plugin);
    let changed = file_of_in(&mut d.saved, plugin);
    if changed {
        d.changes.push(Change::FileOf(plugin.clone()));
    }
    changed
}

/// [`disable_file_of`] for one list → whether it changed.
fn file_of_in(list: &mut Vec<Item>, plugin: &Item) -> bool {
    let Some(file) = plugin.file.as_deref().filter(|f| !f.is_empty()) else { return false };
    let by_file = Item::file(file);
    if list.iter().any(|i| i.same(&by_file)) || !list.iter().any(|i| i.same(plugin)) {
        return false;
    }
    if let Some(entry) = list.iter_mut().find(|i| i.same(plugin) && i.file.is_none()) {
        entry.file = Some(bound(file).into_owned());
    } else if let Some(item) = plugin.clone().bounded().filter(|_| list.len() < MAX_DISABLED) {
        list.push(item);
    } else {
        return false;
    }
    true
}

/// The disabled items saved for the next launch.
pub fn disabled() -> Vec<Item> {
    DISABLED.read().unwrap_or_else(|e| e.into_inner()).saved.clone()
}

/// Does this launch skip `item` (a module file before it loads, or a plug-in once its id is known)?
pub fn skipped(item: &Item) -> bool {
    DISABLED.read().unwrap_or_else(|e| e.into_inner()).skipped.iter().any(|i| i.same(item))
}

/// The ids of the disabled items this launch skips.
pub fn skipped_ids() -> Vec<String> {
    DISABLED.read().unwrap_or_else(|e| e.into_inner()).skipped.iter().filter_map(|i| i.id.clone()).collect()
}

/// The disabled items saved for the next launch, as the file the apps keep them in.
pub fn disabled_file() -> Vec<u8> {
    file_bytes(&disabled())
}

/// `items` as the file the apps keep the disabled items in.
fn file_bytes(items: &[Item]) -> Vec<u8> {
    serde_json::to_vec_pretty(&json!({"format": "vectorcraft-disabled-plugins", "version": 1, "items": items})).unwrap_or_default()
}

/// The items of a file [`disabled_file`] wrote; none when it isn't one.
pub fn parse_disabled_file(bytes: &[u8]) -> Vec<Item> {
    read_disabled_file(bytes).unwrap_or_default()
}

/// The items of a file [`disabled_file`] wrote, `None` when the file is JSON of another format or
/// version (a later version's list, which a save must not replace). Bytes that aren't JSON hold no
/// items any launch can read: none.
pub fn read_disabled_file(bytes: &[u8]) -> Option<Vec<Item>> {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else { return Some(vec![]) };
    if v["format"] != "vectorcraft-disabled-plugins" || v["version"] != 1 {
        return None;
    }
    Some(
        v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| serde_json::from_value::<Item>(i.clone()).ok()?.bounded())
            .take(MAX_DISABLED)
            .collect(),
    )
}

/// The items the launch before this one was loading when it stopped, once [`begin_launch`] read
/// them.
static PREVIOUS: Mutex<Vec<Item>> = Mutex::new(Vec::new());

/// The items the launch before this one was loading when it stopped, oldest first
/// ([`begin_launch`]); none once the user chose what to do about them ([`forget_previous`]).
pub fn previous() -> Vec<Item> {
    PREVIOUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The user chose what to do about [`previous`]: this launch's marker stops naming them.
pub fn forget_previous() {
    PREVIOUS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    refresh();
}

/// The items still loading, oldest first: one entry for each [`loading`] call, until the [`loaded`]
/// given its [`Loading`].
struct Running {
    next: u64,
    items: Vec<(u64, Item)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Running {
    /// The items this launch's marker names: the items still loading, oldest first, each plug-in
    /// once, at most [`MAX_MARKER_ITEMS`]; with none loading, [`previous`].
    fn pending(&self) -> Vec<Item> {
        let mut items: Vec<Item> = Vec::new();
        for (_, item) in &self.items {
            if items.len() == MAX_MARKER_ITEMS {
                break;
            }
            if !items.iter().any(|i| i.same(item)) {
                items.push(item.clone());
            }
        }
        if items.is_empty() { previous() } else { items }
    }
}

static LOADING: Mutex<Running> = Mutex::new(Running { next: 0, items: Vec::new() });

/// One item [`loading`] named, until it is given to [`loaded`].
#[must_use]
#[derive(Debug)]
pub struct Loading(u64);

/// Writes this launch's marker naming the items [`Running::pending`] gives, while holding the lock
/// on the items still loading, so two threads' writes land in the order of their changes.
fn refresh() {
    #[cfg(not(target_arch = "wasm32"))]
    marker::write(&LOADING.lock().unwrap_or_else(|e| e.into_inner()).pending());
}

/// The marker's content naming `items` (none: nothing is loading), each cut as a stored item is,
/// at most [`MAX_MARKER_ITEMS`]: the first as `item`, and all of them as `items` when there are
/// several.
#[cfg(not(target_arch = "wasm32"))]
fn marker_bytes(items: &[Item]) -> Vec<u8> {
    let items: Vec<Item> = items.iter().cloned().filter_map(Item::bounded).take(MAX_MARKER_ITEMS).collect();
    let mut v = json!({"format": MARKER_FORMAT, "version": MARKER_VERSION, "item": items.first()});
    if items.len() > 1 {
        v["items"] = json!(items);
    }
    serde_json::to_vec(&v).unwrap_or_default()
}

/// The items a marker's content names, oldest first: its `items` when it has them, else its
/// `item`; none when it names none or isn't a marker of this version.
pub fn parse_marker(bytes: &[u8]) -> Vec<Item> {
    read_marker(bytes).unwrap_or_default()
}

fn read_marker(bytes: &[u8]) -> Option<Vec<Item>> {
    if bytes.len() as u64 > MAX_MARKER_BYTES {
        return None;
    }
    let v: Value = serde_json::from_slice(bytes).ok()?;
    if v["format"] != MARKER_FORMAT || v["version"] != MARKER_VERSION {
        return None;
    }
    let item = |i: &Value| serde_json::from_value::<Item>(i.clone()).ok()?.bounded();
    let mut items: Vec<Item> = Vec::new();
    for i in v["items"].as_array().into_iter().flatten().filter(|i| i.is_object()) {
        if items.len() == MAX_MARKER_ITEMS {
            break;
        }
        if let Some(i) = item(i).filter(|i| !items.iter().any(|e| e.same(i))) {
            items.push(i);
        }
    }
    if items.is_empty() {
        items.extend(v.get("item").filter(|i| i.is_object()).and_then(item));
    }
    Some(items)
}

#[cfg(not(target_arch = "wasm32"))]
pub use marker::{begin_launch, end_launch};

/// Adds `item` to the items still loading and writes this launch's marker naming them (no marker:
/// only the list changes) → the [`Loading`] to give to [`loaded`] when it is done.
pub fn loading(item: &Item) -> Loading {
    let mut running = LOADING.lock().unwrap_or_else(|e| e.into_inner());
    let token = running.next;
    running.next = running.next.wrapping_add(1);
    running.items.push((token, item.clone()));
    #[cfg(not(target_arch = "wasm32"))]
    marker::write(&running.pending());
    Loading(token)
}

/// Removes the item `token` names from the items still loading and writes this launch's marker
/// naming the ones left; with none left, the items of [`previous`] or nothing.
pub fn loaded(token: Loading) {
    let mut running = LOADING.lock().unwrap_or_else(|e| e.into_inner());
    running.items.retain(|(t, _)| *t != token.0);
    #[cfg(not(target_arch = "wasm32"))]
    marker::write(&running.pending());
}

#[cfg(not(target_arch = "wasm32"))]
mod marker {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use super::{Item, LOADING, MAX_MARKER_BYTES, PREVIOUS, marker_bytes, parse_marker};

    /// The most marker files looked at in the folder.
    const MAX_MARKERS: usize = 100;
    const PREFIX: &str = "launch-";

    /// This launch's marker: its folder, its name and the open lock file.
    struct Current {
        dir: PathBuf,
        token: String,
        _lock: File,
    }

    static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

    fn json_path(dir: &Path, token: &str) -> PathBuf {
        dir.join(format!("{PREFIX}{token}.json"))
    }
    fn lock_path(dir: &Path, token: &str) -> PathBuf {
        dir.join(format!("{PREFIX}{token}.lock"))
    }
    fn tmp_path(dir: &Path, token: &str) -> PathBuf {
        dir.join(format!("{PREFIX}{token}.json.tmp"))
    }

    /// Is the launch `token` still running (does it hold its lock)?
    fn running(dir: &Path, token: &str) -> bool {
        let Ok(f) = File::options().read(true).write(true).open(lock_path(dir, token)) else { return false };
        match f.try_lock() {
            Ok(()) => {
                let _ = f.unlock();
                false
            }
            Err(_) => true,
        }
    }

    /// The content of `path` up to [`MAX_MARKER_BYTES`]; `None` when it can't be read or is larger.
    fn read(path: &Path) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(path).ok()?.take(MAX_MARKER_BYTES + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 <= MAX_MARKER_BYTES).then_some(bytes)
    }

    /// Starts this launch's marker in `dir` → the items a launch that is no longer running was
    /// loading when it stopped, if it was loading any (its marker is then removed, and this
    /// launch's marker names the items until [`super::forget_previous`]). A folder that can't be
    /// written leaves this launch without a marker; it still starts.
    pub fn begin_launch(dir: &Path) -> Vec<Item> {
        let mut previous = Vec::new();
        let mut tokens: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|n| Some(n.strip_prefix(PREFIX)?.strip_suffix(".json")?.to_string()))
            .collect();
        tokens.sort();
        tokens.truncate(MAX_MARKERS);
        for token in tokens {
            if running(dir, &token) {
                continue;
            }
            if previous.is_empty() {
                previous = read(&json_path(dir, &token)).as_deref().map(parse_marker).unwrap_or_default();
            }
            for path in [json_path(dir, &token), tmp_path(dir, &token), lock_path(dir, &token)] {
                let _ = std::fs::remove_file(path);
            }
        }
        *PREVIOUS.lock().unwrap_or_else(|e| e.into_inner()) = previous.clone();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        // test-lint: allow random-source it names this launch's files, and the lock tells whether the launch still runs
        let token = format!("{}-{nanos:x}", std::process::id());
        let lock = std::fs::create_dir_all(dir)
            .and_then(|()| File::options().create(true).truncate(false).read(true).write(true).open(lock_path(dir, &token)));
        if let Ok(lock) = lock.and_then(|f| f.try_lock().map(|()| f).map_err(std::io::Error::other)) {
            *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Current { dir: dir.to_path_buf(), token, _lock: lock });
            super::refresh();
        }
        previous
    }

    /// Replaces this launch's marker with one naming `items`: written to a temporary file first,
    /// then renamed over the marker, so a reader finds the old marker or the new one. A write that
    /// fails leaves the marker as it was.
    pub(super) fn write(items: &[Item]) {
        let current = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
        let Some(c) = current.as_ref() else { return };
        let tmp = tmp_path(&c.dir, &c.token);
        let _ = File::create(&tmp)
            .and_then(|mut f| f.write_all(&marker_bytes(items)).and_then(|()| f.sync_all()))
            .and_then(|()| std::fs::rename(&tmp, json_path(&c.dir, &c.token)));
    }

    /// Removes this launch's marker: the app is quitting normally. While an item is still loading
    /// ([`super::loading`] without [`super::loaded`]), the marker stays, naming the items still
    /// loading; otherwise, while the user has not chosen what to do about [`super::previous`], the
    /// marker stays, naming those, so the next launch asks.
    pub fn end_launch() {
        let running = LOADING.lock().unwrap_or_else(|e| e.into_inner());
        let pending = running.pending();
        if !pending.is_empty() {
            write(&pending);
        }
        let Some(c) = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let Current { dir, token, _lock } = c;
        drop(_lock);
        let marker = pending.is_empty().then(|| json_path(&dir, &token));
        for path in marker.into_iter().chain([tmp_path(&dir, &token), lock_path(&dir, &token)]) {
            let _ = std::fs::remove_file(path);
        }
    }

    #[cfg(test)]
    pub(super) fn path_of_current() -> Option<PathBuf> {
        CURRENT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| json_path(&c.dir, &c.token))
    }
}

/// Serializes the tests that change this module's process-wide state.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

/// Tests: the items still loading, oldest first.
#[cfg(test)]
pub(crate) fn still_loading() -> Vec<Item> {
    LOADING.lock().unwrap_or_else(|e| e.into_inner()).items.iter().map(|(_, i)| i.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Safe Mode off, no launch marker, nothing loading, pending or disabled.
    fn reset() {
        LOADING.lock().unwrap_or_else(|e| e.into_inner()).items.clear();
        end_launch();
        set_active(None);
        forget_previous();
        set_disabled(vec![]);
    }

    /// Holds [`TEST_LOCK`] for one test and resets the module's state when the test starts and when
    /// it ends, so a test that fails leaves the next one as it would find a new process.
    struct Fresh {
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    fn fresh() -> Fresh {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        Fresh { _guard: guard }
    }

    impl Drop for Fresh {
        fn drop(&mut self) {
            reset();
        }
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("vc-safe-mode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_are_bounded_and_cannot_reorder_or_hide_text() {
        assert_eq!(display_name("Good\u{202E}gnp.exe"), "Goodgnp.exe");
        assert_eq!(display_name("a\u{0007}b\nc\u{2067}d\u{200F}"), "abcd");
        let long = "x".repeat(200);
        let shown = display_name(&long);
        assert_eq!(shown.chars().count(), MAX_NAME_CHARS);
        assert!(shown.ends_with('…'));
        // The label shows the name, but the id still picks the plug-in.
        let item = Item { id: Some("org.example.a".into()), file: None, name: Some("\u{202E}evil".into()) };
        assert_eq!(item.label(), "evil");
        assert!(item.same(&Item { id: Some("org.example.a".into()), file: None, name: Some("other".into()) }));
        assert!(!item.same(&Item { id: Some("org.example.b".into()), file: None, name: Some("\u{202E}evil".into()) }));
        assert_eq!(Item::file("C:\\Plug-ins\\x.wasm").label(), "x.wasm");
    }

    /// The items the marker at `path` names.
    fn marker_at(path: &std::path::Path) -> Vec<Item> {
        std::fs::read(path).ok().as_deref().map(parse_marker).unwrap_or_default()
    }

    #[test]
    fn only_a_marker_of_this_version_names_an_item() {
        let item = Item { id: Some("org.example.x".into()), file: Some("/p/x.wasm".into()), name: None };
        assert_eq!(parse_marker(&marker_bytes(std::slice::from_ref(&item))), std::slice::from_ref(&item));
        assert_eq!(parse_marker(&marker_bytes(&[])), [], "nothing was loading");
        // A marker naming one item has no `items`, as before markers named several.
        assert!(!String::from_utf8(marker_bytes(std::slice::from_ref(&item))).unwrap().contains("\"items\""));
        for bad in [
            &b""[..],
            b"{",
            b"[]",
            br#"{"format":"vectorcraft-launch","version":2,"item":{"id":"x"}}"#,
            br#"{"format":"other","version":1,"item":{"id":"x"}}"#,
            br#"{"format":"vectorcraft-launch","version":1,"item":"x"}"#,
            br#"{"format":"vectorcraft-launch","version":1,"item":{}}"#,
            br#"{"format":"vectorcraft-launch","version":1,"item":{"id":"x""#,
        ] {
            assert_eq!(parse_marker(bad), [], "{}", String::from_utf8_lossy(bad));
        }
        let mut big =
            format!(r#"{{"format":"vectorcraft-launch","version":1,"item":{{"id":"{}"}}}}"#, "y".repeat(MAX_MARKER_BYTES as usize)).into_bytes();
        assert_eq!(parse_marker(&big), [], "larger than the limit");
        big.truncate(10);
        assert_eq!(parse_marker(&big), [], "cut short");
    }

    #[test]
    fn a_marker_names_every_item_up_to_its_limit() {
        let field = |i: usize, tag: &str| format!("{tag}{i:04}{}", "\u{1}".repeat(MAX_FIELD_CHARS));
        let items: Vec<Item> =
            (0..MAX_MARKER_ITEMS + 3).map(|i| Item { id: Some(field(i, "i")), file: Some(field(i, "f")), name: Some(field(i, "n")) }).collect();
        let bytes = marker_bytes(&items);
        assert!(bytes.len() as u64 <= MAX_MARKER_BYTES, "{} bytes", bytes.len());
        let read = parse_marker(&bytes);
        assert_eq!(read.len(), MAX_MARKER_ITEMS);
        assert!(read.iter().zip(&items).all(|(r, i)| r.same(i)), "oldest first");
        // A marker whose `items` names nothing readable falls back to its `item`.
        let x = br#"{"format":"vectorcraft-launch","version":1,"item":{"id":"x"},"items":[{},"y"]}"#;
        assert_eq!(parse_marker(x), [Item { id: Some("x".into()), ..Item::default() }]);
    }

    #[test]
    fn a_launch_that_stopped_names_its_item_and_a_running_one_does_not() {
        let _f = fresh();
        let dir = temp_dir("marker");
        // A launch that stopped while loading x: its marker without a held lock, and a stray
        // temporary file from a write it didn't finish.
        let x = Item { id: Some("org.example.x".into()), file: None, name: Some("X".into()) };
        std::fs::write(dir.join("launch-1-a.json"), marker_bytes(std::slice::from_ref(&x))).unwrap();
        std::fs::write(dir.join("launch-1-a.json.tmp"), b"{\"format\":\"vectorcr").unwrap();
        assert_eq!(begin_launch(&dir), std::slice::from_ref(&x));
        assert_eq!(previous(), std::slice::from_ref(&x));
        assert!(!dir.join("launch-1-a.json").exists() && !dir.join("launch-1-a.json.tmp").exists(), "read once");
        let mine = marker::path_of_current().unwrap();
        assert_eq!(marker_at(&mine), std::slice::from_ref(&x), "named until the user chooses");
        forget_previous();
        assert_eq!(marker_at(&mine), []);
        let token = loading(&x);
        assert_eq!(marker_at(&mine), std::slice::from_ref(&x));
        assert!(!mine.with_extension("json.tmp").exists(), "the temporary file is renamed over the marker");
        loaded(token);
        assert_eq!(marker_at(&mine), []);
        end_launch();
        assert!(!mine.exists(), "a normal quit removes the marker");
        assert_eq!(begin_launch(&dir), [], "nothing left behind");
        end_launch();
        forget_previous();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launch_that_quits_before_the_user_chooses_leaves_the_choice_to_the_next() {
        let _f = fresh();
        let dir = temp_dir("pending");
        let x = Item { id: Some("org.example.x".into()), file: None, name: Some("X".into()) };
        std::fs::write(dir.join("launch-1-a.json"), marker_bytes(std::slice::from_ref(&x))).unwrap();
        assert_eq!(begin_launch(&dir), std::slice::from_ref(&x));
        end_launch();
        assert_eq!(begin_launch(&dir), std::slice::from_ref(&x), "asked again");
        forget_previous();
        end_launch();
        assert_eq!(begin_launch(&dir), [], "once the user chose");
        end_launch();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launch_that_ends_while_a_plug_in_loads_names_it_at_the_next_launch() {
        let _f = fresh();
        let dir = temp_dir("ends-loading");
        let x = Item { id: Some("org.example.x".into()), file: None, name: Some("X".into()) };
        assert_eq!(begin_launch(&dir), []);
        let token = loading(&x);
        // A panic the app caught while x loaded: the app quits without `loaded`.
        end_launch();
        loaded(token);
        assert_eq!(begin_launch(&dir), std::slice::from_ref(&x), "the next launch asks");
        forget_previous();
        end_launch();
        assert_eq!(begin_launch(&dir), []);
        end_launch();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_marker_names_a_plug_in_still_loading_when_another_one_is_done() {
        let _f = fresh();
        let dir = temp_dir("two-loading");
        let a = Item { id: Some("org.example.a".into()), file: None, name: Some("A".into()) };
        let b = Item { id: Some("org.example.b".into()), file: None, name: Some("B".into()) };
        assert_eq!(begin_launch(&dir), []);
        let mine = marker::path_of_current().unwrap();
        // Two threads run their plug-ins' first evaluations at once.
        let ta = loading(&a);
        let tb = loading(&b);
        assert_eq!(marker_at(&mine), [a.clone(), b.clone()], "both items still loading, oldest first");
        loaded(ta);
        assert_eq!(marker_at(&mine), std::slice::from_ref(&b), "b is still loading");
        // The app stops while b loads.
        end_launch();
        loaded(tb);
        assert_eq!(begin_launch(&dir), std::slice::from_ref(&b), "the next launch offers b");
        forget_previous();
        end_launch();
        assert_eq!(begin_launch(&dir), []);
        end_launch();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launch that stops while two plug-ins load offers both at the next launch, until the user
    /// chooses, however many launches that takes.
    #[test]
    fn a_launch_that_stops_while_two_plug_ins_load_offers_both() {
        let _f = fresh();
        let dir = temp_dir("two-stopped");
        let a = Item { id: Some("org.example.a".into()), file: None, name: Some("A".into()) };
        let b = Item { id: Some("org.example.b".into()), file: None, name: Some("B".into()) };
        assert_eq!(begin_launch(&dir), []);
        let ta = loading(&a);
        let tb = loading(&b);
        // The same plug-in loading twice is named once.
        let ta2 = loading(&a);
        end_launch();
        for t in [ta, tb, ta2] {
            loaded(t);
        }
        assert_eq!(begin_launch(&dir), [a.clone(), b.clone()], "the next launch offers both");
        assert_eq!(previous(), [a.clone(), b.clone()]);
        end_launch();
        assert_eq!(begin_launch(&dir), [a.clone(), b.clone()], "asked again");
        forget_previous();
        end_launch();
        assert_eq!(begin_launch(&dir), []);
        end_launch();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_file_path_names_and_matches_its_plug_in() {
        let _f = fresh();
        let dir = temp_dir("long-path");
        // Each character written as 6 or 2 bytes, so the item is far larger in JSON than in characters.
        let long = format!("C:\\{}\\x.wasm", "\u{1}é".repeat(700));
        assert_eq!(begin_launch(&dir), []);
        let token = loading(&Item::file(long.clone()));
        end_launch();
        loaded(token);
        let stopped = begin_launch(&dir).into_iter().next().expect("the marker names the module");
        assert!(stopped.same(&Item::file(long.clone())), "the stored item matches the full path");
        disable(stopped);
        assert!(skipped(&Item::file(long.clone())), "Disable and Continue skips it");
        assert!(!skipped(&Item::file(format!("D{}", &long[1..]))), "a path that differs within the kept part is another plug-in");
        let other = long.replace("x.wasm", "y.wasm");
        assert!(!skipped(&Item::file(other.clone())), "a path that differs after the kept part is another plug-in");
        assert!(!Item::file(long.clone()).same(&Item::file(other)));
        forget_previous();
        end_launch();
        set_disabled(vec![]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_list_of_long_items_fits_the_file_the_apps_read() {
        let _f = fresh();
        let field = |i: usize, tag: &str| format!("{tag}{i:04}{}", "\u{1}".repeat(MAX_FIELD_CHARS));
        set_disabled((0..MAX_DISABLED).map(|i| Item { id: Some(field(i, "i")), file: Some(field(i, "f")), name: Some(field(i, "n")) }).collect());
        let file = disabled_file();
        assert!(file.len() as u64 <= MAX_DISABLED_FILE_BYTES, "{} bytes", file.len());
        assert_eq!(parse_disabled_file(&file).len(), MAX_DISABLED);
        // A full list has no room for one more: this launch skips it, and the caller is told.
        let late = Item::file("late.wasm");
        assert!(!disable(late.clone()));
        assert!(skipped(&late) && !disabled().contains(&late));
        assert!(disable(Item { id: Some(field(0, "i")), ..Item::default() }), "one the list has");
        set_disabled(vec![]);
    }

    /// A plug-in turned on here is removed from the file's list even when another window saved its
    /// entry with more details. A change whose save failed, one made while the file was written and
    /// one that a full list had no room for are made again at the next save.
    #[test]
    fn merging_the_saved_list_matches_plug_ins_and_keeps_unsaved_changes() {
        let _f = fresh();
        let id = |s: &str| Item { id: Some(s.into()), ..Item::default() };
        set_disabled(vec![id("x")]);
        assert!(set_enabled(&id("x"), true));
        let theirs_x = Item { id: Some("x".into()), file: Some("/p/x.wasm".into()), name: Some("X".into()) };
        let merged = merge_saved(Some(vec![theirs_x, id("y")]));
        assert_eq!(disabled(), [id("y")], "x is turned on, whatever details the other window saved");
        assert_eq!(parse_disabled_file(&merged.bytes), [id("y")]);
        saved_written(&merged);

        assert!(set_enabled(&id("a"), false));
        // Another window has turned c off.
        let _ = merge_saved(Some(vec![id("y"), id("c")]));
        // The write failed: no saved_written. The other window turns c on again.
        assert!(set_enabled(&id("b"), false));
        let merged = merge_saved(Some(vec![id("y")]));
        assert_eq!(disabled(), [id("y"), id("a"), id("b")], "a is still saved, and c stays on");
        // A change made while the file is written is made again at the next save.
        assert!(set_enabled(&id("d"), false));
        saved_written(&merged);
        let _ = merge_saved(Some(vec![id("y"), id("a"), id("b")]));
        assert_eq!(disabled(), [id("y"), id("a"), id("b"), id("d")]);
        set_disabled(vec![]);

        // Another window filled the list: the plug-in turned off here waits for room.
        let full: Vec<Item> = (0..MAX_DISABLED).map(|i| id(&format!("full{i}"))).collect();
        assert!(set_enabled(&id("e"), false));
        let merged = merge_saved(Some(full.clone()));
        assert_eq!(disabled(), full);
        saved_written(&merged);
        let _ = merge_saved(Some(full[1..].to_vec()));
        assert_eq!(disabled().last(), Some(&id("e")), "made once there is room");

        // This launch adds x's file to its entry: the file's entry for x takes it, unless another
        // window turned x on meanwhile.
        let x_file = Item { id: Some("x".into()), file: Some("/p/x.wasm".into()), name: Some("X".into()) };
        let x_entry = Item { name: None, ..x_file.clone() };
        for (theirs, expected) in [(vec![id("x"), id("y")], vec![x_entry, id("y")]), (vec![id("y")], vec![id("y")])] {
            set_disabled(vec![id("x"), id("y")]);
            assert!(disable_file_of(&x_file));
            let _ = merge_saved(Some(theirs));
            assert_eq!(disabled(), expected);
        }
    }

    /// A plug-in is turned on and the save fails, and another window has filled the list. The last
    /// of the choices that follow is the one that is saved, by whichever name the plug-in was given:
    /// a plug-in turned off that waits for room no longer waits once it is turned on.
    #[test]
    fn the_last_of_several_unsaved_choices_is_saved() {
        let _f = fresh();
        let id = |s: &str| Item { id: Some(s.into()), ..Item::default() };
        let (by_id, by_file) = (id("z"), Item::file("/p/z.wasm"));
        let entry = Item { file: by_file.file.clone(), ..by_id.clone() };
        let full: Vec<Item> = (0..MAX_DISABLED).map(|i| id(&format!("full{i}"))).collect();
        let waits = vec![id("y"), by_id.clone()];
        for (what, first, then, expected) in [
            ("off", &by_id, vec![(&by_id, false)], waits.clone()),
            ("off and on", &by_id, vec![(&by_id, false), (&by_id, true)], vec![id("y")]),
            ("off, on and off", &by_id, vec![(&by_id, false), (&by_id, true), (&by_id, false)], waits.clone()),
            ("off by its id after on by its file", &by_file, vec![(&by_id, false)], waits),
            ("off by its id and on by its file", &by_file, vec![(&by_id, false), (&by_file, true)], vec![id("y")]),
        ] {
            set_disabled(vec![entry.clone()]);
            assert!(set_enabled(first, true), "{what}");
            // The write failed: no saved_written.
            let _ = merge_saved(Some(full.clone()));
            for (item, enabled) in then {
                assert!(set_enabled(item, enabled), "{what}: replaces the choice before it");
                assert!(!set_enabled(item, enabled), "{what}: the same choice again");
            }
            let merged = merge_saved(Some(full.clone()));
            assert_eq!(disabled(), full, "{what}");
            assert_eq!(merged.complete(), expected == [id("y")], "{what}: only a plug-in turned off waits for room");
            saved_written(&merged);
            let _ = merge_saved(Some(vec![id("y")]));
            assert_eq!(disabled(), expected, "{what}: once there is room");
        }
    }

    /// An unsaved choice made by a plug-in's file is known by the id of the entry it removed too,
    /// and leaves another plug-in from the same file as it is.
    #[test]
    fn an_unsaved_choice_is_known_by_the_id_and_the_file() {
        let _f = fresh();
        let id = |s: &str| Item { id: Some(s.into()), ..Item::default() };
        let by_file = Item::file("/p/z.wasm");
        let entry = |s: &str| Item { file: by_file.file.clone(), ..id(s) };
        // Turned on again by its id, or by its id and its file, it is removed from a list that has
        // only the id.
        for again in [id("z"), entry("z")] {
            set_disabled(vec![entry("z")]);
            assert!(set_enabled(&by_file, true));
            assert_eq!(unsaved_choices(), [by_file.clone(), entry("z")]);
            assert!(!set_enabled(&again, true), "{again:?}: it is on already");
            let _ = merge_saved(Some(vec![id("z"), id("y")]));
            assert_eq!(disabled(), [id("y")], "{again:?}");
        }

        // Another window's list names it by its id: turning it off here keeps it off.
        set_disabled(vec![entry("z")]);
        assert!(set_enabled(&by_file, true));
        let _ = merge_saved(Some(vec![id("z")]));
        assert!(set_enabled(&id("z"), false));
        let _ = merge_saved(Some(vec![entry("z")]));
        assert_eq!(disabled(), [id("z")]);

        // Two plug-ins came from the file: turning z on again leaves w off.
        set_disabled(vec![entry("z"), entry("w")]);
        assert!(set_enabled(&by_file, true));
        assert!(set_enabled(&id("w"), false));
        assert!(!set_enabled(&id("z"), true));
        let _ = merge_saved(Some(vec![entry("z"), entry("w")]));
        assert_eq!(disabled(), [id("w")]);

        // The file is turned off and then z alone is turned on: w stays off.
        set_disabled(vec![entry("z"), entry("w")]);
        for (item, enabled) in [(id("z"), true), (by_file.clone(), false), (id("z"), true)] {
            assert!(set_enabled(&item, enabled));
        }
        assert_eq!(disabled(), [entry("w")]);
        let _ = merge_saved(Some(vec![entry("z"), entry("w")]));
        assert_eq!(disabled(), [entry("w")]);

        // Turning the file on turns z on too, which was turned off by its id before w was turned on.
        set_disabled(vec![entry("z"), entry("w")]);
        assert!(set_enabled(&by_file, true));
        assert!(set_enabled(&id("z"), false));
        assert!(!set_enabled(&id("w"), true));
        assert!(set_enabled(&by_file, true));
        let _ = merge_saved(Some(vec![entry("z"), entry("w")]));
        assert_eq!(disabled(), []);
    }

    #[test]
    fn a_marker_whose_launch_holds_its_lock_is_left_alone() {
        let _f = fresh();
        let dir = temp_dir("running");
        let x = Item { id: Some("org.example.x".into()), file: None, name: None };
        std::fs::write(dir.join("launch-9-b.json"), marker_bytes(std::slice::from_ref(&x))).unwrap();
        let lock = std::fs::File::create(dir.join("launch-9-b.lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(begin_launch(&dir), [], "that launch is still running");
        assert!(dir.join("launch-9-b.json").exists());
        end_launch();
        drop(lock);
        assert_eq!(begin_launch(&dir), [x], "once it stopped");
        end_launch();
        forget_previous();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enabling_takes_effect_at_the_next_launch() {
        let _f = fresh();
        let x = Item { id: Some("org.example.x".into()), file: Some("/p/x.wasm".into()), name: None };
        let y = Item::file("/p/y.wasm");
        set_disabled(vec![x.clone(), Item::default()]);
        assert_eq!(disabled(), std::slice::from_ref(&x), "an item that names nothing is dropped");
        assert!(skipped(&Item { id: Some("org.example.x".into()), ..Item::default() }));
        assert!(!skipped(&y));
        assert!(set_enabled(&x, true));
        assert!(disabled().is_empty());
        assert!(skipped(&x), "still skipped until the next launch");
        assert!(set_enabled(&y, false) && !set_enabled(&y, false));
        assert!(!skipped(&y), "turning one off waits for the next launch too");
        disable(y.clone());
        assert!(skipped(&y));
        assert_eq!(parse_disabled_file(&disabled_file()), disabled());
        assert!(parse_disabled_file(b"{\"format\":\"other\",\"version\":1,\"items\":[{\"id\":\"x\"}]}").is_empty());
        set_disabled(vec![]);
    }
}
