//! Commands a filter plug-in calls with `vc_call` ([`vectorcraft_plugins::host`]): which commands a
//! plug-in may never call ([`denied`]), the call itself ([`call`]), and the run around the calls
//! ([`transaction`]).
//!
//! A filter whose manifest's `commandAllowlist` names commands runs on the session's thread. Each
//! call it makes runs that command on the document the run is for, through [`Session::execute`] with
//! its params checked as any request's are, and sees the selection the calls before it left. The
//! calls and the filter's output are one undo step, named after the plug-in or its command; a run
//! that fails, traps, runs out of budget or is canceled, or makes a call that fails, leaves every
//! document, its selection and its history as they were.
//!
//! A plug-in never calls a command that reads or writes a file or folder, uses the clipboard,
//! changes preferences, runs a script, an action or a plug-in (a plug-in command, or an effect a
//! plug-in adds), opens, closes or switches documents, or undoes or redoes, whatever its manifest
//! lists. A command whose params name a file or folder is refused unless [`NOT_FILES`] says that
//! key names part of the document in it, and so is a call whose arguments carry such a key at any
//! depth ([`names_file`]), except inside a [`NAMED_MEMBERS`] object whose members are names;
//! a call runs with no file or folder readable or writable
//! ([`execute_confined`]). Every other command is refused too unless
//! [`reviewed::ALLOWED`] lists it, so a command added to the registry later is refused until
//! someone decides.

mod reviewed;

use std::sync::Arc;

use serde_json::Value;
use vectorcraft_plugins::host::{CALL_COMMAND_FAILED, CALL_DENIED_COMMAND, CALL_DISABLED, CALL_UNKNOWN_COMMAND, CallFailure};

use super::CommandSpec;
use crate::{EngineError, Result, Session};

/// Command ids a plug-in may never call, by their start: plug-ins, scripts and actions, files,
/// documents and links, the clipboard, preferences, the view and the app, and the undo history.
const DENIED_PREFIXES: &[&str] = &[
    "plugin.",
    "script.",
    "action.",
    "actionSet.",
    "command.",
    "prefs.",
    "help.",
    "engine.",
    "file.",
    "document.",
    "addon.document.",
    "library.",
    "links.",
    "recovery.",
    "shortcutSet.",
    "clipboard.",
    "view.",
    "print.",
    "pdf.",
    "webExport.",
    "css.",
    "assets.",
    "importMatches.",
    "edit.undo",
    "edit.redo",
    "edit.clearHistory",
    "history.",
    "edit.copy",
    "edit.cut",
    "edit.paste",
    "edit.newDocument",
    "edit.colorSettings",
    "edit.dropSelection",
    "symbol.placeFromDocument",
    "artboard.copy",
    "artboard.cut",
    "text.rescanFonts",
    // The files that came with a document.
    "text.useDocumentFonts",
    "text.documentFonts",
    "text.fontList",
    "text.spelling.",
    // Language packs: downloads into, and removals from, the font store the Craft apps share.
    "proof.",
    "colorTheme.",
    "magicWand.",
    "eyedropper.",
    "layer.pasteRemembersLayers",
    "type.systemLayout",
    "type.fractionalWidths",
    "appearance.setNewArtBasic",
    "appearance.newArt",
    "perspective.widget",
    "transparency.toggleNewMasks",
];

/// Words in a command id that name a file or the clipboard (any case): a command with one of them
/// in its id may read or write a file a plug-in can't see.
const FILE_WORDS: &[&str] = &[
    "export",
    "import",
    "save",
    "load",
    "open",
    "file",
    "folder",
    "link",
    "librar",
    "preset",
    "recover",
    "package",
    "print",
    "profile",
    "clipboard",
];

/// Param keys that name a file or a folder, each by its whole name, the folder preferences
/// `prefs.set {values}` takes included: a command that adds a key naming one adds it here. A key
/// that only ends like one (`alignToPath`, `linksFolder`, `sortPaths`) names none, nor do `folders`
/// (how an export groups its files) and `url` (a web link).
const FILE_KEYS: &[&str] = &[
    "path",
    "paths",
    "file",
    "files",
    "folder",
    "dir",
    "directory",
    "destinationFolder",
    "sourceFolder",
    "diffPath",
    "errorLogPath",
    "xrefPaths",
    "fontsFolder",
    "pluginsFolder",
    "recoveryFolder",
    "templatesFolder",
];

/// The keys in [`FILE_KEYS`] that name a folder.
const FOLDER_KEYS: &[&str] =
    &["folder", "dir", "directory", "destinationFolder", "sourceFolder", "fontsFolder", "pluginsFolder", "recoveryFolder", "templatesFolder"];

/// What a param key that names a place on disk names there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    /// A file (or a list of files).
    File,
    /// A folder (or a list of folders).
    Folder,
}

/// What `key` names on disk when a command takes it ([`FILE_KEYS`]), or `None` when it never
/// names a file or a folder.
pub fn key_location(key: &str) -> Option<Location> {
    if FOLDER_KEYS.contains(&key) {
        Some(Location::Folder)
    } else if FILE_KEYS.contains(&key) {
        Some(Location::File)
    } else {
        None
    }
}

/// What `key` names on disk in command `spec`: [`key_location`], or `None` when [`NOT_FILES`]
/// names it for `spec` (it names part of the document there).
pub fn location_in(spec: &CommandSpec, key: &str) -> Option<Location> {
    ParamsPlace::top(Some(spec)).member(key, None).1
}

/// A place in the params of a command. What a key names on disk depends on the command and on the
/// keys above it: [`key_location`], less a key [`NOT_FILES`] names for the command at the top of its
/// params and one at the end of a [`NESTED_NOT_FILES`] key list. Inside a [`NAMED_MEMBERS`] object,
/// members are names and nothing below them is a param. Inside a [`NAMED_FILES`] object, members are
/// names too, and each holds a file. A walk of params starts at [`ParamsPlace::top`] and goes down
/// with [`ParamsPlace::member`] and [`ParamsPlace::item`].
#[derive(Clone, Copy, Debug)]
pub struct ParamsPlace {
    /// The command whose params these are; `None` for a command that isn't known.
    command: Option<&'static str>,
    /// Whether this is the top of the params.
    top: bool,
    /// The keys of a [`NESTED_NOT_FILES`] list still to follow below this place.
    trail: Option<&'static [&'static str]>,
    /// Whether this is inside a [`NAMED_MEMBERS`] object, where no key is a param.
    data: bool,
    /// Whether this is inside a [`NAMED_FILES`] object, where every member holds a file.
    files: bool,
}

impl ParamsPlace {
    /// The top of the params of `spec`, or of a command that isn't known (`None`), where every key in
    /// [`FILE_KEYS`] names a file or a folder.
    pub fn top(spec: Option<&CommandSpec>) -> ParamsPlace {
        ParamsPlace { command: spec.map(|s| s.id), top: true, trail: None, data: false, files: false }
    }

    /// The top of the params of the command with id `id` ([`ParamsPlace::top`]).
    pub fn of(id: &str) -> ParamsPlace {
        ParamsPlace::top(super::find_command(id))
    }

    /// The top of the params of the command that object `fields` calls, when it is a call
    /// (`{command | id: <command id>, params}`, as a `command.batch` step or a control request is):
    /// the place of its `params` member ([`ParamsPlace::member`]).
    pub fn carried(fields: &serde_json::Map<String, Value>) -> Option<ParamsPlace> {
        if !fields.contains_key("params") {
            return None;
        }
        let id = fields.get("command").or_else(|| fields.get("id")).and_then(Value::as_str)?;
        super::find_command(id).map(|spec| ParamsPlace::top(Some(spec)))
    }

    /// The top of the params of the command that array `items` records, when it is a recorded step
    /// (`[command id, params]`): the place of its item 1 ([`ParamsPlace::item`]).
    pub fn step(items: &[Value]) -> Option<ParamsPlace> {
        match items {
            [Value::String(id), Value::Object(_)] => super::find_command(id).map(|spec| ParamsPlace::top(Some(spec))),
            _ => None,
        }
    }

    /// The place of member `key` of an object here, with what `key` names on disk there. `carried` is
    /// [`ParamsPlace::carried`] of that object: its `params` member is then the top of that command's
    /// params, and names no file. Inside a [`NAMED_MEMBERS`] object, every member and everything
    /// below it names no file, even when it looks like a call. Inside a [`NAMED_FILES`] object, every
    /// member and everything below it names a file, whatever its key.
    pub fn member(self, key: &str, carried: Option<ParamsPlace>) -> (ParamsPlace, Option<Location>) {
        if self.data {
            return (self, None);
        }
        if self.files {
            return (self, Some(Location::File));
        }
        if key == "params"
            && let Some(inner) = carried
        {
            return (inner, None);
        }
        let rest = if self.top {
            let id = self.command;
            NESTED_NOT_FILES.iter().find(|(c, keys)| Some(*c) == id && keys.first() == Some(&key)).map(|(_, keys)| keys.get(1..).unwrap_or_default())
        } else {
            self.trail.filter(|keys| keys.first() == Some(&key)).map(|keys| keys.get(1..).unwrap_or_default())
        };
        let document = (self.top && self.command.is_some_and(|id| NOT_FILES.contains(&(id, key)))) || rest.is_some_and(<[&str]>::is_empty);
        let place = ParamsPlace {
            command: self.command,
            top: false,
            trail: rest.filter(|keys| !keys.is_empty()),
            data: self.top && self.command.is_some_and(|id| NAMED_MEMBERS.contains(&(id, key))),
            files: !document && NAMED_FILES.contains(&key),
        };
        (place, if document { None } else { key_location(key) })
    }

    /// Whether this is inside a [`NAMED_FILES`] object, whose files a command reads and never writes.
    pub fn holds_named_files(self) -> bool {
        self.files
    }

    /// Whether this is inside a [`NAMED_MEMBERS`] or a [`NAMED_FILES`] object, whose keys are names and
    /// never params.
    pub fn holds_names(self) -> bool {
        self.data || self.files
    }

    /// Whether the command here takes a web link as well as a file in its param `key` ([`FILES_OR_LINKS`]).
    pub fn takes_web_link(self, key: &str) -> bool {
        self.top && self.command.is_some_and(|id| FILES_OR_LINKS.contains(&(id, key)))
    }

    /// The place of item `index` of an array here. `step` is [`ParamsPlace::step`] of that array: its
    /// item 1 is then the top of that command's params, except inside a [`NAMED_MEMBERS`] or a
    /// [`NAMED_FILES`] object.
    pub fn item(self, index: usize, step: Option<ParamsPlace>) -> ParamsPlace {
        if self.data || self.files {
            return self;
        }
        match step {
            Some(inner) if index == 1 => inner,
            _ => ParamsPlace { command: self.command, top: false, trail: None, data: false, files: false },
        }
    }
}

/// The param keys of `spec` that name a file or a folder, with what they name: the keys in
/// [`FILE_KEYS`] that its params description names ([`super::params::doc_keys`]), with those of the
/// commands its `…` entries name ([`super::params::takes_key`]), and its schema's params, less those
/// [`NOT_FILES`] names for it. Sorted, each key once.
pub fn location_keys(spec: &CommandSpec) -> Vec<(&'static str, Location)> {
    let described = super::params::doc_keys(spec.params).map(|p| p.keys).unwrap_or_default();
    let in_schema = spec.schema.map(|s| s.params.iter().map(|p| p.name)).into_iter().flatten();
    let taken = FILE_KEYS.iter().copied().filter(|k| super::params::takes_key(spec.params, k));
    let mut keys: Vec<(&'static str, Location)> =
        described.into_iter().chain(in_schema).chain(taken).filter_map(|k| Some((k, location_in(spec, k)?))).collect();
    keys.sort_unstable_by_key(|(k, _)| *k);
    keys.dedup();
    keys
}

/// Commands and the param of theirs, a key in [`FILE_KEYS`], that names part of the document (a path
/// of its art, a setting or an attribute it stores), not a file. Each names a param the command
/// takes ([`takes_param`]).
pub(crate) const NOT_FILES: &[(&str, &str)] = &[
    ("text.createInPath", "path"),
    ("symbol.instance.setAppearance", "path"),
    ("symbol.instance.selectPart", "path"),
    ("symbol.replace", "path"),
    ("object.objectsOnPath.attach", "path"),
];

/// Commands and the keys from the top of their params down to a key in [`FILE_KEYS`] that, there,
/// names part of the document, not a file: a custom arrowhead's outline in `stroke.set`, and the
/// path fidelity setting (0 to 100) of Image Trace's tracing settings. The first key of each is a
/// param the command takes ([`takes_param`]).
const NESTED_NOT_FILES: &[(&str, &[&str])] = &[
    ("stroke.set", &["startArrow", "Custom", "path"]),
    ("stroke.set", &["endArrow", "Custom", "path"]),
    ("imageTrace.make", &["params", "paths"]),
    ("imageTrace.make", &["savedPreset", "paths"]),
    ("imageTrace.makeAndExpand", &["params", "paths"]),
    ("imageTrace.makeAndExpand", &["savedPreset", "paths"]),
];

/// Commands and the object param of theirs whose members are names, not param keys: variable
/// names in a data set's values. Nothing below those members is a param, including an image
/// variable's path string; the call still runs with no file access ([`execute_confined`]). Each
/// key is a param the command takes ([`takes_param`]).
const NAMED_MEMBERS: &[(&str, &str)] = &[("dataset.new", "values"), ("dataset.set", "values")];

/// The keys in [`FILE_KEYS`] whose object holds files by name: a member's key is a name, not a param
/// key, and its value is the path of a file the command reads. `dxf.xrefPaths` gives the files of a
/// drawing's external references by the names of the references.
const NAMED_FILES: &[&str] = &["xrefPaths"];

/// Commands and the param of theirs, a key in [`FILE_KEYS`], that takes a file's path or a web link: a
/// JavaScript file a document links. Each key is a param the command takes ([`takes_param`]).
const FILES_OR_LINKS: &[(&str, &str)] = &[("svgInteractivity.addFile", "file"), ("svgInteractivity.removeFile", "file")];

/// Does `spec` take `key` as a param: its params description names it as one of its keys, or one
/// of the commands its `…` entries name does ([`super::params::accepted_keys`]), or its schema has
/// it? When the description doesn't say which keys it takes, any `key:` in its text counts
/// ([`names_key`]). A word in its prose, in a nested object or in its result isn't a param.
fn takes_param(spec: &CommandSpec, key: &str) -> bool {
    spec.schema.is_some_and(|s| s.params.iter().any(|p| p.name == key)) || described_param(spec.params, key)
}

/// [`takes_param`] for the params description `doc` alone.
fn described_param(doc: &'static str, key: &str) -> bool {
    match super::params::accepted_keys(doc) {
        Some(keys) => keys.contains(&key),
        None => names_key(doc, key) || super::params::takes_key(doc, key),
    }
}

/// Is command id `id` one a plug-in may never call, from its id alone ([`DENIED_PREFIXES`],
/// [`FILE_WORDS`])?
fn denied_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    DENIED_PREFIXES.iter().any(|p| id.starts_with(p)) || FILE_WORDS.iter().any(|w| lower.contains(w))
}

/// Why a plug-in may never call `spec`, or `None` when it may (when its manifest lists it): its id
/// or a file key ([`denied_by_rule`]), [`reviewed::DENIED`], or no place in [`reviewed::ALLOWED`].
pub(crate) fn denied(spec: &CommandSpec) -> Option<&'static str> {
    if let Some(why) = denied_by_rule(spec) {
        return Some(why);
    }
    if reviewed::DENIED.binary_search(&spec.id).is_ok() {
        return Some("reviewed");
    }
    if reviewed::ALLOWED.binary_search(&spec.id).is_err() {
        return Some("not reviewed");
    }
    None
}

/// Why a plug-in may never call `spec` from its id ([`denied_id`]) or its params (a param in
/// [`FILE_KEYS`], [`takes_param`], that [`NOT_FILES`] doesn't name for it), or `None`.
fn denied_by_rule(spec: &CommandSpec) -> Option<&'static str> {
    let id = spec.id;
    if denied_id(id) {
        return Some("id");
    }
    if FILE_KEYS.iter().any(|k| !NOT_FILES.contains(&(id, *k)) && takes_param(spec, k)) {
        return Some("file key");
    }
    None
}

/// The ids `m`'s `commandAllowlist` names that no command has (a later version may add them; a
/// call of one fails), and those a plug-in may never call ([`denied`]).
pub(crate) fn check_allowlist(m: &vectorcraft_plugins::Manifest) -> (Vec<&str>, Vec<&str>) {
    let (mut unknown, mut refused) = (Vec::new(), Vec::new());
    for id in &m.command_allowlist {
        match super::find_command(id) {
            Some(spec) if denied(spec).is_some() => refused.push(id.as_str()),
            Some(_) => {}
            None if denied_id(id) => refused.push(id.as_str()),
            None => unknown.push(id.as_str()),
        }
    }
    (unknown, refused)
}

/// Why panel `m` may not have command `id` run with `args` in answer to one of its events
/// (`plugin.panelEvent`), or `None` when it may: its `commandAllowlist` names the command, a
/// plug-in may call it with `args` ([`refuses`]), as for a filter's call ([`call`]).
pub(crate) fn panel_refuses(m: &vectorcraft_plugins::Manifest, id: &str, args: &Value) -> Option<&'static str> {
    if !m.allows_call(id) {
        return Some("its manifest's `commandAllowlist` doesn't list it");
    }
    match super::find_command(id) {
        None => Some("no command has that id"),
        Some(spec) if refuses(spec, args) => Some("a plug-in may not call it"),
        Some(_) => None,
    }
}

/// May a plug-in not call `spec` with `args`: never ([`denied`]), or because `args` name a plug-in
/// ([`names_plugin`]) or a file or folder ([`names_file`]), or change a library of the app, as the
/// `library.` commands do ([`super::library::writes_library`])?
fn refuses(spec: &CommandSpec, args: &Value) -> bool {
    // A path grant does not authorize creating persistent constraints through a Pen hint.
    denied(spec).is_some()
        || (spec.id.starts_with("path.") && args.get("penRelation").is_some())
        || names_plugin(spec.id, args)
        || names_file(spec.id, args)
        || super::library::writes_library(spec.id, args)
}

/// Does params text `text` name the key `key`: `key:` or `key?:`, not as the end of a longer word?
pub(crate) fn names_key(text: &str, key: &str) -> bool {
    text.match_indices(key).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = &text[at + key.len()..];
        before.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.')) && (after.starts_with(':') || after.starts_with("?:"))
    })
}

/// Does `args`, the arguments of a call of command `id`, carry a key that names a file or a folder at
/// any depth (in objects and in arrays, [`ParamsPlace`]), such as an effect's `textureImage.path`?
/// Only a key [`NOT_FILES`] names for `id`, at the top level, and one at the end of a
/// [`NESTED_NOT_FILES`] key list for `id`, aren't counted, nor is any key inside a [`NAMED_MEMBERS`]
/// object. A call or a recorded step inside `args`
/// is read as part of `id`'s arguments, not as the command it names. The walk keeps its own stack,
/// so deep arguments can't overflow the thread's.
fn names_file(id: &str, args: &Value) -> bool {
    let mut stack: Vec<(&Value, ParamsPlace)> = vec![(args, ParamsPlace::of(id))];
    while let Some((v, place)) = stack.pop() {
        match v {
            Value::Array(a) => stack.extend(a.iter().enumerate().map(|(i, x)| (x, place.item(i, None)))),
            Value::Object(o) => {
                for (k, x) in o {
                    let (below, location) = place.member(k, None);
                    if location.is_some() {
                        return true;
                    }
                    stack.push((x, below));
                }
            }
            _ => {}
        }
    }
    false
}

/// Param keys whose value names an effect or a command (`id` is `effect.apply`'s other name for
/// `effect`).
const PLUGIN_KEYS: &[&str] = &["effect", "effects", "id", "command", "commands"];

/// Does `args`, the arguments of a call of command `id`, name a plug-in anywhere: an effect or a
/// command ([`PLUGIN_KEYS`]) whose id starts with `plugin.`, at any depth? A call that does is
/// refused, so a plug-in never runs another, or itself. Other strings, such as text, may start with
/// `plugin.`, and so may anything inside a [`NAMED_MEMBERS`] object, whose members are names
/// ([`ParamsPlace`]).
fn names_plugin(id: &str, args: &Value) -> bool {
    let mut stack: Vec<(&Value, ParamsPlace, bool)> = vec![(args, ParamsPlace::of(id), false)];
    while let Some((v, place, named)) = stack.pop() {
        if place.data {
            continue;
        }
        match v {
            Value::String(s) if named && s.starts_with(vectorcraft_plugins::PREFIX) => return true,
            Value::Array(a) => stack.extend(a.iter().enumerate().map(|(i, x)| (x, place.item(i, None), named))),
            Value::Object(o) => stack.extend(o.iter().map(|(k, x)| (x, place.member(k, None).0, PLUGIN_KEYS.contains(&k.as_str())))),
            _ => {}
        }
    }
    false
}

/// Commits an edit in progress in the active document (not a preview's), as [`transaction`] does →
/// whether that changed the document or its selection. A run that calls commands is prepared again
/// then, so its input is the document its calls change.
pub(crate) fn settle(s: &mut Session) -> Result<bool> {
    if s.previewing {
        return Ok(false);
    }
    let Some(before) = s.active().map(|d| (d.doc.clone(), d.selection.clone())) else { return Ok(false) };
    super::edit::settle_interaction(s)?;
    Ok(s.active().is_none_or(|d| !Arc::ptr_eq(&before.0, &d.doc) || before.1 != d.selection))
}

/// What a run that makes command calls keeps fixed: the document it runs in, the documents open,
/// whether an interaction holds its changes (its own, or a preview's), and whether the plug-in may
/// read and change the document.
pub(crate) struct Calls {
    document: Option<u64>,
    open: Vec<u64>,
    interaction: bool,
    may_read: bool,
    may_write: bool,
}

impl Calls {
    /// The run's fixed state in `s` as it is now; `may_read` and `may_write` are whether it has
    /// `doc.read` and `doc.write`.
    pub(crate) fn of(s: &Session, may_read: bool, may_write: bool) -> Calls {
        let (document, open) = (s.active().map(|d| d.uid), s.docs.iter().map(|d| d.uid).collect());
        Calls { document, open, interaction: s.in_interaction(), may_read, may_write }
    }

    /// Is `s` still as the run needs it: the same documents open, the same one active and the
    /// interaction holding the run's changes still open?
    pub(crate) fn kept(&self, s: &Session) -> bool {
        s.active().map(|d| d.uid) == self.document
            && s.docs.iter().map(|d| d.uid).eq(self.open.iter().copied())
            && (!self.interaction || s.in_interaction())
    }
}

/// Makes plug-in call `id` with `args` in `s` → its result, or why it didn't run or failed. A
/// command a plug-in may not call with these args ([`refuses`]), one that changes which documents
/// are open or active or ends the run's edit, and one that changes the document for a plug-in
/// without `doc.write` are refused, and so is every call of a plug-in without `doc.read`: a
/// command's result describes the document.
pub(crate) fn call(s: &mut Session, run: &Calls, id: &str, args: &Value) -> std::result::Result<Value, CallFailure> {
    let refused = || CallFailure { code: CALL_DENIED_COMMAND, why: EngineError::Other("a plug-in may not call this command".into()).to_string() };
    if !run.may_read {
        return Err(refused());
    }
    let Some(spec) = super::find_command(id) else {
        return Err(CallFailure { code: CALL_UNKNOWN_COMMAND, why: super::params::unknown_command(id).to_string() });
    };
    if refuses(spec, args) {
        return Err(refused());
    }
    let before = s.active().map(|d| d.doc.clone());
    let r = execute_confined(s, id, args);
    let value = match r {
        Ok(v) => v,
        Err(e @ EngineError::Disabled(..)) => return Err(CallFailure { code: CALL_DISABLED, why: e.to_string() }),
        Err(e) => return Err(CallFailure { code: CALL_COMMAND_FAILED, why: e.to_string() }),
    };
    let changed = before.is_some_and(|b| s.active().is_some_and(|d| !Arc::ptr_eq(&b, &d.doc)));
    if !run.kept(s) || (changed && !run.may_write) {
        return Err(refused());
    }
    Ok(value)
}

/// The commands a plug-in's event handler may call ([`event_call`]), in order: each one only reads
/// the document and returns what it found. Every other command is refused before it runs.
pub(crate) const EVENT_READS: &[&str] = &[
    "dataset.list",
    "graphicStyle.list",
    "guide.list",
    "image.info",
    "object.blend.info",
    "swatch.list",
    "symbol.list",
    "text.getRange",
    "transparency.info",
    "variable.list",
];

/// Makes call `id` with `args` from a plug-in's handler of event `event` ([`crate::plugin_events`])
/// as [`call`] does, for a command in [`EVENT_READS`]; any other command is refused before it runs,
/// with an error that names the event. The call runs inside [`read_only`]: every document and the
/// session state the commands a plug-in may call change go back to how they were afterwards, and a
/// call that changed a document, its selection, current layer or layer rows, or which document is
/// active, is refused.
pub(crate) fn event_call(s: &mut Session, run: &Calls, event: &str, id: &str, args: &Value) -> std::result::Result<Value, CallFailure> {
    if super::find_command(id).is_none() {
        return Err(CallFailure { code: CALL_UNKNOWN_COMMAND, why: super::params::unknown_command(id).to_string() });
    }
    if !EVENT_READS.contains(&id) {
        return Err(CallFailure { code: CALL_DENIED_COMMAND, why: format!("a {event} handler only reads: `{id}` is not a command it may call") });
    }
    let (r, changed) = read_only(s, |s| call(s, run, id, args));
    if changed {
        return Err(CallFailure { code: CALL_DENIED_COMMAND, why: format!("a {event} handler only reads: `{id}` changed the document") });
    }
    r
}

/// Runs `f` and then puts every open document (its art, selection, current layer, rows and
/// history), which document is active and the session state the commands a plug-in may call change
/// ([`Saved`]) back to how they were → `f`'s result, and whether `f` changed a document, its
/// selection, current layer or layer rows, opened or closed one, or changed which one is active.
/// A document `f` changed is given a newer revision, so it redraws.
fn read_only<R>(s: &mut Session, f: impl FnOnce(&mut Session) -> R) -> (R, bool) {
    let saved = Saved::of(s);
    let pending_paint = s.pending_paint.clone();
    let start = s.docs.clone();
    let active = s.active;
    // A panic in `f` still puts everything back before it carries on.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(s)));
    let now = std::mem::replace(&mut s.docs, start);
    let mut changed = s.active != active || now.len() != s.docs.len();
    for st in &mut s.docs {
        let Some(n) = now.iter().find(|d| d.uid == st.uid) else {
            changed = true;
            continue;
        };
        if n.revision != st.revision
            || !Arc::ptr_eq(&n.doc, &st.doc)
            || n.selection != st.selection
            || n.active_layer != st.active_layer
            || n.layer_rows != st.layer_rows
        {
            st.revision = st.revision.max(n.revision).saturating_add(1);
            changed = true;
        }
    }
    s.active = active;
    saved.restore(s);
    s.pending_paint = pending_paint;
    if changed {
        s.sync_front_profiles();
    }
    match r {
        Ok(r) => (r, changed),
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Runs command `id` with `args` in `s` with no file or folder readable or writable: every path the
/// command reaches through the checked file access ([`crate::file_access`]) is refused, whatever
/// param carries it.
fn execute_confined(s: &mut Session, id: &str, args: &Value) -> Result<Value> {
    crate::file_access::confine(Some(&crate::file_access::AutomationRoots::none()), || s.execute(id, args))
}

/// Runs `f`, a plug-in run that makes command calls, as one undo step named `label` in the active
/// document: the commands it calls and the output it applies change the document inside one
/// interaction, which is kept when `f` succeeds. When `f` fails, every document goes back to how it
/// was (its art, selection, interaction and history), and so does the session state the commands a
/// plug-in may call change ([`Saved`]). During a preview the preview's own interaction holds the
/// changes. A trace handed in for the next Image Trace is set aside while `f` runs, so a call
/// traces anew, and handed back after; the next Image Trace still checks it was made of its inputs.
pub(crate) fn transaction(s: &mut Session, label: &str, f: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    let t = Transaction::begin(s, label)?;
    let r = f(s);
    t.end(s, r)
}

/// A [`transaction`] that stays open between calls: [`Transaction::begin`] starts it, and
/// [`Transaction::end`] keeps or undoes what was done meanwhile. A run of a plug-in that calls
/// commands from the web build's plug-in worker holds one while it waits for the worker.
pub(crate) struct Transaction {
    own: bool,
    saved: Saved,
    start: Vec<crate::DocState>,
    active: Option<usize>,
    trace: Option<super::Traced>,
}

impl Transaction {
    /// Starts one undo step named `label` in the active document, as [`transaction`] does before it
    /// runs its function.
    pub(crate) fn begin(s: &mut Session, label: &str) -> Result<Transaction> {
        if s.active().is_some() && !s.previewing {
            super::edit::settle_interaction(s)?;
        }
        let own = s.active().is_some() && !s.previewing && !s.in_interaction();
        if own {
            s.begin_interaction(label)?;
        }
        let saved = Saved::of(s);
        let start = s.docs.clone();
        let active = s.active;
        let trace = s.trace_hand_off.take();
        Ok(Transaction { own, saved, start, active, trace })
    }

    /// Ends it with `r`, what was done in it: kept as one undo step when it succeeded, else every
    /// document and the session state go back to how they were when it began → `r`.
    pub(crate) fn end(self, s: &mut Session, r: Result<Value>) -> Result<Value> {
        let Transaction { own, saved, start, active, trace } = self;
        s.trace_hand_off = trace;
        match r {
            Ok(v) => {
                if own
                    && let Some(st) = s.active_mut()
                    && let Some(mut it) = st.interaction.take()
                {
                    let changed = !Arc::ptr_eq(&it.doc, &st.doc);
                    let repeater_last = it.repeater_last.take();
                    st.keep_interaction(it);
                    if changed && repeater_last.is_some() {
                        s.repeater_last = repeater_last;
                    }
                }
                Ok(v)
            }
            Err(e) => {
                let open = std::mem::replace(&mut s.docs, start);
                for st in &mut s.docs {
                    // Past the newest revision the document reached, so the restored one redraws. A
                    // document the transaction left as it was keeps its revision, so a run made
                    // away from the session on it still applies. Putting back an older snapshot, or
                    // reopening a document the calls closed, counts as a rollback: an object the calls
                    // made can lose its node ID to a new one. The count never goes below the highest
                    // one the document reached.
                    let reached: Vec<_> = open.iter().filter(|d| d.uid == st.uid).collect();
                    let unchanged = !reached.is_empty() && reached.iter().all(|d| d.revision == st.revision && d.selection == st.selection);
                    if !unchanged {
                        let newest = reached.iter().map(|d| d.revision).max().unwrap_or(st.revision);
                        st.revision = newest.max(st.revision).saturating_add(1);
                    }
                    let rollbacks = reached.iter().map(|d| d.rollbacks).max().unwrap_or(st.rollbacks);
                    st.rollbacks = rollbacks.max(st.rollbacks);
                    if reached.is_empty() || reached.iter().any(|d| !Arc::ptr_eq(&d.doc, &st.doc)) {
                        st.rollbacks = st.rollbacks.saturating_add(1);
                    }
                    crate::deselect_hidden(&s.menu, &st.doc, &mut st.selection);
                }
                s.active = active;
                if own && let Some(st) = s.active_mut() {
                    st.interaction = None;
                }
                saved.restore(s);
                s.sync_front_profiles();
                Err(e)
            }
        }
    }
}

/// The session state outside the documents that a command a plug-in may call changes: the paint
/// defaults and the colors it remembers, the drawing mode, the clipboard, the undo group, the
/// preferences and menu checks, the selected gradient stop, mesh point and Appearance item, and the
/// options a command keeps for its next run. [`transaction`] puts it back when a run fails, and so
/// does `plugin.panelEvent` when the commands a panel answered with fail.
pub(crate) struct Saved {
    swatch_renames: crate::swatch_state::Notifications,
    paint: crate::PaintDefaults,
    fill_active: bool,
    draw_mode: crate::DrawMode,
    draw_inside: Option<vectorcraft_doc::NodeId>,
    draw_mode_picks: u64,
    clipboard: crate::Clipboard,
    clipboard_copied: bool,
    copies: u64,
    untitled_counter: u32,
    explicit_undo_group: Option<Option<String>>,
    prefs: crate::Prefs,
    deleted_export_presets: std::collections::BTreeSet<String>,
    menu: super::menucmds::MenuState,
    gradient_stop: Option<(usize, super::gradient::StopOwner)>,
    gradient_mid: Option<(usize, super::gradient::StopOwner)>,
    freeform_point: Option<(usize, super::gradient::StopOwner)>,
    active_appearance_item: Option<super::appearance::ActiveItem>,
    eyedropper_sample: Option<Arc<vectorcraft_doc::Node>>,
    last_solid: vectorcraft_color::Color,
    last_gradient: vectorcraft_color::GradientPaint,
    recent_colors: Vec<vectorcraft_color::Color>,
    recent_urls: Vec<String>,
    global_edit_options: super::globaledit::Options,
    select_similar: &'static str,
    envelope_defaults: Option<(vectorcraft_doc::live::EnvelopeOptions, f64)>,
    repeater_last: Option<super::repeater::last::LastRepeater>,
}

impl Saved {
    pub(crate) fn of(s: &Session) -> Saved {
        Saved {
            swatch_renames: s.swatch_renames.clone(),
            paint: s.paint.clone(),
            fill_active: s.fill_active,
            draw_mode: s.draw_mode,
            draw_inside: s.draw_inside,
            draw_mode_picks: s.draw_mode_picks,
            clipboard: s.clipboard.clone(),
            clipboard_copied: s.clipboard_copied,
            copies: s.copies,
            untitled_counter: s.untitled_counter,
            explicit_undo_group: s.explicit_undo_group.clone(),
            prefs: s.prefs.clone(),
            deleted_export_presets: s.deleted_export_presets.clone(),
            menu: s.menu.clone(),
            gradient_stop: s.gradient_stop,
            gradient_mid: s.gradient_mid,
            freeform_point: s.freeform_point,
            active_appearance_item: s.active_appearance_item.clone(),
            eyedropper_sample: s.eyedropper_sample.clone(),
            last_solid: s.last_solid,
            last_gradient: s.last_gradient.clone(),
            recent_colors: s.recent_colors.clone(),
            recent_urls: s.recent_urls.clone(),
            global_edit_options: s.global_edit_options.clone(),
            select_similar: s.select_similar,
            envelope_defaults: s.envelope_defaults,
            repeater_last: s.repeater_last.clone(),
        }
    }

    pub(crate) fn restore(self, s: &mut Session) {
        s.swatch_renames = self.swatch_renames;
        s.paint = self.paint;
        s.fill_active = self.fill_active;
        s.draw_mode = self.draw_mode;
        s.draw_inside = self.draw_inside;
        s.draw_mode_picks = self.draw_mode_picks;
        s.clipboard = self.clipboard;
        s.clipboard_copied = self.clipboard_copied;
        s.copies = self.copies;
        s.untitled_counter = self.untitled_counter;
        s.explicit_undo_group = self.explicit_undo_group;
        if self.prefs.trim_inner_stroke_lobes != s.prefs.trim_inner_stroke_lobes {
            vectorcraft_render::effects::stroke::set_trim_inner_lobes(self.prefs.trim_inner_stroke_lobes);
        }
        s.prefs = self.prefs;
        s.deleted_export_presets = self.deleted_export_presets;
        s.menu = self.menu;
        s.gradient_stop = self.gradient_stop;
        s.gradient_mid = self.gradient_mid;
        s.freeform_point = self.freeform_point;
        s.active_appearance_item = self.active_appearance_item;
        s.eyedropper_sample = self.eyedropper_sample;
        s.last_solid = self.last_solid;
        s.last_gradient = self.last_gradient;
        s.recent_colors = self.recent_colors;
        s.recent_urls = self.recent_urls;
        s.global_edit_options = self.global_edit_options;
        s.select_similar = self.select_similar;
        s.envelope_defaults = self.envelope_defaults;
        s.repeater_last = self.repeater_last;
        s.pending_paint = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command in the registry is sorted: the ones a plug-in may call take no file, folder,
    /// clipboard, preference or script param, and the known file, document, script and history
    /// commands are refused. Each [`NOT_FILES`], [`FILES_OR_LINKS`] or [`NAMED_MEMBERS`] key, and the
    /// first key of each [`NESTED_NOT_FILES`] list, is a param its command takes, not a word in its
    /// description's prose or result.
    #[test]
    fn every_command_is_sorted() {
        let specs = crate::cmd::command_specs();
        for id in [
            "document.save",
            "file.revert",
            "document.serialize",
            "links.update",
            "graphicStyle.libraries",
            "symbol.libraries",
            "brush.libraries",
            "text.findFontFiles",
            "plugin.run",
            "plugin.install",
            "command.batch",
            "edit.undo",
            "edit.redo",
            "edit.copy",
            "edit.paste",
            "object.repeater.tool",
            "prefs.set",
            "select.clearSizeReference",
            "select.markSizeReference",
            "stroke.arrowheads.list",
        ] {
            let Some(spec) = crate::cmd::find_command(id) else { panic!("no command {id}") };
            assert!(denied(spec).is_some(), "{id} is allowed");
        }
        for id in [
            "select.all",
            "object.transform",
            "path.reverse",
            "symbol.instance.selectPart",
            "object.setLiveShape",
            "object.maskImage",
            "imageTrace.make",
            "svgInteractivity.info",
            "addon.cleanup.rejoin",
        ] {
            let Some(spec) = crate::cmd::find_command(id) else { panic!("no command {id}") };
            assert_eq!(denied(spec), None, "{id} is refused");
        }
        let Some(options) = crate::cmd::find_command("object.pathfinder.options") else { panic!("no command object.pathfinder.options") };
        assert_eq!(denied(options), Some("reviewed"));
        let real = |id: &str, key: &str| {
            let Some(spec) = crate::cmd::find_command(id) else { panic!("no command {id}") };
            let in_schema = spec.schema.is_some_and(|s| s.params.iter().any(|p| p.name == key));
            let Some(described) = crate::cmd::params::accepted_keys(spec.params) else {
                panic!("{id}: its params description doesn't say which keys it takes")
            };
            in_schema || described.contains(&key)
        };
        for (id, key) in NOT_FILES.iter().chain(FILES_OR_LINKS) {
            assert!(FILE_KEYS.contains(key), "{id} `{key}` isn't a file key");
            assert!(real(id, key), "{id} has no `{key}` param");
        }
        for (id, key) in NAMED_MEMBERS {
            assert!(real(id, key), "{id} has no `{key}` param");
        }
        for (id, keys) in NESTED_NOT_FILES {
            let (Some(first), Some(last)) = (keys.first(), keys.last()) else { panic!("{id}: an empty key list") };
            assert!(FILE_KEYS.contains(last), "{id} {keys:?} doesn't end at a file key");
            assert!(real(id, first), "{id} has no `{first}` param");
        }
        let leaks: Vec<&str> = specs
            .iter()
            .filter(|c| denied(c).is_none())
            .filter(|c| {
                let lower = c.id.to_ascii_lowercase();
                FILE_WORDS.iter().any(|w| lower.contains(w))
                    || FILE_KEYS.iter().any(|k| takes_param(c, k) && !NOT_FILES.contains(&(c.id, *k)))
                    || names_key(c.params, "sourceDocument")
            })
            .map(|c| c.id)
            .collect();
        assert!(leaks.is_empty(), "allowed commands that name a file or another document: {leaks:?}");
        let allowed = specs.iter().filter(|c| denied(c).is_none()).count();
        assert!(allowed > 0 && allowed < specs.len());
    }

    /// Every command no rule refuses is in exactly one of [`reviewed::ALLOWED`] and
    /// [`reviewed::DENIED`], and they name only such commands, in order: a command added to the
    /// registry fails here until someone puts it in one.
    #[test]
    fn every_command_is_reviewed() {
        for list in [reviewed::ALLOWED, reviewed::DENIED] {
            // test-lint: allow all-unguarded with an empty list, its commands are in neither list and fail the check below
            assert!(list.windows(2).all(|w| w[0] < w[1]), "a reviewed list is out of order or names a command twice");
        }
        let (allowed, refused) = (|id: &str| reviewed::ALLOWED.binary_search(&id).is_ok(), |id: &str| reviewed::DENIED.binary_search(&id).is_ok());
        let unreviewed: Vec<&str> =
            crate::cmd::command_specs().iter().filter(|c| denied_by_rule(c).is_none() && allowed(c.id) == refused(c.id)).map(|c| c.id).collect();
        assert!(unreviewed.is_empty(), "commands in neither or both of reviewed::ALLOWED and reviewed::DENIED: {unreviewed:?}");
        let stale: Vec<&str> = reviewed::ALLOWED
            .iter()
            .chain(reviewed::DENIED)
            .copied()
            .filter(|id| crate::cmd::find_command(id).is_none_or(|c| denied_by_rule(c).is_some()))
            .collect();
        assert!(stale.is_empty(), "reviewed commands that no command has or a rule refuses: {stale:?}");
    }

    /// Only an effect or a command naming a plug-in counts, at any depth; text that happens to
    /// start with `plugin.` doesn't.
    #[test]
    fn a_plugin_is_named_only_as_an_effect_or_a_command() {
        use serde_json::json;
        assert!(names_plugin("effect.apply", &json!({"effect": "plugin.test.fx"})));
        assert!(names_plugin("effect.apply", &json!({"id": "plugin.test.fx"})));
        assert!(names_plugin("effect.apply", &json!({"effects": ["builtin.blur", "plugin.test.fx"]})));
        assert!(names_plugin("command.batch", &json!({"items": [{"effect": "plugin.test.fx", "params": {}}]})));
        assert!(names_plugin("command.batch", &json!({"command": "plugin.test.run"})));
        assert!(!names_plugin("text.set", &json!({"text": "plugin.example"})));
        assert!(!names_plugin("effect.apply", &json!({"name": "plugin.style", "effect": "drop-shadow"})));
        assert!(!names_plugin("effect.apply", &json!({"effect": {"name": "plugin.style"}})));
    }

    /// A data set's values are named by variables, so a text variable called `effect` whose value
    /// starts with `plugin.` names no plug-in; a real effect param beside them still does.
    #[test]
    fn a_data_set_value_names_no_plugin() {
        use serde_json::json;
        for id in ["dataset.new", "dataset.set"] {
            assert!(!names_plugin(id, &json!({"values": {"effect": "plugin.example", "command": ["plugin.x"]}})), "{id}");
            assert!(names_plugin(id, &json!({"effect": "plugin.example", "values": {}})), "{id}");
        }
        assert!(names_plugin("object.move", &json!({"values": {"effect": "plugin.example"}})));
    }

    /// A file or folder key counts at any depth, in objects and in arrays; a key [`NOT_FILES`] names
    /// for the command only at the top level; ordinary nested params don't count.
    #[test]
    fn a_file_key_counts_at_any_depth() {
        use serde_json::json;
        let texture = json!({"effect": "distort.glass", "params": {"textureImage": {"path": "/tmp/t.png"}}});
        assert!(names_file("effect.apply", &texture));
        assert!(names_file("effect.setParams", &texture));
        assert!(names_file("effect.apply", &json!({"params": {"layers": [{"name": "a"}, {"folder": "/tmp"}]}})));
        assert!(names_file("select.all", &json!([[[{"file": "file:///etc/hosts"}]]])));
        // The drawings given for a DXF's external references are files.
        assert!(names_file("document.open", &json!({"name": "a.dxf", "dataBase64": "", "dxf": {"xrefPaths": {"Plan": "/tmp/plan.dxf"}}})));
        // A web link and an export's grouping name no file.
        assert!(!names_file("attributes.set", &json!({"url": "https://example.com/a"})));
        assert!(!names_file("object.move", &json!({"opts": {"folders": "rows", "alignToPath": "baseline"}})));
        // A call nested in the arguments doesn't vouch for its own keys.
        assert!(names_file("object.move", &json!({"opts": {"command": "object.setLiveShape", "params": {"path": "/tmp/x"}}})));
        assert!(names_file("object.move", &json!({"opts": ["object.setLiveShape", {"path": "/tmp/x"}]})));
        assert!(!names_file("effect.apply", &json!({"effect": "distort.glass", "params": {"distortion": 5, "textureImage": "frosted"}})));
        assert!(!names_file("object.move", &json!({"dx": 5, "dy": 0, "ids": [1, 2], "opts": {"copy": false}})));
        // `path` is the path text is set on in text.createInPath, but only as its own param.
        assert!(!names_file("text.createInPath", &json!({"path": 5, "text": "a"})));
        assert!(names_file("text.createInPath", &json!({"options": {"path": "/tmp/x"}})));
        assert!(names_file("object.move", &json!({"path": [[0, 0]]})));
        // object.setLiveShape takes no `path`; its description says "on any path:" in its prose.
        assert!(names_file("object.setLiveShape", &json!({"path": "/tmp/x"})));
    }

    /// Data set values use variable names, and nothing inside them is a file param.
    #[test]
    fn data_set_values_name_no_file() {
        use serde_json::json;
        for id in ["dataset.new", "dataset.set"] {
            for key in FILE_KEYS {
                assert!(!names_file(id, &json!({"values": {(*key): "hello"}})));
            }
            assert!(!names_file(id, &json!({"values": {"path": [{"file": "/tmp/x"}]}})));
            assert!(names_file(id, &json!({"path": "/tmp/x", "values": {"path": "hello"}})));
            assert!(names_file(id, &json!({"options": {"values": {"path": "/tmp/x"}}})));
        }
        assert!(names_file("object.move", &json!({"values": {"path": "/tmp/x"}})));
    }

    /// Image Trace's path fidelity setting `paths` names no file, but only inside its tracing
    /// settings.
    #[test]
    fn image_trace_paths_name_no_file_only_in_its_settings() {
        use serde_json::json;
        for id in ["imageTrace.make", "imageTrace.makeAndExpand"] {
            assert!(!names_file(id, &json!({"preset": "Default", "params": {"mode": "color", "paths": 50}})));
            assert!(!names_file(id, &json!({"savedPreset": {"paths": 50, "corners": 75}})));
            assert!(names_file(id, &json!({"paths": 50})));
            assert!(names_file(id, &json!({"params": {"paths": 50, "path": "/tmp/x"}})));
            assert!(names_file(id, &json!({"params": {"file": "/tmp/x"}})));
            assert!(names_file(id, &json!({"params": {"paths": {"file": "/tmp/x"}}})));
            assert!(names_file(id, &json!({"options": {"paths": 50}})));
        }
        assert!(names_file("object.move", &json!({"params": {"paths": 50}})));
    }

    /// A custom arrowhead's outline `path` names no file, but only where stroke.set takes one.
    #[test]
    fn a_custom_arrowhead_outline_names_no_file_only_in_stroke_set() {
        use serde_json::json;
        let outline = json!({"subpaths": []});
        assert!(!names_file("stroke.set", &json!({"endArrow": {"Custom": {"name": "A", "path": outline}}})));
        assert!(!names_file("stroke.set", &json!({"startArrow": {"Custom": {"name": "A", "path": outline}}, "endArrow": "Triangle"})));
        assert!(names_file("stroke.set", &json!({"endArrow": {"Custom": {"name": "A", "path": outline, "file": "/tmp/x"}}})));
        assert!(names_file("stroke.set", &json!({"endArrow": {"Custom": {"path": {"path": "/tmp/x"}}}})));
        assert!(names_file("stroke.set", &json!({"endArrow": {"path": "/tmp/x"}})));
        assert!(names_file("stroke.set", &json!({"options": {"endArrow": {"Custom": {"path": "/tmp/x"}}}})));
        assert!(names_file("stroke.set", &json!({"endArrow": [{"Custom": {"path": "/tmp/x"}}]})));
        assert!(names_file("object.move", &json!({"endArrow": {"Custom": {"path": "/tmp/x"}}})));
    }

    /// A plug-in may make swatches with `swatch.new`, but not put them in a library: every value of
    /// `addToLibrary` and `newLibrary` that asks for one, or that the command refuses, is refused.
    #[test]
    fn a_plugin_makes_swatches_but_changes_no_library() {
        use serde_json::json;
        let Some(spec) = crate::cmd::find_command("swatch.new") else { panic!("no command swatch.new") };
        for args in [
            json!({"color": "#336699", "addToLibrary": true}),
            json!({"color": "#336699", "addToLibrary": "Brand"}),
            json!({"color": "#336699", "newLibrary": "Brand"}),
            json!({"color": "#336699", "newLibrary": ""}),
            json!({"color": "#336699", "addToLibrary": 1}),
        ] {
            assert!(refuses(spec, &args), "{args}");
        }
        for args in [json!({"color": "#336699"}), json!({"color": "#336699", "addToLibrary": false, "newLibrary": null})] {
            assert!(!refuses(spec, &args), "{args}");
        }
    }

    /// A file key under deep nesting is found, and the walk doesn't recurse.
    #[test]
    fn a_file_key_is_found_under_deep_nesting() {
        use serde_json::json;
        let mut deep = json!({"file": "/tmp/x"});
        for _ in 0..10_000 {
            deep = Value::Array(vec![deep]);
        }
        assert!(names_file("select.all", &deep));
        std::mem::forget(deep);
    }

    #[test]
    fn path_grants_do_not_let_plugins_create_parametric_rules() {
        use serde_json::json;
        let mut s = Session::new();
        s.execute("file.new", &json!({"width":200,"height":200})).unwrap();
        let run = Calls::of(&s, true, true);
        let id = call(&mut s, &run, "path.create", &json!({"anchors":[{"x":10,"y":10}]})).unwrap()["id"].clone();
        let mut next = json!({"id":id,"x":80,"y":10,"penRelation":{"kind":"horizontal","target":null}});
        let refusal = call(&mut s, &run, "path.appendAnchor", &next).unwrap_err();
        assert_eq!(refusal.code, CALL_DENIED_COMMAND);
        next.as_object_mut().unwrap().remove("penRelation");
        call(&mut s, &run, "path.appendAnchor", &next).unwrap();
        assert!(!super::super::parametric::Sketch::present(&s.active().unwrap().doc));
    }

    /// A call reads no file even when a param the checks above don't know carries its path: the
    /// command runs with no file readable. Run as an ordinary request, the same texture loads.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_confined_call_reads_no_file() {
        use serde_json::json;
        let file = std::env::temp_dir().join(format!("vc-plugin-call-texture-{}.png", std::process::id()));
        let png = vectorcraft_trace::Raster::from_fn(8, 8, |x, y| if (x + y) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).encode_png();
        std::fs::write(&file, png).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let p = json!({"effect": "distort.glass", "params": {"textureImage": {"path": file.to_string_lossy()}}});
        let e = execute_confined(&mut s, "effect.apply", &p).map(|_| ()).unwrap_err().to_string();
        let read = s.execute("effect.apply", &p).map(|_| ());
        let _ = std::fs::remove_file(&file);
        assert!(e.contains("read authority is absent"), "{e}");
        read.unwrap();
    }

    /// [`location_keys`] names every key in [`FILE_KEYS`] that a command's params description or
    /// schema names, in every way a description writes one (`path | name`, `folder? (…)`), less
    /// those [`NOT_FILES`] names for it; folder keys name folders. No command a plug-in may call
    /// has one.
    #[test]
    fn location_keys_come_from_the_command_catalog() {
        let find = |id: &str| crate::cmd::find_command(id).unwrap_or_else(|| panic!("no command {id}"));
        let keys = |id: &str| location_keys(find(id));
        assert!(keys("document.open").contains(&("path", Location::File)), "{:?}", keys("document.open"));
        assert!(keys("document.compare").contains(&("diffPath", Location::File)), "{:?}", keys("document.compare"));
        assert!(keys("addon.document.saveTimestampedCopy").contains(&("folder", Location::Folder)));
        let relink = keys("links.relink");
        for k in [("path", Location::File), ("paths", Location::File), ("folder", Location::Folder)] {
            assert!(relink.contains(&k), "{relink:?}");
        }
        assert!(keys("action.batch").contains(&("destinationFolder", Location::Folder)));
        for (id, key) in NOT_FILES {
            assert!(!keys(id).iter().any(|(k, _)| k == key), "{id} `{key}` names a file");
        }
        for spec in crate::cmd::command_specs() {
            let found = location_keys(spec);
            let described = crate::cmd::params::doc_keys(spec.params).map(|p| p.keys).unwrap_or_default();
            let in_schema = spec.schema.map(|s| s.params.iter().map(|p| p.name).collect::<Vec<_>>()).unwrap_or_default();
            for k in described.into_iter().chain(in_schema).filter(|k| FILE_KEYS.contains(k) && !NOT_FILES.contains(&(spec.id, *k))) {
                assert!(found.iter().any(|(f, _)| *f == k), "{}: `{k}` is missing from {found:?}", spec.id);
            }
            assert!(found.iter().all(|(k, l)| (*l == Location::Folder) == FOLDER_KEYS.contains(k)), "{}: {found:?}", spec.id);
            assert!(denied(spec).is_some() || found.is_empty(), "{} names {found:?} but a plug-in may call it", spec.id);
        }
        assert_eq!(key_location("url"), None);
        assert_eq!(key_location("folders"), None);
        assert_eq!(key_location("linksFolder"), None);
        assert_eq!(key_location("sourceFolder"), Some(Location::Folder));
        assert_eq!(key_location("pathData"), None);
    }

    /// A key keeps the meaning its command gives it at every depth: a call (`{command, params}`) and a
    /// recorded step (`[command id, params]`) carry their command's exceptions down, and a custom
    /// arrowhead's outline is part of the document only at its own place in `stroke.set`.
    #[test]
    fn a_params_place_follows_its_command() {
        use serde_json::json;
        let at = |place: ParamsPlace, keys: &[&str]| {
            let mut place = place;
            let mut location = None;
            for k in keys {
                (place, location) = place.member(k, None);
            }
            location
        };
        assert_eq!(at(ParamsPlace::of("text.createInPath"), &["path"]), None);
        assert_eq!(at(ParamsPlace::of("text.createInPath"), &["options", "path"]), Some(Location::File));
        assert_eq!(at(ParamsPlace::of("stroke.set"), &["endArrow", "Custom", "path"]), None);
        assert_eq!(at(ParamsPlace::of("stroke.set"), &["endArrow", "Custom", "file"]), Some(Location::File));
        assert_eq!(at(ParamsPlace::of("no.such.command"), &["path"]), Some(Location::File));
        assert_eq!(at(ParamsPlace::top(None), &["destinationFolder"]), Some(Location::Folder));
        let call = json!({"command": "text.createInPath", "params": {"path": [[0, 0]]}});
        let carried = call.as_object().and_then(ParamsPlace::carried);
        let (inner, location) = ParamsPlace::of("command.batch").member("params", carried);
        assert_eq!(location, None);
        assert_eq!(inner.member("path", None).1, None);
        assert_eq!(ParamsPlace::carried(&serde_json::Map::new()).map(|_| ()), None);
        let unknown = json!({"command": "no.such.command", "params": {}});
        assert!(unknown.as_object().and_then(ParamsPlace::carried).is_none());
        let step = [json!("text.createInPath"), json!({"path": [[0, 0]]})];
        let place = ParamsPlace::top(None).item(1, ParamsPlace::step(&step));
        assert_eq!(place.member("path", None).1, None);
        assert_eq!(ParamsPlace::top(None).item(0, ParamsPlace::step(&step)).member("path", None).1, Some(Location::File));
        assert!(ParamsPlace::step(&[json!("text.createInPath")]).is_none());
    }

    /// The members of `xrefPaths` name files whatever the references are called, also a reference named
    /// as a folder key or `params`, and the keys next to `xrefPaths` keep their own meaning.
    #[test]
    fn members_of_xref_paths_name_files() {
        use serde_json::json;
        let (dxf, location) = ParamsPlace::of("document.open").member("dxf", None);
        assert_eq!(location, None);
        assert_eq!(dxf.member("Plan", None).1, None);
        let (files, location) = dxf.member("xrefPaths", None);
        assert_eq!(location, Some(Location::File));
        assert!(files.holds_named_files() && !dxf.holds_named_files());
        assert!(files.holds_names() && !dxf.holds_names());
        assert!(ParamsPlace::of("dataset.set").member("values", None).0.holds_names());
        assert_eq!(files.member("Plan", None).1, Some(Location::File));
        assert_eq!(files.member("folder", None).1, Some(Location::File));
        let call = json!({"command": "text.createInPath", "params": "plan.dxf"});
        let carried = call.as_object().and_then(ParamsPlace::carried);
        assert!(carried.is_some());
        assert_eq!(files.member("params", carried).1, Some(Location::File));
        let step = [json!("text.createInPath"), json!({"path": "plan.dxf"})];
        assert_eq!(files.item(1, ParamsPlace::step(&step)).member("path", None).1, Some(Location::File));
        // A data set's values are names and text, also under this key.
        let (values, _) = ParamsPlace::of("dataset.set").member("values", None);
        assert_eq!(values.member("xrefPaths", None).0.member("Plan", None).1, None);
    }

    /// A file key counts as a command's param only where its description takes it: not a word in
    /// the prose after the params, in a nested object or in the result. A description that doesn't
    /// say which keys it takes counts any `key:` in its text.
    #[test]
    fn a_param_is_a_key_the_description_takes() {
        assert!(described_param("{path: id, text?: string}", "path"));
        assert!(described_param("{id?|ids?, path?: id}", "path"));
        assert!(!described_param("{id?, radius?: pt} rounds the corners on any path: …", "path"));
        assert!(!described_param("{ids?: [id]} reverses the paths: their direction", "paths"));
        assert!(!described_param("{} → {id, path: the mask's path}", "path"));
        assert!(!described_param("{params?: {paths: 0-100}}", "paths"));
        // The keys of the command a `…` entry names.
        assert!(described_param("{…as links.relink}", "folder"));
        assert!(!described_param("{…as links.relink}", "url"));
        // No parameter object, or a `…` entry that names no command: any `key:` counts.
        assert!(described_param("path: a file", "path"));
        assert!(described_param("{…more settings, id?} saves to path: a file", "path"));
        assert!(!described_param("{…more settings, id?} reverses the subpath: x", "path"));
        for (id, key) in [
            ("object.setLiveShape", "path"),
            ("path.reverse", "paths"),
            ("object.pathfinder.options", "paths"),
            ("object.maskImage", "path"),
            ("imageTrace.make", "paths"),
            ("svgInteractivity.info", "files"),
            ("addon.cleanup.rejoin", "paths"),
        ] {
            let Some(spec) = crate::cmd::find_command(id) else { panic!("no command {id}") };
            assert!(!takes_param(spec, key), "{id} takes `{key}`");
            assert!(!NOT_FILES.contains(&(id, key)), "{id} `{key}` is exempt");
        }
    }

    #[test]
    fn keys_are_found_as_whole_keys() {
        assert!(names_key("{path: a .wasm file}", "path"));
        assert!(names_key("{ids?: [id], path?: string}", "path"));
        assert!(!names_key("{subpath: 1}", "path"));
        assert!(!names_key("{x} on the path: the art", "the"));
        assert!(!names_key("{pathData: 1}", "path"));
        assert!(names_key("path: x", "path"));
    }

    /// Each command an event handler may call is one a plug-in may call and one the journal does
    /// not record, listed once, in order.
    #[test]
    fn event_reads_are_reviewed_reads() {
        for id in EVENT_READS {
            let Some(spec) = crate::cmd::find_command(id) else { panic!("no command {id}") };
            assert_eq!(denied(spec), None, "{id} is refused to every plug-in");
            assert!(!spec.journal, "{id} is journaled");
        }
        // test-lint: allow all-unguarded `EVENT_READS` is a constant list of ten commands
        assert!(EVENT_READS.windows(2).all(|w| w[0] < w[1]), "in order, once each");
    }

    /// [`read_only`] puts back what its function changed: the document, its selection, the
    /// preferences and the paint defaults, and says that the document changed; a function that
    /// changes nothing is no change.
    #[test]
    fn read_only_puts_everything_back() {
        use serde_json::json;
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap()["id"].clone();
        s.execute("select.none", &json!({})).unwrap();
        let st = s.doc().unwrap();
        let (doc, revision, history) = (st.doc.clone(), st.revision, st.history.undo.len());
        let (prefs, paint) = (s.prefs.history_states, s.paint.clone());
        let ((), changed) = read_only(&mut s, |s| {
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
            s.prefs.history_states += 1;
            s.paint.stroke_width += 3.0;
        });
        assert!(changed);
        let st = s.doc().unwrap();
        assert!(Arc::ptr_eq(&st.doc, &doc), "the same document");
        assert!(st.selection.objects.is_empty(), "the selection as it was");
        assert_eq!(st.history.undo.len(), history, "no undo step");
        assert!(st.revision > revision, "a newer revision, so it redraws");
        assert_eq!((s.prefs.history_states, &s.paint), (prefs, &paint));
        let revision = st.revision;
        let ((), changed) = read_only(&mut s, |s| {
            s.execute("variable.list", &json!({})).unwrap();
        });
        assert!(!changed, "a read changes nothing");
        assert_eq!(s.doc().unwrap().revision, revision);
    }
}
