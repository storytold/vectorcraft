//! The parameter keys a command accepts, read from its params description (#1442).
//!
//! A description starts with the params object: `{x, width?: pt, name?|title?: …, sides=6, …}`, or
//! with the objects a command takes instead of one another: `{path} or {name, dataBase64}`,
//! `{name} | {names: […]}`. Each entry of an object starts with a key, or with alternatives split
//! by `|`; a `?` marks an optional one, and a `:`, `=` or `(` starts what the entry says about it. An entry that starts
//! with `…` stands for keys listed elsewhere: those of each command it names after `as` or `of`
//! (`…settings as file.new`), less the ones it leaves out after `without` (`…settings of
//! document.exportForWeb without path and acknowledgeLoss`), or, naming no command, any key (the options of the
//! format an export picks, the parameters of the filter that `plugin.run` runs). Objects inside a value aren't
//! described key by key, so only the top level is checked, except in the options of an export, a
//! save or Export for Screens: those are checked against the options of the formats the command
//! can write, in `marks`, `bleed` and the other objects too ([`check_export_options`]); in the `params` of
//! `plugin.run` and of a plug-in's own command, which are checked, as the keys beside them are, against the
//! parameters the plug-in's manifest declares ([`super::plugin::check_keys`]), as are the `params` of a
//! plug-in's effect, exporter and importer ([`check_plugin_params`]); in the
//! flattener's `options`, web presets' `settings` and the print `settings` ([`check_settings_object`]); in the
//! `colorTable` of a web export ([`check_color_table`]); in the `params` of the brush commands, which check them
//! themselves against the fields of the brush's type; and in the objects of an array whose keys `MEMBER_KEYS`
//! lists, such as the `items` of `object.setLiveShape` and `addon.pathtools.cornerSet`.
//!
//! [`Session::execute`] answers a key the description doesn't name with a parameter error
//! ([`check_params`]), for every caller (the app, the control channel, MCP, the CLI) and for the
//! commands a command runs, the steps of a `command.batch` or an `action.batch` included: a
//! misspelled `widht` no longer runs the command with its default. So are the `params` of an
//! effect (#1592): `effect.apply`, `addon.color.filter` and
//! `effect.setParams` answer a key the effect doesn't take, a value of another type than the
//! effect reads, or a number outside the range that the effect documents, with a parameter error
//! ([`check_effect_params`]).
//!
//! A command with a parameter schema (`CommandSpec::schema`) is also checked against the schema
//! before it runs ([`crate::schemas::check`]): the schema refuses a value of the wrong type or out
//! of range, a missing required parameter and an unknown key at any depth, and fills in declared
//! defaults, so the command runs with the filled-in params. The check here still runs first for
//! such a command, so a misspelled top-level key gets the same error from either, and a
//! `command.batch` or an `action.batch` checks each step's schema before the first step runs. The
//! keys of commands without a schema, and the options of exports and effects, are checked only as
//! this module describes.
//!
//! Saved steps play through [`Session::replay`] instead: a journal or an action recorded by an older
//! version, with a key a command no longer reads or an effect parameter it no longer takes, still
//! plays. A key a schema doesn't name passes there too, and the values of the parameters it names
//! are still checked. Even there, an effect's `color` that the effect can't read and a Levels or Curves
//! `channel` that the effect doesn't have are refused by `effect.apply` and `effect.setParams`
//! themselves ([`check_effect_color`], [`check_effect_channel`]). A saved step may keep an unknown
//! shadow or glow blend mode, which the effect draws as Normal.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::Value;
use vectorcraft_apischema::shown_key;

use super::{bad, color_is_finite, command_specs, find_command};
use crate::Result;

mod text;

pub use text::ParamKeys;
#[cfg(test)]
pub(crate) use text::{is_key, left_out, named_ids};
pub(crate) use text::{object_body, split_top};

/// The keys a params description names, or what in it doesn't read as one.
pub fn doc_keys(doc: &str) -> std::result::Result<ParamKeys<'_>, String> {
    #[cfg(test)]
    PARSES.with(|n| n.set(n.get() + 1));
    text::doc_keys(doc)
}

/// The commands whose keys a `…` entry stands for: those it names after `as` or `of` (`settings as
/// file.new`, `the PDF options of document.exportPdf`), not one it only points to (`see …`).
fn named_commands(more: &str) -> impl Iterator<Item = &'static super::CommandSpec> + '_ {
    text::named_ids(more).filter_map(find_command)
}

/// Every key command `doc` accepts, the keys of the commands its `…` entries name included.
/// `None`: any key (a `…` entry naming no command, or a description that doesn't parse, which
/// the tests rule out).
fn accepted(doc: &'static str, depth: usize) -> Option<Vec<&'static str>> {
    resolve(doc, depth, &mut |doc| doc_keys(doc).ok())
}

/// [`accepted`], with `parse` reading each description it reaches.
fn resolve(doc: &'static str, depth: usize, parse: &mut dyn FnMut(&'static str) -> Option<ParamKeys<'static>>) -> Option<Vec<&'static str>> {
    let parsed = parse(doc)?;
    let mut keys = parsed.keys;
    for more in parsed.more {
        let mut named = named_commands(more).peekable();
        // A reference that leads back here would never end: descriptions refer one or two deep.
        if named.peek().is_none() || depth > 4 {
            return None;
        }
        let left_out: Vec<&str> = text::left_out(more).collect();
        for spec in named {
            keys.extend(resolve(spec.params, depth + 1, parse)?.into_iter().filter(|key| !left_out.contains(key)));
        }
    }
    Some(keys)
}

/// What the params description of a built-in command says about its keys, read once per process
/// ([`known`]).
#[derive(Debug)]
struct Known {
    /// The keys it names itself; none when it doesn't parse.
    own: Vec<&'static str>,
    /// [`accepted`] of it.
    accepted: Option<Vec<&'static str>>,
    /// [`id_stands_for_ids`] of it.
    id_stands_for_ids: bool,
}

impl Known {
    /// [`takes_key`] of the description.
    fn takes(&self, key: &str) -> bool {
        self.own.contains(&key) || self.accepted.as_ref().is_some_and(|keys| keys.contains(&key))
    }
}

/// The place and length of `doc`'s text: a description with the same words elsewhere (a plug-in's)
/// has another place.
fn text_key(doc: &str) -> (usize, usize) {
    (doc.as_ptr().addr(), doc.len())
}

/// [`Known`] of each description in `docs`, each one and each one its `…` entries name parsed once.
/// A description is left out when one it reaches has a `…` entry naming a plug-in command, whose
/// keys change as plug-ins are installed and removed.
fn read_descriptions(docs: impl IntoIterator<Item = &'static str>) -> HashMap<(usize, usize), Known> {
    let names_plugin =
        |more: &str| more.split_whitespace().any(|w| w.trim_matches(|c: char| !c.is_ascii_alphanumeric()).starts_with(vectorcraft_plugins::PREFIX));
    let mut parsed: HashMap<(usize, usize), (Option<ParamKeys<'static>>, bool)> = HashMap::new();
    let mut table = HashMap::new();
    for doc in docs {
        if table.contains_key(&text_key(doc)) {
            continue;
        }
        let mut live = false;
        let mut parse = |doc: &'static str| {
            let (keys, plugin) = parsed.entry(text_key(doc)).or_insert_with(|| {
                let keys = doc_keys(doc).ok();
                let plugin = keys.as_ref().is_some_and(|k| k.more.iter().any(|m| names_plugin(m)));
                (keys, plugin)
            });
            live |= *plugin;
            keys.clone()
        };
        let own = parse(doc).map(|p| p.keys).unwrap_or_default();
        let accepted = resolve(doc, 0, &mut parse);
        if live {
            continue;
        }
        let mut known = Known { own, accepted, id_stands_for_ids: false };
        known.id_stands_for_ids = known.takes("ids") && known.takes("id") && no_required_id_beside_ids(doc);
        table.insert(text_key(doc), known);
    }
    table
}

/// [`Known`] of `doc` when it is the params description of a built-in command.
fn known(doc: &str) -> Option<&'static Known> {
    #[cfg(test)]
    if UNCACHED.get() {
        return None;
    }
    static TABLE: OnceLock<HashMap<(usize, usize), Known>> = OnceLock::new();
    TABLE.get_or_init(|| read_descriptions(command_specs().iter().map(|c| c.params))).get(&text_key(doc))
}

#[cfg(test)]
thread_local! {
    /// The times [`doc_keys`] parsed a description on this thread.
    pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whether [`known`] is skipped on this thread ([`uncached`]).
    static UNCACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The cells [`distance`] worked out on this thread: one for each pair of characters it compared.
    pub(crate) static DISTANCE_CELLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether [`read_descriptions`] keeps what `doc` says.
#[cfg(test)]
pub(crate) fn read_once(doc: &'static str) -> bool {
    read_descriptions([doc]).contains_key(&text_key(doc))
}

/// `f`'s result with every description parsed again where it is used, as without [`known`].
#[cfg(test)]
pub(crate) fn uncached<T>(f: impl FnOnce() -> T) -> T {
    let before = UNCACHED.replace(true);
    let out = f();
    UNCACHED.set(before);
    out
}

/// Every key the description `doc` takes, those of the commands its `…` entries name included, or
/// `None` when that isn't known: it doesn't parse, or a `…` entry names no command.
pub(crate) fn accepted_keys(doc: &'static str) -> Option<Vec<&'static str>> {
    match known(doc) {
        Some(known) => known.accepted.clone(),
        None => accepted(doc, 0),
    }
}

/// Does the description `doc` name `key` as a parameter (its own keys, and those of the commands
/// its `…` entries name)?
pub fn takes_key(doc: &'static str, key: &str) -> bool {
    if let Some(known) = known(doc) {
        return known.takes(key);
    }
    doc_keys(doc).is_ok_and(|parsed| parsed.keys.contains(&key)) || accepted(doc, 0).is_some_and(|keys| keys.contains(&key))
}

/// Does the description `doc` take `id` as `ids` of one object (`{ids?|id?}`, `{id?, ids?: …
/// (instead of id)}`, `{id} or {ids: […]}`): it names both keys, and no params object of it names
/// `ids` beside a required `id`, which is something else (`plugin.run {id, ids?}`: the plug-in's)?
pub(crate) fn id_stands_for_ids(doc: &'static str) -> bool {
    if let Some(known) = known(doc) {
        return known.id_stands_for_ids;
    }
    takes_key(doc, "ids") && takes_key(doc, "id") && no_required_id_beside_ids(doc)
}

/// No params object of `doc` names `ids` beside a required `id`.
fn no_required_id_beside_ids(doc: &str) -> bool {
    fn head(alternative: &str) -> &str {
        alternative.split([':', '=', '(']).next().unwrap_or_default().trim()
    }
    let mut rest = doc;
    while let Ok((body, after)) = object_body(rest) {
        let entries = split_top(body, ',');
        let required_id = entries.iter().any(|e| split_top(e, '|').len() == 1 && head(e) == "id");
        let names_ids = entries.iter().any(|e| split_top(e, '|').iter().any(|a| head(a).trim_end_matches('?').trim_end() == "ids"));
        if required_id && names_ids {
            return false;
        }
        match after.trim_start().strip_prefix("or ").or_else(|| after.trim_start().strip_prefix("| ")).filter(|r| r.starts_with('{')) {
            Some(next) => rest = next,
            None => break,
        }
    }
    true
}

/// The edits (insert, delete, replace, swap of neighbours) that turn `a` into `b`, ignoring case.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().map(|c| c.to_ascii_lowercase()).collect(), b.chars().map(|c| c.to_ascii_lowercase()).collect());
    #[cfg(test)]
    DISTANCE_CELLS.with(|n| n.set(n.get().saturating_add(a.len().saturating_mul(b.len()))));
    let (mut before, mut prev): (Vec<usize>, Vec<usize>) = (Vec::new(), (0..=b.len()).collect());
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let at = |r: &[usize], k: usize| r.get(k).copied().unwrap_or(usize::MAX / 2);
            let mut d = (at(&prev, j) + usize::from(ca != cb)).min(at(&prev, j + 1) + 1).min(at(&row, j) + 1);
            if i > 0 && j > 0 && a.get(i - 1) == Some(cb) && b.get(j - 1) == Some(ca) {
                d = d.min(at(&before, j - 1) + 1);
            }
            row.push(d);
        }
        before = std::mem::replace(&mut prev, row);
    }
    prev.last().copied().unwrap_or(0)
}

/// The key of `keys` a misspelt `key` most likely meant: the nearest one, when it is near.
fn nearest<'a>(key: &str, keys: &[&'a str]) -> Option<&'a str> {
    let len = key.chars().count();
    let most = (len / 3).max(1);
    // A key whose length differs by more than `most` is more than `most` edits away and isn't
    // measured.
    let near = keys.iter().filter(|k| k.chars().count().abs_diff(len) <= most).map(|k| (distance(key, k), *k)).min()?;
    (near.0 <= most).then_some(near.1)
}

/// `params` of command `id` are an object or null (none given), or the parameter error naming the
/// kind of value they are: every key looked up in another value would read as left out, and the
/// command would run with its defaults. The error leaves the value's content out, which can hold a
/// path that the control channel hides from its client.
pub fn check_object(id: &str, params: &Value) -> Result<()> {
    let got = match params {
        Value::Null | Value::Object(_) => return Ok(()),
        Value::Array(_) => "an array",
        Value::String(_) => "a string",
        Value::Number(_) => "a number",
        Value::Bool(_) => "true or false",
    };
    Err(bad(id, format!("the params must be an object, not {got}")))
}

/// `params` are an object or null ([`check_object`]) and have only keys the description `doc` of
/// command `id` names, or the parameter error naming the first one it doesn't, with the nearest
/// accepted key or the accepted ones.
pub fn check_keys(id: &str, doc: &'static str, params: &Value) -> Result<()> {
    check_object(id, params)?;
    let Value::Object(given) = params else { return Ok(()) };
    if given.is_empty() {
        return Ok(());
    }
    let live;
    let keys = match known(doc) {
        Some(known) => known.accepted.as_deref(),
        None => {
            live = accepted(doc, 0);
            live.as_deref()
        }
    };
    let Some(keys) = keys else { return Ok(()) };
    match given.keys().find(|key| !takes_given(id, keys, key)) {
        Some(key) => Err(unknown(id, key, keys)),
        None => Ok(()),
    }
}

/// Whether [`check_keys`] lets command `id`, whose description names `keys`, have the given `key`. The description of
/// `select.segments` leaves out the endpoints that a saved step keeps of its segments.
fn takes_given(id: &str, keys: &[&str], key: &str) -> bool {
    keys.contains(&key) || id == "select.segments" && key == super::select::RECORDED_SEGMENT_ENDPOINTS
}

/// The params that run the preview of command `id` again. `params` holds the params of the preview and what it noted for a
/// replay ([`crate::Session::note_journal`]). A noted key that the description of the command names stays, so that the
/// preview edits the same row, fill or stroke again. A noted key that the description leaves out is removed: only a
/// replay reads it, and [`check_keys`] refuses it. The steps of a batch and of a shape trail are handled the same way.
pub(crate) fn params_to_run_again(id: &str, params: &Value) -> Value {
    let mut params = params.clone();
    remove_replay_keys(id, &mut params);
    params
}

/// The keys that no description names and that a run outside a replay reads all the same. A batch reads the marks and
/// references of art and the new art to select in its steps. A plug-in run that was given picked files carries a mark that
/// makes it fail when it runs again.
const READ_UNLISTED_KEYS: [&str; 4] =
    [crate::action_art::MADE_ART, crate::action_art::PICKED_ART, super::select::RESTORED_NEW_ART, super::plugin::RECORDED_PICKED_FILES];

/// Removes from `params` what [`params_to_run_again`] leaves out.
fn remove_replay_keys(id: &str, params: &mut Value) {
    let Some(given) = params.as_object_mut() else { return };
    // The noted `item` is then the same row of every type path. With `aligned` it is a row of the first one, which stands
    // for the row of that rank in the others.
    if given.contains_key("recordedLiteralTypePathRow") {
        given.remove("aligned");
    }
    // The noted `item` is then one fill or one stroke, which a run that sets both refuses. Without it the run takes the
    // active row.
    if given.contains_key(super::overprint::ROW_IS_FILL) {
        given.remove("item");
    }
    // The noted `index` is then the selected freeform point of the one type path that shows it, and `item` is its row. A run
    // without them finds the selected point again. A run with them edits that point of every selected type path.
    let several = given.contains_key("recordedTypePathAt");
    if several || given.contains_key("recordedSingleTypePath") {
        given.remove("index");
    }
    if several {
        given.remove("item");
    }
    // A run with the source works out what it records.
    if id == "document.editSvgSource" && given.contains_key("source") {
        given.remove("recorded");
    }
    if let Some(keys) = find_command(id).and_then(|spec| accepted_keys(spec.params)) {
        given.retain(|key, _| takes_given(id, &keys, key) || READ_UNLISTED_KEYS.contains(&key.as_str()));
    }
    if !matches!(id, "command.batch" | "action.batch" | "shape.drawTrail") {
        return;
    }
    for step in given.get_mut("commands").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(step_id) = step.get("command").and_then(Value::as_str).map(str::to_owned) else { continue };
        if let Some(step_params) = step.get_mut("params") {
            remove_replay_keys(&step_id, step_params);
        }
    }
}

/// Parameters a command takes instead of one another: (command, key, other key). Giving both,
/// neither null, is a parameter error ([`check_exclusive_keys`]).
const EXCLUSIVE_KEYS: &[(&str, &str, &str)] = &[
    ("addon.pathtools.cornerSet", "items", "ids"),
    ("addon.pathtools.cornerRemove", "items", "ids"),
    ("addon.pathtools.bridge", "radius", "gap"),
    ("addon.pathtools.commonTangents", "radius", "gap"),
    ("links.unembed", "id", "ids"),
    ("links.unembed", "path", "folder"),
];

/// `params` of command `id` give at most one of each pair in [`EXCLUSIVE_KEYS`], or the parameter
/// error naming the pair.
pub(crate) fn check_exclusive_keys(id: &str, params: &Value) -> Result<()> {
    let given = |key: &str| params.get(key).filter(|v| !v.is_null());
    for (_, key, other) in EXCLUSIVE_KEYS.iter().filter(|(c, ..)| *c == id) {
        if given(key).is_some() && given(other).is_some() {
            return Err(bad(id, format!("give `{key}` or `{other}`, not both")));
        }
    }
    Ok(())
}

/// The type command `id`, described by `doc`, reads its top-level param `key` as when `key` says
/// which file to use: a list under `paths` and `files`, and a string under every other key that
/// names a file or a folder ([`super::key_location`]) and under `dataBase64`, the bytes given in
/// place of a file, with its text (`data`, `csv`, `svg` or `xml`) and `name` beside it. `None` for
/// any other key.
fn file_value_type(id: &str, doc: &'static str, key: &str) -> Option<&'static str> {
    let text = match key {
        "dataBase64" => true,
        "data" | "csv" | "svg" | "xml" | "name" => takes_key(doc, "dataBase64"),
        _ => {
            super::key_location(key)?;
            // A key that names part of the document in this command is the command's to read.
            super::ParamsPlace::of(id).member(key, None).1?;
            !matches!(key, "paths" | "files")
        }
    };
    text.then_some("a string").or((key == "paths" || key == "files").then_some("a list"))
}

/// Checks top-level file parameter types for command `id` using `doc` ([`file_value_type`]).
/// Reports the first value of the wrong type. Commands handle explicit nulls, and plug-in
/// manifests define parameter types for `plugin.run` and the plug-in's own commands.
pub fn check_file_values(id: &str, doc: &'static str, params: &Value) -> Result<()> {
    check_file_values_of(id, doc, params, |_| true)
}

/// [`check_file_values`] for a saved step that is played: a key `doc` doesn't name is one the
/// command no longer reads, and passes.
pub fn check_saved_file_values(id: &str, doc: &'static str, params: &Value) -> Result<()> {
    check_file_values_of(id, doc, params, |key| takes_key(doc, key))
}

/// [`check_file_values`] for the keys `checked` picks.
fn check_file_values_of(id: &str, doc: &'static str, params: &Value, checked: impl Fn(&str) -> bool) -> Result<()> {
    let Value::Object(given) = params else { return Ok(()) };
    if id == "plugin.run" || super::plugin::is_command_id(id) {
        return Ok(());
    }
    for (key, v) in given.iter().filter(|(key, _)| checked(key)) {
        let wrong = match file_value_type(id, doc, key) {
            _ if v.is_null() => None,
            Some("a list") if v.is_array() => None,
            Some("a string") if v.is_string() => None,
            what => what,
        };
        if let Some(what) = wrong {
            return Err(bad(id, format!("`{key}` must be {what}")));
        }
    }
    Ok(())
}

/// The parameter error of command `id` for `key`, which isn't one of `keys`: with the nearest of
/// them, or all of them.
pub(crate) fn unknown(id: &str, key: &str, keys: &[&str]) -> crate::EngineError {
    let near = nearest(key, keys);
    let key = shown_key(key);
    bad(
        id,
        match near {
            Some(near) => format!("unknown parameter `{key}`; did you mean `{near}`?"),
            None if keys.is_empty() => format!("unknown parameter `{key}`; the command takes no parameters"),
            None => format!("unknown parameter `{key}`; the command takes: {}", keys.join(", ")),
        },
    )
}

/// Commands whose params hold an array of objects with keys of their own: the command, the key of
/// the array and the keys each of its objects takes.
const MEMBER_KEYS: &[(&str, &str, &[&str])] = &[
    ("object.setLiveShape", "items", &["id", "corners"]),
    ("addon.pathtools.cornerSet", "items", &["id", "anchors"]),
    ("addon.pathtools.cornerRemove", "items", &["id", "anchors"]),
    ("path.moveAnchors", "with", &["id", "anchors", "splits", "onEdges", "select", "outline"]),
    ("path.moveAnchors", "meshPoints", &["id", "index", "points"]),
    ("object.nudge", "with", &["id", "anchors", "segments", "splits", "onEdges", "select", "outline"]),
    ("object.nudge", "meshPoints", &["id", "index", "points"]),
    ("paint.setFill", "meshPoints", &["id", "index", "points"]),
    ("paint.lastColor", "meshPoints", &["id", "index", "points"]),
    ("paint.sampleColor", "meshPoints", &["id", "index", "points"]),
    ("transparency.set", "meshPoints", &["id", "index", "points"]),
    ("library.use", "meshPoints", &["id", "index", "points"]),
    ("swatch.library.add", "meshPoints", &["id", "index", "points"]),
    ("path.setHandle", "with", &["id", "subpath", "anchor", "which"]),
    ("path.setHandle", "follow", &["id", "anchors", "onEdges"]),
    ("path.moveHandles", "follow", &["id", "anchors", "onEdges"]),
    ("path.removeAnchor", "with", &["id", "anchors"]),
    ("path.insertAnchor", "with", &["id", "subpath", "segment", "reversed", "t", "matchCurve"]),
    ("path.editSegment", "with", &["id", "subpath", "segment", "reversed"]),
    ("path.reshapeSegment", "with", &["id", "subpath", "segment", "reversed"]),
    ("path.reshapeSegment", "follow", &["id", "anchors", "onEdges"]),
];

/// Each object in the arrays [`MEMBER_KEYS`] names for command `id` has only the keys it lists, or
/// the parameter error naming the first other one with its place (`items[0].corner`), and the
/// nearest accepted key or the accepted ones. A member that isn't an object is the command's to
/// report.
fn check_member_keys(id: &str, params: &Value) -> Result<()> {
    for (_, list, keys) in MEMBER_KEYS.iter().filter(|(c, ..)| *c == id) {
        let Some(members) = params.get(*list).and_then(Value::as_array) else { continue };
        for (i, member) in members.iter().enumerate() {
            let Value::Object(given) = member else { continue };
            let Some(key) = given.keys().find(|k| !keys.contains(&k.as_str())) else { continue };
            let at = |k: &str| format!("{list}[{i}].{k}");
            let near = nearest(key, keys);
            let key = at(&shown_key(key));
            return Err(bad(
                id,
                match near {
                    Some(near) => {
                        let near = at(near);
                        format!("unknown parameter `{key}`; did you mean `{near}`?")
                    }
                    None => {
                        let keys = keys.iter().map(|k| at(k)).collect::<Vec<_>>().join(", ");
                        format!("unknown parameter `{key}`; the command takes: {keys}")
                    }
                },
            ));
        }
    }
    Ok(())
}

/// `params` of built-in effect `effect`, as command `id` was given them (#1592): only keys the
/// effect takes (those of its dialog defaults and of its params description), each of the type
/// the effect reads ([`check_effect_types`]), a `color` the effect can draw ([`check_effect_color`])
/// a Levels or Curves `channel` the effect has ([`check_effect_channel`]) and a Drop Shadow's or
/// glow's `mode` that names a blend mode ([`check_effect_blend`]). A stored `_textureBasis`
/// for a filter that keeps one must have four finite coefficients and a finite inverse, a
/// Transform effect's stored `moveMap` and `referenceMap` four finite coefficients, a stored
/// `_scaled` for Mosaic Tiles or Patchwork must hold only their sizes, as numbers, and a stored
/// `_rasterEffects` for Transform must be a list of raster and Transform effects. A `textureImage` must be
/// a texture's text or name a file with text ([`super::effectcmd::check_texture_type`]).
/// A number lies in the range the effect is documented with ([`check_effect_ranges`]). An installed
/// effect plug-in's parameters are checked against its manifest ([`check_plugin_params`]), and an unknown
/// effect is the command's to report.
pub fn check_effect_params(id: &str, effect: &str, params: &Value) -> Result<()> {
    check_edited_effect_params(id, effect, params, &[])
}

/// [`check_effect_params`] for an edit of effects that have the parameters `stored`: what one of them has already, a
/// number outside the range or a parameter that an earlier version of a plug-in declared, also passes, so that an
/// editor can give back all the values of an effect.
pub(crate) fn check_edited_effect_params(id: &str, effect: &str, params: &Value, stored: &[&Value]) -> Result<()> {
    let Value::Object(given) = params else { return Ok(()) };
    if effect.starts_with(vectorcraft_plugins::effect::PREFIX) {
        if let Some(plugin) = vectorcraft_plugins::effect::installed(effect) {
            check_plugin_params(id, "params.", &plugin.manifest().params, params, stored)?;
        }
        return check_effect_types(id, effect, params);
    }
    let Some(info) = vectorcraft_render::effects::effect_info(effect) else { return Ok(()) };
    let defaults = info.defaults.as_object();
    let mut keys: Vec<&str> = defaults.into_iter().flat_map(|d| d.keys().map(String::as_str)).collect();
    // A description that doesn't parse names no more keys (the tests rule that out).
    for key in doc_keys(info.params).map(|d| d.keys).unwrap_or_default() {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if let Some(key) = given.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(unknown(id, key, &keys));
    }
    if vectorcraft_render::effects::pixel::TEXTURE_BASIS_EFFECTS.contains(&effect)
        && let Some(basis) = given.get("_textureBasis")
        && vectorcraft_render::effects::pixel::valid_texture_basis(basis).is_none()
    {
        return Err(bad(id, "`_textureBasis` must be four finite coefficients [a, b, c, d] with a finite inverse"));
    }
    if effect == "distort.transform"
        && let Some(key) =
            ["moveMap", "referenceMap"].into_iter().find(|k| given.get(*k).is_some_and(|m| !vectorcraft_render::effects::valid_placement_map(m)))
    {
        return Err(bad(id, format!("`{key}` must be four finite coefficients [a, b, c, d]")));
    }
    if given.get("_scaled").is_some_and(|v| vectorcraft_render::effects::pixel::valid_scaled(effect, v) == Some(false)) {
        return Err(bad(id, "`_scaled` must be an object of the effect's sizes as numbers"));
    }
    if effect == "distort.transform"
        && let Some(stored) = given.get("_rasterEffects")
        && !vectorcraft_render::effects::valid_stored_raster_effects(stored)
    {
        return Err(bad(id, "`_rasterEffects` must be a list of raster effects and Transform effects {id, params, visible}"));
    }
    if let Some(texture) = given.get(vectorcraft_render::effects::pixel::TEXTURE_IMAGE) {
        super::effectcmd::check_texture_type(id, texture)?;
    }
    check_effect_blend(id, effect, params)?;
    check_effect_types(id, effect, params)?;
    // An SVG filter's XML is one drawable <filter> element.
    if effect == vectorcraft_render::effects::SVG_FILTER
        && let Some(xml) = given.get("xml")
    {
        let xml = xml.as_str().ok_or_else(|| bad(id, "`xml` must be a string"))?;
        vectorcraft_render::effects::svg_filter::check(xml).map_err(|e| bad(id, e))?;
    }
    if effect == vectorcraft_render::effects::SVG_FILTER
        && let Some(scale) = given.get("scale")
        && !scale.as_f64().is_some_and(|k| (0.001..=1000.0).contains(&k))
    {
        return Err(bad(id, "`scale` must be a number from 0.001 to 1000"));
    }
    if effect == vectorcraft_render::effects::SVG_FILTER
        && let Some(origin) = given.get("origin")
        && !origin.as_array().is_some_and(|o| o.len() == 2 && o.iter().all(|v| v.as_f64().is_some_and(f64::is_finite)))
    {
        return Err(bad(id, "`origin` must be [x, y] in points"));
    }
    if effect == vectorcraft_render::effects::SVG_FILTER
        && let Some(axes) = given.get("axes")
        && vectorcraft_render::effects::svg_filter::valid_axes(axes).is_none()
    {
        return Err(bad(id, "`axes` must be [a, b, c, d], each from -1000 to 1000, with a·d - b·c at least 0.001 from 0"));
    }
    // Its name is the filter's id.
    if effect == vectorcraft_render::effects::SVG_FILTER && given.contains_key("name") && !given.contains_key("xml") {
        return Err(bad(id, "an SVG filter is named by its id: give `xml` with `name`"));
    }
    // A Warp's or Free Distort's map is one this build draws: 0, the earlier map, or 1, a Warp
    // style's Bézier net or Free Distort's map of each point by itself.
    let newest = vectorcraft_render::effects::WARP_NET;
    if vectorcraft_render::effects::takes_map_version(effect)
        && let Some(v) = given.get("version")
        && vectorcraft_render::effects::warp_version(v).is_none()
    {
        return Err(bad(id, format!("`version` must be 0 or {newest}")));
    }
    check_effect_color(id, effect, params)?;
    check_effect_channel(id, effect, params)?;
    check_effect_center(id, effect, params)?;
    check_effect_halftone_style(id, effect, params)?;
    check_effect_halftone_screening(id, effect, params)?;
    check_effect_halftone_inks(id, effect, params)?;
    check_effect_vector_bevel(id, effect, params)?;
    check_effect_pathfinder(id, effect, params)?;
    check_effect_ranges(id, effect, params, stored)
}

/// Checks each number in `params` against the range for `effect` ([`vectorcraft_render::effects::taken_range`]).
/// Mosaic Tiles and Patchwork use `_scaled` to extend the ranges for sizes that scale with the object.
/// An edit uses the stored ranges only when `params` omits `_scaled`. A number equal to a stored value
/// always passes. Saved steps skip range checks, and the effect draws with values clamped to its range.
fn check_effect_ranges(id: &str, effect: &str, params: &Value, stored: &[&Value]) -> Result<()> {
    if super::is_reading_saved_step() {
        return Ok(());
    }
    let Value::Object(given) = params else { return Ok(()) };
    for (key, v) in given {
        let Some(number) = v.as_f64() else { continue };
        let Some(range) = vectorcraft_render::effects::taken_range(effect, key, params) else { continue };
        let kept = |kept: &&Value| {
            kept.get(key).and_then(Value::as_f64) == Some(number)
                || (!given.contains_key("_scaled")
                    && vectorcraft_render::effects::taken_range(effect, key, kept).is_some_and(|range| range.contains(&number)))
        };
        if !range.contains(&number) && !stored.iter().any(kept) {
            return Err(bad(id, format!("`{key}` must be from {} to {}", range.start(), range.end())));
        }
    }
    Ok(())
}

/// The `style` in `params` of Vector Halftone (`effect`), as command `id` was given it: a parameter
/// error unless it names Custom or one of the named styles, in any letter case. `effect.apply` and
/// `effect.setParams` run this themselves before they edit, as they run [`check_effect_channel`].
pub(crate) fn check_effect_halftone_style(id: &str, effect: &str, params: &Value) -> Result<()> {
    use vectorcraft_render::effects::addons::halftone::{HALFTONE, style, style_ids};
    let Some(v) = params.get("style") else { return Ok(()) };
    if effect != HALFTONE || v.as_str().and_then(style).is_some() {
        return Ok(());
    }
    Err(bad(id, format!("`style` must be one of {}", style_ids(", "))))
}

/// The `profile`, `direction` and `join` in `params` of Vector Bevel (`effect`), as command `id`
/// was given them: a parameter error unless each present value names a known choice, in any letter
/// case. `effect.apply` and `effect.setParams` run this themselves before they edit, as they run
/// [`check_effect_halftone_style`].
pub(crate) fn check_effect_vector_bevel(id: &str, effect: &str, params: &Value) -> Result<()> {
    use vectorcraft_render::effects::vector_bevel::{VECTOR_BEVEL, direction_id, join_id, profile_id, profile_ids};
    if effect != VECTOR_BEVEL {
        return Ok(());
    }
    if let Some(v) = params.get("profile")
        && v.as_str().and_then(profile_id).is_none()
    {
        return Err(bad(id, format!("`profile` must be one of {}", profile_ids(", "))));
    }
    if let Some(v) = params.get("direction")
        && v.as_str().and_then(direction_id).is_none()
    {
        return Err(bad(id, "`direction` must be `inside` or `outside`"));
    }
    if let Some(v) = params.get("join")
        && v.as_str().and_then(join_id).is_none()
    {
        return Err(bad(id, "`join` must be `miter`, `round` or `bevel`"));
    }
    Ok(())
}

/// The `screening`, `minDot`, `spread` and `seed` in `params` of Vector Halftone (`effect`), as
/// command `id` was given them ([`super::halftone::screening_param`]). `effect.apply` and `effect.setParams` run
/// this themselves before they edit, as they run [`check_effect_halftone_style`].
pub(crate) fn check_effect_halftone_screening(id: &str, effect: &str, params: &Value) -> Result<()> {
    if effect != vectorcraft_render::effects::addons::halftone::HALFTONE {
        return Ok(());
    }
    super::halftone::screening_param(id, params).map(|_| ())
}

/// Validates Vector Halftone's ink angles and visibility ([`super::halftone::inks_param`]).
/// CMYK screens require at least one visible ink. `effect.setParams` also checks each edited
/// effect's resulting mode and ink visibility.
pub(crate) fn check_effect_halftone_inks(id: &str, effect: &str, params: &Value) -> Result<()> {
    if effect != vectorcraft_render::effects::addons::halftone::HALFTONE {
        return Ok(());
    }
    super::halftone::inks_param(id, params).map(|_| ())
}

/// The Pathfinder Options in `params` of a Pathfinder effect (`effect`), as command `id` was given
/// them: `precision` a number of points from 0.001 to 10, and `removeRedundantPoints` and
/// `removeUnpainted` true or false, as `afterPaint` is. `effect.apply` and `effect.setParams` run this themselves
/// before they edit, as they run [`check_effect_color`].
pub(crate) fn check_effect_pathfinder(id: &str, effect: &str, params: &Value) -> Result<()> {
    use vectorcraft_render::effects;
    if !effects::takes_pathfinder_options(effect) {
        return Ok(());
    }
    if let Some(v) = params.get("precision")
        && !v.as_f64().is_some_and(|p| effects::PATHFINDER_EFFECT_PRECISION.contains(&p))
    {
        return Err(bad(id, "precision must be from 0.001 to 10 pt"));
    }
    for key in ["removeRedundantPoints", "removeUnpainted", effects::PATHFINDER_AFTER_PAINT] {
        if params.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(bad(id, format!("`{key}` must be true or false")));
        }
    }
    Ok(())
}

/// The type of the values in `params` of effect `effect`, as command `id` was given them: a key
/// the effect has a dialog default for takes a value of its default's type, a key only the
/// effect's params description names takes the type the effect reads ([`undefaulted_type`]), and
/// an installed effect plug-in's take the types its manifest gives them. A key with a list of choices
/// takes one of its words ([`vectorcraft_render::effects::choice_words`]), and the `style` of Crop Marks
/// is `roman` or `japanese`. A number given as text (`"10 pt"`), `true` for a number, `1` for a
/// switch and `null` for either are refused, except the null defaults for Halftone screening.
fn check_effect_types(id: &str, effect: &str, params: &Value) -> Result<()> {
    let Value::Object(given) = params else { return Ok(()) };
    if effect.starts_with(vectorcraft_plugins::effect::PREFIX) {
        return match vectorcraft_plugins::effect::installed(effect) {
            Some(plugin) => plugin.manifest().resolve_params(params).map(drop).map_err(|why| bad(id, why.to_string())),
            None => Ok(()),
        };
    }
    let Some(info) = vectorcraft_render::effects::effect_info(effect) else { return Ok(()) };
    for (key, v) in given {
        // Halftone reads null screening settings as their defaults, just as the object command
        // does. Validate those defaults before the generic number check can reject null.
        let screening =
            effect == vectorcraft_render::effects::addons::halftone::HALFTONE && matches!(key.as_str(), "screening" | "minDot" | "spread" | "seed");
        let v = if screening && v.is_null() { info.defaults.get(key).unwrap_or(v) } else { v };
        let want = info.defaults.get(key).cloned().or_else(|| undefaulted_type(effect, key));
        match want {
            Some(Value::Number(_)) if !v.is_number() => return Err(bad(id, format!("`{key}` must be a number"))),
            Some(Value::Bool(_)) if !v.is_boolean() => return Err(bad(id, format!("`{key}` must be true or false"))),
            // (A colour is also taken as `[r, g, b]` or as a colour object.)
            Some(Value::String(_)) if v.is_number() || v.is_boolean() => return Err(bad(id, format!("`{key}` must be a string"))),
            _ => {}
        }
        if let Some(choice) = vectorcraft_render::effects::choice_words(effect, key)
            && !choice.takes(v)
        {
            return Err(bad(id, format!("`{key}` must be one of {}", choice.words.join(", "))));
        }
    }
    // Crop Marks draw one of two styles.
    if effect == vectorcraft_render::effects::CROP_MARKS
        && let Some(style) = given.get("style")
        && style.as_str().and_then(vectorcraft_doc::marks::MarkStyle::parse).is_none()
    {
        return Err(bad(id, "`style` must be roman or japanese"));
    }
    // Transform's stacking order is below or above.
    if effect == "distort.transform"
        && let Some(order) = given.get("stackOrder")
        && !matches!(order.as_str(), Some("below" | "above"))
    {
        return Err(bad(id, "`stackOrder` must be below or above"));
    }
    Ok(())
}

/// A value of the type effect `effect` reads for `key`, a parameter its params description names
/// without a dialog default: the earlier 3D Perspective and light (`perspective`, `lightAzimuth`,
/// `lightElevation`) and Scribble `variation` are numbers, an Outline Stroke's `width` is a number,
/// and a Gaussian Blur's `linear`, a Feather's `wide`, a Warp's or Twist's `strokeBounds` and the `onArt` of
/// Outline Stroke, Scribble and Convert to Shape are true or false. A Pathfinder effect's `precision` is a number and
/// its `removeRedundantPoints`, `removeUnpainted` and `afterPaint` are true or false. A Glass, Texturizer or Rough
/// Pastels `textureImage`, an SVG filter's `name` and `xml`, a Warp's `version`, the `style` of Crop
/// Marks, Mosaic Tiles' and Patchwork's `_scaled` and an Extrude & Bevel's custom `bevelName` and
/// `bevelProfile` have checks of their own; they aren't listed.
pub(crate) fn undefaulted_type(effect: &str, key: &str) -> Option<Value> {
    use vectorcraft_render::effects;
    let number = || Some(Value::from(0.0));
    match key {
        "perspective" | "lightAzimuth" | "lightElevation" if effects::is_three_d(effect) => number(),
        "variation" if effect == "stylize.scribble" => number(),
        "width" if effect == "path.outlineStroke" => number(),
        "linear" if effect == "blur.gaussian" => Some(Value::Bool(false)),
        effects::STROKE_BOUNDS if effects::takes_stroke_bounds(effect) => Some(Value::Bool(false)),
        "onArt" if effects::takes_on_art(effect) => Some(Value::Bool(false)),
        "wide" if effect == "stylize.feather" => Some(Value::Bool(false)),
        "scaleSharesSwapped" | "randomSettled" if effect == "distort.transform" => Some(Value::Bool(false)),
        "precision" if effects::takes_pathfinder_options(effect) => number(),
        "removeRedundantPoints" | "removeUnpainted" | effects::PATHFINDER_AFTER_PAINT if effects::takes_pathfinder_options(effect) => {
            Some(Value::Bool(false))
        }
        _ => None,
    }
}

/// Can an effect read `v` as its `color`: a string [`Color::from_hex`] reads (`#rrggbb`, `#rgb`,
/// `#rrggbbaa`, black, white, red, green, blue), `[r, g, b]` whose first three entries are numbers
/// (read on a 0..1 scale) or a color object (`{"model": "rgb", "r": …}`), with no component too
/// large to store ([`color_is_finite`])? The effect draws its default color for any other value,
/// except that an array of three or more entries draws an entry that isn't a number as 0.
///
/// [`Color::from_hex`]: vectorcraft_color::Color::from_hex
fn is_effect_color(v: &Value) -> bool {
    match v {
        // test-lint: allow hex-alpha the effects take `#rrggbbaa`, keep the text as given and draw it without the alpha
        Value::String(s) => vectorcraft_color::Color::from_hex(s).is_some(),
        Value::Array(a) => a.len() >= 3 && a.iter().take(3).all(|n| n.as_f64().is_some_and(|n| (n as f32).is_finite())),
        Value::Object(_) => serde_json::from_value::<vectorcraft_color::Color>(v.clone()).is_ok_and(|c| color_is_finite(&c)),
        _ => false,
    }
}

/// The `color` in `params` of built-in effect `effect`, when the effect has a `color` parameter,
/// as command `id` was given it: a parameter error naming it unless the effect can read it
/// ([`is_effect_color`]). `effect.apply` and `effect.setParams` run this themselves before they
/// edit, so the app's own edits, the steps of a `command.batch` and a replayed journal are held to
/// it too.
pub(crate) fn check_effect_color(id: &str, effect: &str, params: &Value) -> Result<()> {
    let key = "color";
    let Some(v) = params.get(key) else { return Ok(()) };
    if effect_takes_color(effect) && !is_effect_color(v) {
        return Err(bad(id, format!("`{key}` must be a #rrggbb color")));
    }
    Ok(())
}

/// Does built-in effect `effect` have a `color` parameter (one whose default is a string)? Plug-in
/// effects have none here.
pub(crate) fn effect_takes_color(effect: &str) -> bool {
    !effect.starts_with(vectorcraft_plugins::effect::PREFIX)
        && vectorcraft_render::effects::effect_info(effect).is_some_and(|info| info.defaults.get("color").is_some_and(Value::is_string))
}

/// The color that built-in effect `effect` draws with `params`: their `color`, else the effect's
/// default color. `None` when the effect has no `color` parameter ([`effect_takes_color`]) or
/// `params` hold a `color` it can't read ([`is_effect_color`]).
pub(crate) fn effect_color(effect: &str, params: &Value) -> Option<vectorcraft_color::Color> {
    if !effect_takes_color(effect) || params.get("color").is_some_and(|v| !is_effect_color(v)) {
        return None;
    }
    let merged = vectorcraft_render::effects::merged_params(effect, params);
    Some(vectorcraft_render::effects::color_param(&merged, vectorcraft_color::Color::BLACK))
}

/// The `channel` in `params` of Levels or Curves (`effect`), as command `id` was given it: a
/// parameter error naming the channels unless the effect reads it
/// ([`vectorcraft_render::effects::is_channel`]); the effect draws any other value as RGB.
/// `effect.apply` and `effect.setParams` run this themselves before they edit, as they run
/// [`check_effect_color`].
pub(crate) fn check_effect_channel(id: &str, effect: &str, params: &Value) -> Result<()> {
    let key = "channel";
    let Some(v) = params.get(key) else { return Ok(()) };
    if !matches!(effect, "adjust.levels" | "adjust.curves") || v.as_str().is_some_and(vectorcraft_render::effects::is_channel) {
        return Ok(());
    }
    Err(bad(id, format!("`{key}` must be one of {}", vectorcraft_render::effects::CHANNELS.join(", "))))
}

/// The `mode` in `params` of Drop Shadow, Inner Glow or Outer Glow (`effect`), as command `id` was
/// given it: a parameter error naming the blend modes unless the effect reads it as one
/// ([`vectorcraft_render::effects::parse_blend_mode`]); an older step with another value still replays in Normal.
fn check_effect_blend(id: &str, effect: &str, params: &Value) -> Result<()> {
    use vectorcraft_render::effects;
    let key = "mode";
    let Some(v) = params.get(key) else { return Ok(()) };
    if !effects::takes_blend_mode(effect, key) || v.as_str().and_then(effects::parse_blend_mode).is_some() {
        return Ok(());
    }
    let modes: Vec<String> = vectorcraft_color::BlendMode::ALL.into_iter().map(effects::blend_mode_id).collect();
    Err(bad(id, format!("`{key}` must be one of {}", modes.join(", "))))
}

/// The Blur Center (`centerX`, `centerY`) in `params` of Radial Blur (`effect`), as command `id`
/// was given it: a parameter error unless each is a number from 0 to 1 (a share of the object's
/// bounds). `effect.apply` and `effect.setParams` run this themselves before they edit, as they
/// run [`check_effect_channel`].
pub(crate) fn check_effect_center(id: &str, effect: &str, params: &Value) -> Result<()> {
    if effect != "blur.radial" {
        return Ok(());
    }
    for key in ["centerX", "centerY"] {
        if params.get(key).is_some_and(|v| !v.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x))) {
            return Err(bad(id, format!("`{key}` must be a number from 0 to 1")));
        }
    }
    Ok(())
}

/// The object options of a PDF export, key by key: the Save PDF settings as a preset stores them,
/// with the passwords it leaves out.
fn pdf_option_tree() -> Value {
    let mut tree = serde_json::to_value(vectorcraft_pdf::PdfSettings::default()).unwrap_or_default();
    if let Some(security) = tree.get_mut("security").and_then(Value::as_object_mut) {
        security.extend(["openPassword", "permissionsPassword"].map(|k| (k.to_string(), Value::Null)));
    }
    tree
}

/// The parameter error of command `id` for `key`, a key with the objects it is in (`marks.ofset`),
/// when a key those objects take is near it: `near`, written the same way (`marks.offset`). Each
/// is one value of the message, so a catalog can match the message and translate it.
fn misspelled(id: &str, key: &str, near: &str) -> crate::EngineError {
    bad(id, format!("unknown parameter `{key}`; did you mean `{near}`?"))
}

/// `given`, the object at `within` (`marks.`), has only keys of `schema`, the objects inside it too.
fn check_option_tree(id: &str, within: &str, given: &serde_json::Map<String, Value>, schema: &serde_json::Map<String, Value>) -> Result<()> {
    for (key, value) in given {
        match (schema.get(key), value) {
            (None, _) => {
                let keys: Vec<&str> = schema.keys().map(String::as_str).collect();
                let near = nearest(key, &keys);
                let key = format!("{within}{}", shown_key(key));
                return Err(match near {
                    Some(near) => misspelled(id, &key, &format!("{within}{near}")),
                    None => {
                        let (object, keys) = (within.trim_end_matches('.'), keys.join(", "));
                        bad(id, format!("unknown parameter `{key}`; `{object}` takes: {keys}"))
                    }
                });
            }
            (Some(Value::Object(inner)), Value::Object(value)) => check_option_tree(id, &format!("{within}{key}."), value, inner)?,
            _ => {}
        }
    }
    Ok(())
}

/// `given`, the options object at `within` (`""` for the params themselves, `options.`,
/// `formats[0].`), has only `keys`, and only their own keys in the PDF and EPS object options
/// (`trees`). `why_not` says why a key that is not near any of `keys` is refused, and where the
/// keys are listed.
pub(super) fn check_option_keys(
    id: &str,
    within: &str,
    given: &serde_json::Map<String, Value>,
    keys: &[&str],
    why_not: &str,
    trees: &Value,
) -> Result<()> {
    for (key, value) in given {
        if !keys.contains(&key.as_str()) {
            return Err(unknown_option(id, within, key, keys, why_not));
        }
        if let (Some(Value::Object(schema)), Value::Object(value)) = (trees.get(key), value) {
            check_option_tree(id, &format!("{within}{key}."), value, schema)?;
        }
    }
    Ok(())
}

/// The parameter error of command `id` for `key` of the object at `within`, which takes `keys`: with the nearest of
/// them, when one is near, or with `why_not`.
fn unknown_option(id: &str, within: &str, key: &str, keys: &[&str], why_not: &str) -> crate::EngineError {
    let near = nearest(key, keys);
    let key = format!("{within}{}", shown_key(key));
    match near {
        Some(near) => misspelled(id, &key, &format!("{within}{near}")),
        None => bad(id, format!("unknown parameter `{key}`; {why_not}")),
    }
}

/// `given`, the values that command `id` has for a plug-in at `within` (`params.`, `formats[0].params.`), names only
/// parameters that the plug-in's manifest declares (`declared`). A name that one of the objects `stored` has passes:
/// they are values that the document keeps for the plug-in from an earlier version of it. So does every name in a saved
/// step that plays.
pub(crate) fn check_plugin_params(
    id: &str,
    within: &str,
    declared: &[(String, vectorcraft_plugins::Param)],
    given: &Value,
    stored: &[&Value],
) -> Result<()> {
    let Value::Object(given) = given else { return Ok(()) };
    if super::is_reading_saved_step() {
        return Ok(());
    }
    let names: Vec<&str> = declared.iter().map(|(name, _)| name.as_str()).collect();
    let taken = |key: &str| names.contains(&key) || stored.iter().any(|kept| kept.get(key).is_some());
    let Some(key) = given.keys().find(|key| !taken(key)) else { return Ok(()) };
    let why = if names.is_empty() {
        "the plug-in takes no parameters".to_string()
    } else {
        format!("`{}` takes: {}", within.trim_end_matches('.'), names.join(", "))
    };
    Err(unknown_option(id, within, key, &names, &why))
}

/// The object in which command `id` takes settings that it also takes beside it (the `options` of the
/// flattener commands, the `settings` of a web preset) is an object with only the keys of those
/// settings, or null. So are the `settings` of the print commands ([`check_print_settings`]).
fn check_settings_object(id: &str, params: &Value) -> Result<()> {
    let (key, within) = match id {
        "print.setup" | "print.preview" | "file.print" | "print.presets.save" | "print.tiling" => return check_print_settings(id, params),
        "object.flattenTransparency" | "flattener.preview" | "flattener.presets.save" => ("options", "options."),
        "webExport.presets.save" => ("settings", "settings."),
        _ => return Ok(()),
    };
    let given = match params.get(key) {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::Object(given)) => given,
        Some(_) => return Err(bad(id, format!("`{key}` must be an object"))),
    };
    let defaults = if key == "options" {
        serde_json::to_value(super::FlattenOptions::default())
    } else {
        serde_json::to_value(super::webexport::WebSettings::default())
    }
    .map_err(|e| bad(id, format!("cannot read the default `{key}`: {e}")))?;
    let mut keys: Vec<&str> = defaults.as_object().into_iter().flat_map(|o| o.keys().map(String::as_str)).collect();
    if key == "settings" {
        keys.push("preset");
    }
    let why = format!("`{key}` takes: {}", keys.join(", "));
    let trees = if key == "settings" { color_table_tree() } else { Value::Null };
    check_option_keys(id, within, given, &keys, &why, &trees)
}

/// The `settings` of a print command have only the keys of the print settings, in `marks`, `output`, `output.inks`
/// and the other objects too. The command itself refuses `settings` that are not an object.
fn check_print_settings(id: &str, params: &Value) -> Result<()> {
    const INK: [&str; 5] = ["name", "print", "frequency", "angle", "convertToProcess"];
    let Some(Value::Object(given)) = params.get("settings") else { return Ok(()) };
    // test-lint: allow letter-paper only the keys of the settings are read
    let mut tree = serde_json::to_value(vectorcraft_pdf::PrintSettings::default()).unwrap_or_default();
    // The settings are written without these two while they have no value. The options are named by the printer's driver.
    if let Some(settings) = tree.as_object_mut() {
        settings.insert("printerOptions".into(), Value::Null);
    }
    if let Some(advanced) = tree.get_mut("advanced").and_then(Value::as_object_mut) {
        advanced.insert("bitmapResolution".into(), Value::Null);
    }
    let Some(schema) = tree.as_object() else { return Ok(()) };
    check_option_tree(id, "settings.", given, schema)?;
    let inks = given.get("output").and_then(|output| output.get("inks")).and_then(Value::as_array);
    for (i, ink) in inks.into_iter().flatten().enumerate() {
        if let Some(ink) = ink.as_object() {
            let why = format!("an ink takes: {}", INK.join(", "));
            check_option_keys(id, &format!("settings.output.inks[{i}]."), ink, &INK, &why, &Value::Null)?;
        }
    }
    Ok(())
}

/// The `colorTable` of a web export, key by key. The keys of its `shifted` are colors.
fn color_table_tree() -> Value {
    let mut table = serde_json::to_value(super::webexport::ColorTable::default()).unwrap_or_default();
    if let Some(shifted) = table.get_mut("shifted") {
        *shifted = Value::Null;
    }
    serde_json::json!({ "colorTable": table })
}

/// The `colorTable` of a command that takes one, as its description `doc` says, has only the keys of a color table.
fn check_color_table(id: &str, doc: &'static str, params: &Value) -> Result<()> {
    let Some(Value::Object(given)) = params.get("colorTable") else { return Ok(()) };
    match color_table_tree().get("colorTable") {
        Some(Value::Object(schema)) if takes_key(doc, "colorTable") => check_option_tree(id, "colorTable.", given, schema),
        _ => Ok(()),
    }
}

/// Why an export option that no format reads is refused.
const NO_FORMAT: &str = "no format takes it (see document.formats)";

/// Why a save option that no save format reads is refused.
const NO_SAVE_FORMAT: &str = "no save format takes it (see file.formatOptions)";

/// The format ids Export for Screens writes in this build: the writable formats, those exporter
/// plug-ins add included, but those it doesn't write.
pub fn screen_formats() -> Vec<&'static str> {
    use super::fileio::{FORMATS, plugin_formats, writes_for_screens};
    let added = plugin_formats();
    FORMATS.iter().chain(added.iter().copied()).filter(|f| writes_for_screens(f)).map(|f| f.id).collect()
}

/// The keys a format row of Export for Screens, and the settings of a format, take: the row's own
/// (`format`, `scale`…), `includeArtboardFill` and `richBlack`, which the encoders read from a
/// row's options (`with_artboard_fills`, the render options), `params`, an exporter plug-in's own,
/// and a key some format reads, as `document.export` takes them.
fn screen_option_keys() -> Vec<&'static str> {
    use super::fileio::{FORMATS, SCREEN_ROW_KEYS};
    let mut keys: Vec<&str> = SCREEN_ROW_KEYS.to_vec();
    keys.extend(["includeArtboardFill", "richBlack", "params"]);
    keys.extend(FORMATS.iter().filter(|f| f.write).flat_map(|f| f.options).map(|o| o.name));
    keys
}

/// A format row of Export for Screens without the keys the export refuses in it
/// ([`check_screen_rows`]), inside `marks`, `svg` and the other object options too: a saved row
/// that holds a key that is no longer read loads without it, and without a parameter that the exporter
/// plug-in of its format does not declare. The settings of a format go through
/// [`drop_unread_format_settings`].
pub fn drop_unread_row_options(row: &mut serde_json::Map<String, Value>) {
    let exporter = exporter(row.get("format").and_then(Value::as_str), None);
    drop_unread_options(row, exporter.as_deref());
}

/// The exporter plug-in that writes `format` (an id or extension), or else the file at `path`.
fn exporter(format: Option<&str>, path: Option<&str>) -> Option<std::sync::Arc<vectorcraft_plugins::Plugin>> {
    let format = super::fileio::writable_format(format, path).ok()?;
    vectorcraft_plugins::export::by_format(format.id)
}

/// [`drop_unread_row_options`] of a row or settings whose format `exporter` writes, when a plug-in does.
fn drop_unread_options(row: &mut serde_json::Map<String, Value>, exporter: Option<&vectorcraft_plugins::Plugin>) {
    fn retain_tree(o: &mut serde_json::Map<String, Value>, schema: &serde_json::Map<String, Value>) {
        o.retain(|k, _| schema.contains_key(k));
        for (k, v) in o.iter_mut() {
            if let (Some(Value::Object(inner)), Value::Object(v)) = (schema.get(k), v) {
                retain_tree(v, inner);
            }
        }
    }
    let keys = screen_option_keys();
    row.retain(|k, _| keys.contains(&k.as_str()));
    let trees = screen_option_trees();
    for (k, v) in row.iter_mut() {
        if let (Some(Value::Object(schema)), Value::Object(v)) = (trees.get(k), v) {
            retain_tree(v, schema);
        }
    }
    if let (Some(plugin), Some(params)) = (exporter, row.get_mut("params")) {
        drop_undeclared_params(plugin, params);
    }
}

/// `params`, the values saved for `plugin`, without those that its manifest does not declare.
pub fn drop_undeclared_params(plugin: &vectorcraft_plugins::Plugin, params: &mut Value) {
    if let Value::Object(params) = params {
        let declared = &plugin.manifest().params;
        params.retain(|name, _| declared.iter().any(|(declared, _)| declared == name));
    }
}

/// The settings of format `format` in Export for Screens without the keys the export refuses in them
/// ([`drop_unread_row_options`]) and without a row's own keys (`ppi`, `scale`, `suffix`…), which
/// only a row of `formats` sets. DXF and DWG settings keep `scale`, an option of the drawing.
pub fn drop_unread_format_settings(format: &str, settings: &mut serde_json::Map<String, Value>) {
    settings.retain(|k, _| !super::fileio::is_screen_row_key(format, k));
    drop_unread_options(settings, exporter(Some(format), None).as_deref());
}

/// [`option_trees`] of Export for Screens: its remembered settings mark PDF security whose
/// passwords were left out with `security.passwordRequired`, which the export reads.
fn screen_option_trees() -> Value {
    let mut trees = option_trees();
    if let Some(security) = trees.get_mut("security").and_then(Value::as_object_mut) {
        security.insert("passwordRequired".into(), Value::Null);
    }
    trees
}

/// The object options an export or save checks key by key: PDF's `marks`, `bleed` and the others,
/// the flattener's, and SVG's `svg` with the artboard keys it may carry.
fn option_trees() -> Value {
    let mut trees = pdf_option_tree();
    if let Some(tree) = trees.as_object_mut() {
        tree.insert("flattener".into(), serde_json::to_value(super::flatten::FlattenOptions::default()).unwrap_or_default());
        // Serialized defaults omit optional overrides such as units; the registry lists every key.
        let svg = super::fileio::FORMATS.iter().find(|f| f.id == "svg").into_iter().flat_map(|f| f.options);
        let svg = svg.filter(|o| o.name != "svg").map(|o| (o.name.to_string(), Value::Null)).collect();
        tree.insert("svg".into(), Value::Object(svg));
    }
    trees
}

/// The format rows (`formats`) and the per-format `settings` of Export for Screens params `p`, at
/// `within` (`settings.` in `document.exportPresets.save`). A row, and the settings of a format,
/// take [`screen_option_keys`]; `settings` takes the formats Export for Screens writes. The `params` of a
/// format that an exporter plug-in writes take the parameters it declares ([`check_exporter_params`]),
/// unless `plugins_change`.
fn check_screen_rows(id: &str, within: &str, p: &serde_json::Map<String, Value>, plugins_change: bool) -> Result<()> {
    let keys = screen_option_keys();
    let trees = &screen_option_trees();
    if let Some(Value::Array(rows)) = p.get("formats") {
        for (i, row) in rows.iter().enumerate() {
            if let Value::Object(row) = row {
                let within = format!("{within}formats[{i}].");
                check_option_keys(id, &within, row, &keys, NO_FORMAT, trees)?;
                if !plugins_change {
                    check_exporter_params(id, &within, row, row.get("format").and_then(Value::as_str))?;
                }
            }
        }
    }
    if let Some(Value::Object(settings)) = p.get("settings") {
        let formats = screen_formats();
        for (format, options) in settings {
            if !formats.contains(&format.as_str()) {
                let near = nearest(format, &formats);
                let key = format!("{within}settings.{}", shown_key(format));
                return Err(match near {
                    Some(near) => misspelled(id, &key, &format!("{within}settings.{near}")),
                    None => {
                        let (object, keys) = (format!("{within}settings"), formats.join(", "));
                        bad(id, format!("unknown parameter `{key}`; `{object}` takes: {keys}"))
                    }
                });
            }
            if let Value::Object(options) = options {
                let within = format!("{within}settings.{format}.");
                check_option_keys(id, &within, options, &keys, NO_FORMAT, trees)?;
                if !plugins_change {
                    check_exporter_params(id, &within, options, Some(format))?;
                }
            }
        }
    }
    Ok(())
}

/// The `params` in `given`, the options at `within` of an export, name only parameters that the exporter plug-in
/// writing `format`, or else the file at the `path` in `given`, declares. Without such a plug-in they pass.
pub fn check_exporter_params(id: &str, within: &str, given: &serde_json::Map<String, Value>, format: Option<&str>) -> Result<()> {
    let Some(params) = given.get("params") else { return Ok(()) };
    match exporter(format, given.get("path").and_then(Value::as_str)) {
        Some(plugin) => check_plugin_params(id, &format!("{within}params."), &plugin.manifest().params, params, &[]),
        None => Ok(()),
    }
}

/// The options of an export or save command `id`. `document.export`, `document.exportSelection`
/// and `document.serialize` take a key that some format reads (one object can carry several
/// formats' options; `document.formats` lists them). `document.exportPdf`, `document.pdfSettings`
/// and `pdf.preset.save` take a key that PDF reads, `document.exportEps` one that EPS reads and
/// `document.exportDxf` one that DXF reads. `document.save`, `file.saveAs`, `file.saveCopy` and
/// `file.saveAsTemplate` take, beside the path and in `options`, a key that some save format
/// reads. `document.exportForScreens` takes the keys it reads, and checks its format rows and
/// settings ([`check_screen_rows`]), as `document.exportPresets.save` does in its `settings` and
/// `assets.export` and `assets.settings.set` do in theirs.
/// Where a command takes `marks`, `bleed`, `flattener`, `svg` or another object option of PDF,
/// EPS or SVG, only the object's own keys pass ([`option_trees`]). The `params` of a format that an
/// exporter plug-in writes take the parameters it declares, unless `plugins_change`. Saved presets are not
/// checked: one with a key that is no longer read keeps loading.
fn check_export_options(id: &str, params: &Value, plugins_change: bool) -> Result<()> {
    use super::fileio::{FORMATS, SAVE_FORMATS, SCREEN_PARAM_KEYS, TEMPLATE_FORMATS, dxf, eps, pdf};
    let Value::Object(given) = params else { return Ok(()) };
    match (id, given.get("settings")) {
        ("document.exportForScreens", _) => {
            if let Some(key) = given.keys().find(|k| !SCREEN_PARAM_KEYS.contains(&k.as_str())) {
                return Err(unknown(id, key, &SCREEN_PARAM_KEYS));
            }
            return check_screen_rows(id, "", given, plugins_change);
        }
        ("document.exportPresets.save", Some(Value::Object(settings))) => {
            let why = format!("`settings` takes: {}", SCREEN_PARAM_KEYS.join(", "));
            check_option_keys(id, "settings.", settings, &SCREEN_PARAM_KEYS, &why, &Value::Null)?;
            return check_screen_rows(id, "settings.", settings, plugins_change);
        }
        // Export Assets exports with, and stores, Export for Screens' format rows and settings.
        ("assets.export" | "assets.settings.set", _) => return check_screen_rows(id, "", given, plugins_change),
        ("pdf.preset.save", _) if given.contains_key("tagged") => {
            return Err(bad(id, "a PDF preset doesn't keep `tagged`: give it to the export (document.exportPdf)"));
        }
        _ => {}
    }
    let mut keys: Vec<&str> = vec!["path", "format", "acknowledgeLoss"];
    // A save's `options` and the keys they take.
    let mut inner: Option<(&serde_json::Map<String, Value>, Vec<&str>)> = None;
    let why_not = match id {
        "document.save" | "file.saveAs" | "file.saveCopy" | "file.saveAsTemplate" => {
            let saved = FORMATS.iter().filter(|f| SAVE_FORMATS.contains(&f.id) || TEMPLATE_FORMATS.contains(&f.id));
            let options: Vec<&str> = saved.flat_map(|f| f.options).map(|o| o.name).collect();
            if let Some(Value::Object(o)) = given.get("options") {
                inner = Some((o, options.clone()));
            }
            keys.extend(["options", "modified", "useRememberedOptions", "rememberCompression"]);
            keys.extend(options);
            NO_SAVE_FORMAT
        }
        "document.export" | "document.exportSelection" | "document.serialize" => {
            keys.extend(super::fileio::EXPORT_PARAMS);
            keys.extend(FORMATS.iter().filter(|f| f.write).flat_map(|f| f.options).map(|o| o.name));
            if !plugins_change {
                let format = given.get("format").and_then(Value::as_str).or_else(|| (id == "document.serialize").then_some("vectorcraft"));
                check_exporter_params(id, "", given, format)?;
            }
            NO_FORMAT
        }
        "document.exportPdf" | "document.pdfSettings" | "pdf.preset.save" => {
            keys.push("includeArtboardFill");
            keys.extend(pdf::OPTIONS.iter().map(|o| o.name));
            match id {
                "document.pdfSettings" => keys.push("includeDocument"),
                "pdf.preset.save" => keys.extend(["name", "newName", "description"]),
                _ => {}
            }
            "PDF doesn't take it (see document.formats)"
        }
        "document.exportEps" => {
            keys.push("includeArtboardFill");
            keys.extend(eps::OPTIONS.iter().map(|o| o.name));
            "EPS doesn't take it (see document.formats)"
        }
        "document.exportDxf" => {
            keys.extend(dxf::OPTIONS.iter().map(|o| o.name));
            "DXF doesn't take it (see document.formats)"
        }
        _ => return Ok(()),
    };
    let trees = option_trees();
    if let Some((o, options)) = inner {
        check_option_keys(id, "options.", o, &options, NO_SAVE_FORMAT, &trees)?;
    }
    check_option_keys(id, "", given, &keys, why_not, &trees)
}

/// The `acknowledgeLoss` of a save, which can list files, or of an export to the file at its `path`
/// ([`super::fileio::check_acknowledge_loss`]). The exports that name their files themselves and those
/// of a font check theirs as they run.
fn check_loss_answer(id: &str, params: &Value) -> Result<()> {
    let lists = match id {
        "document.save" | "file.saveAs" | "file.saveCopy" | "file.saveAsTemplate" => true,
        "document.export"
        | "document.exportSelection"
        | "document.exportPdf"
        | "document.exportEps"
        | "document.exportDxf"
        | "document.exportForOffice"
        | "cut.export"
        | "file.print" => false,
        _ => return Ok(()),
    };
    super::fileio::check_acknowledge_loss(params, id, lists)
}

/// [`check_object`], [`check_keys`], [`check_file_values`], [`check_exclusive_keys`] and [`check_member_keys`] for an engine command, the steps of a `command.batch` or an
/// `action.batch` included, [`check_effect_params`] for the effect that `effect.apply` adds or `addon.color.filter` uses, and
/// [`check_export_options`] and [`check_loss_answer`] for a save or an export. A command the engine doesn't have passes: running it reports that.
/// A batch step with a plug-in command's id gets [`check_object`] even so: an earlier step may install its plug-in.
pub fn check_params(id: &str, params: &Value) -> Result<()> {
    check_params_in(id, params, false, &mut false)
}

/// Whether the word at `key` of an `effect.setParams` is `earlier`, which says that a value counts as
/// it did in earlier versions, and not `now`. A missing or null word is `now`.
fn counts_as_earlier(id: &str, params: &Value, key: &str, now: &str, earlier: &str) -> Result<bool> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(word) if word == earlier => Ok(true),
        Some(word) if word == now => Ok(false),
        Some(_) => Err(bad(id, format!("`{key}` must be {now} or {earlier}"))),
    }
}

/// Whether the `effect.setParams` angle is clockwise. A missing or null word uses the default.
pub(crate) fn scribble_angle_is_clockwise(id: &str, params: &Value) -> Result<bool> {
    counts_as_earlier(id, params, "scribbleAngle", "counterclockwise", "clockwise")
}

/// Whether the `effect.setParams` amount moves an anchor half as far. A missing or null word uses the
/// default.
pub(crate) fn pucker_bloat_amount_is_half(id: &str, params: &Value) -> Result<bool> {
    counts_as_earlier(id, params, "puckerBloatAmount", "full", "half")
}

/// Refuses an unknown word that says how an `effect.setParams` counts a value.
fn check_effect_value_words(id: &str, params: &Value) -> Result<()> {
    scribble_angle_is_clockwise(id, params)?;
    pucker_bloat_amount_is_half(id, params)?;
    Ok(())
}

/// Allows only `full` beside an applied Pucker & Bloat amount. Missing and null words use `full`.
fn check_applied_amount_word(id: &str, params: &Value) -> Result<()> {
    let word = params.get("puckerBloatAmount").filter(|word| !word.is_null() && *word != "full");
    if word.is_some() && super::effectcmd::requested_effect(params) == Some(vectorcraft_doc::pucker_bloat::PUCKER_BLOAT) {
        return Err(bad(id, "`puckerBloatAmount` must be full"));
    }
    Ok(())
}

/// Refuses an unknown `scribbleAngle` or `puckerBloatAmount` word in the saved step `(id, params)`, or
/// in a step or the preview of a saved batch, before the first step runs: a batch that stops later
/// leaves the files it wrote. Keys that a command no longer reads still pass, as in
/// [`check_saved_file_values`].
pub(crate) fn check_saved_effect_value_words(id: &str, params: &Value) -> Result<()> {
    match id {
        "effect.setParams" => return check_effect_value_words(id, params),
        "effect.apply" | "appearance.addEffect" => return check_applied_amount_word(id, params),
        _ => {}
    }
    if !matches!(id, "command.batch" | "action.batch") {
        return Ok(());
    }
    if let Some(preview) = params.get("preview") {
        check_saved_effect_value_words(preview["command"].as_str().unwrap_or_default(), &preview["params"])?;
    }
    for (i, step) in params.get("commands").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let step_id = step["command"].as_str().unwrap_or_default();
        check_saved_effect_value_words(step_id, &step["params"]).map_err(|e| match id {
            "action.batch" => bad(id, super::fileio::action_step(i, step_id, &e.to_string())),
            _ => e,
        })?;
    }
    Ok(())
}

/// Checks the switches of a command that applies an effect, that `effect` is a text or null, the values it gives the
/// effect and the word beside its amount. The values of a plug-in's effect are checked only as the command runs if
/// `plugins_change`, and the type of `effect` only outside a saved step.
fn check_applied_effect(id: &str, params: &Value, plugins_change: bool) -> Result<()> {
    super::check_switches(params, &[super::effectcmd::DEFAULT_ON_ART], id)?;
    if !super::is_reading_saved_step() {
        super::text_or_null(params, "effect", id)?;
    }
    if let (Some(effect), Some(given)) = (super::effectcmd::requested_effect(params), params.get("params"))
        && !(plugins_change && effect.starts_with(vectorcraft_plugins::effect::PREFIX))
    {
        check_effect_params(id, effect, given)?;
    }
    check_applied_amount_word(id, params)
}

/// Checks the values that a command gives a color adjustment whose result it writes into the colors. Any other
/// `effect` is the command's to report.
fn check_filter_effect(id: &str, params: &Value) -> Result<()> {
    match (params.get("effect").and_then(Value::as_str), params.get("params")) {
        (Some(effect), Some(given)) if vectorcraft_render::effects::is_adjustment(effect) => check_effect_params(id, effect, given),
        _ => Ok(()),
    }
}

/// Check each step of a top-level batch, those of an `action.batch` in it included, and each basic shape in a
/// bounded drawing trail. `plugins_change` says whether the installed plug-ins can change before the command runs, and
/// is set when the command can change them: the parameters that a plug-in declares are then checked only as it runs.
fn check_params_in(id: &str, params: &Value, in_batch: bool, plugins_change: &mut bool) -> Result<()> {
    let of_plugin = super::plugin::is_command_id(id);
    let Some(spec) = find_command(id).filter(|_| !(of_plugin && *plugins_change)) else {
        return if in_batch && of_plugin { check_object(&shown_key(id), params) } else { Ok(()) };
    };
    // Before the checks below read a key.
    check_object(id, params)?;
    if matches!(id, "effect.apply" | "appearance.addEffect") {
        check_applied_effect(id, params, *plugins_change)?;
    } else if id == "effect.setParams" {
        check_effect_value_words(id, params)?;
    } else if id == "addon.color.filter" {
        check_filter_effect(id, params)?;
    }
    // Which effect a step of a batch edits is known only when it runs, but no effect takes a file named by anything but text.
    if id == "effect.setParams"
        && let Some(texture) = params.get("params").and_then(|given| given.get(vectorcraft_render::effects::pixel::TEXTURE_IMAGE))
        && texture.is_object()
    {
        super::effectcmd::check_texture_type(id, texture)?;
    }
    check_export_options(id, params, *plugins_change)?;
    check_loss_answer(id, params)?;
    // Ungroup's switch is checked before `ids` selects anything and before a batch's first step.
    if id == "object.ungroup" {
        super::switch_or(params, "includeClipGroups", false, id)?;
    }
    // Expand as Wireframes's switch is checked before a batch's first step.
    if id == "effect.expandAsWireframes" {
        super::wireframe::check_params(params)?;
    }
    // Release's switch is checked before a batch's first step.
    if id == "object.repeat.release" {
        super::switch_or(params, "selectShapesOnly", false, id)?;
    }
    check_keys(id, spec.params, params)?;
    check_settings_object(id, params)?;
    check_color_table(id, spec.params, params)?;
    if !*plugins_change {
        super::plugin::check_keys(id, params)?;
    }
    check_file_values(id, spec.params, params)?;
    check_exclusive_keys(id, params)?;
    check_member_keys(id, params)?;
    if in_batch {
        crate::schemas::check(spec, params, false)?;
        match id {
            crate::font_specimen::COMMAND => crate::font_specimen::check_explicit_options(params)?,
            "document.exportFont" => crate::font_export::check_explicit_options(params)?,
            "document.exportFontFeatures" => crate::font_export::check_feature_file_options(params)?,
            #[cfg(not(target_arch = "wasm32"))]
            crate::font_install::INSTALL => crate::font_install::check_explicit_options(params)?,
            "document.exportFontCollection" => crate::font_collection::check_explicit_options(params)?,
            _ => {}
        }
    }
    // A batch with `discard: true` checks its preview as a step, and a batch preview's own steps, before
    // it ends an open preview.
    if id == "command.batch"
        && !in_batch
        && let Some(preview) = params.get("preview")
        && let Some(preview_id) = preview.get("command").and_then(Value::as_str)
    {
        check_params_in(preview_id, preview.get("params").unwrap_or(&Value::Null), preview_id != "command.batch", plugins_change)?;
    }
    let steps = match id {
        "shape.drawTrail" => Some(super::fileio::checked_shape_trail_steps(params)?),
        // A nested `action.batch` checks its steps only as it runs, after the steps before it wrote their files.
        "command.batch" | "action.batch" if !in_batch || id == "action.batch" => params.get("commands").and_then(Value::as_array).map(Vec::as_slice),
        _ => None,
    };
    let empty = Value::Object(Default::default());
    for (i, step) in steps.into_iter().flatten().enumerate() {
        if let Some(step_id) = step.get("command").and_then(Value::as_str) {
            let step_params = step.get("params").filter(|p| !p.is_null()).unwrap_or(&empty);
            // The batch reads an action's references to art itself.
            let without_references = crate::action_art::without_references(step_params);
            let step_params = without_references.as_ref().unwrap_or(step_params);
            let documented = without_restored_new_art(step_id, step_params, step[super::fileio::RESTORED_SELECTION] == true)?;
            let step_params = documented.as_ref().unwrap_or(step_params);
            let checked = check_params_in(step_id, step_params, true, plugins_change).and_then(|()| match step_id {
                "document.exportFont" | "document.exportFontFeatures" | "document.exportFontCollection" | crate::font_specimen::COMMAND
                    if id == "action.batch" =>
                {
                    crate::font_export::check_batch_path(params, step_params, step_id)
                }
                _ => Ok(()),
            });
            // An `action.batch` names the step it refuses by its place, from 1, as its own checks and its steps' errors do.
            match checked {
                Err(e) if id == "action.batch" => return Err(bad(id, super::fileio::action_step(i, step_id, &e.to_string()))),
                checked => checked?,
            }
        }
    }
    *plugins_change |= super::plugin::changes_installed(id, params);
    Ok(())
}

/// `params` of a batch step that puts the selection back (`restores`), without the new art it names, which only such
/// a step takes and the description of command `id` leaves out, or the parameter error for a list that does not hold
/// object ids. `None` when there is nothing to leave out, as for a `select.typePath` that adds to the selection.
fn without_restored_new_art(id: &str, params: &Value, restores: bool) -> Result<Option<Value>> {
    let replaces = match id {
        "select.set" => true,
        "select.typePath" => params.get("mode").is_none_or(|mode| mode.is_null() || mode == "set"),
        _ => false,
    };
    if !restores || !replaces || params.get(super::select::RESTORED_NEW_ART).is_none() {
        return Ok(None);
    }
    super::ids_param(params, super::select::RESTORED_NEW_ART, id)?;
    let mut documented = params.clone();
    if let Some(given) = documented.as_object_mut() {
        given.remove(super::select::RESTORED_NEW_ART);
    }
    Ok(Some(documented))
}

/// The command id a misspelled `id`, which names no command, most likely meant: the nearest one,
/// when it is near (as [`check_keys`] matches a misspelled key).
pub(crate) fn nearest_command(id: &str) -> Option<&'static str> {
    let ids: Vec<&'static str> = command_specs().iter().map(|c| c.id).collect();
    nearest(id, &ids)
}

/// The error for `id`, which names no command: with the nearest command id, when one is near.
pub(crate) fn unknown_command(id: &str) -> crate::EngineError {
    match nearest_command(id) {
        Some(near) => crate::EngineError::UnknownCommandNear(shown_key(id), near.to_string()),
        None => crate::EngineError::UnknownCommand(shown_key(id)),
    }
}

impl crate::Session {
    /// [`check_params`], and [`check_edited_effect_params`] for the effects `effect.setParams` edits in
    /// this session's document (not as a step of a `command.batch`: what it edits is only there
    /// once the steps before it ran). A batch step that puts the selection back may also name the new art it restores.
    pub fn check_params(&self, id: &str, params: &Value) -> Result<()> {
        let documented = without_restored_new_art(id, params, self.restoring_selection)?;
        // Commands that run during plug-in loading check against the installed plug-ins.
        // Commands that wait check again after loading finishes, and batch steps are checked again as they run.
        let mut plugins_change = self.plugins_loading() && (matches!(id, "command.batch" | "action.batch") || crate::waits_for_plugin_loads(id));
        check_params_in(id, documented.as_ref().unwrap_or(params), false, &mut plugins_change)?;
        if let ("effect.setParams", Some(given)) = (id, params.get("params")) {
            let edited = super::effectcmd::set_params_edited(self, params);
            // Values that a new effect takes are right for every edited effect of its kind. Others are compared with
            // what each edited effect has.
            let mut taken: HashSet<&str> = HashSet::new();
            for (effect, stored) in &edited {
                if taken.contains(effect.as_str()) {
                    continue;
                }
                if check_effect_params(id, effect, given).is_ok() {
                    taken.insert(effect);
                } else {
                    check_edited_effect_params(id, effect, given, &[*stored])?;
                }
            }
        }
        Ok(())
    }
}
