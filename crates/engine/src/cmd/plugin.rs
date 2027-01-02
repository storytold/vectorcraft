//! `plugin.*` commands: sandboxed WebAssembly plug-ins (`vectorcraft-plugins`).
//!
//! Plug-ins are installed with `plugin.install` (kept across restarts in the apps' plug-in folder,
//! [`Session::attach_plugin_store`]) or from every `*.wasm` in the Additional Plug-ins Folder
//! preference, and listed with `plugin.list` / `plugin.info`. Object filters run
//! with `plugin.run` on the selected paths and compound paths (one undo step, transactional: a
//! plug-in that fails leaves the document untouched), and read and write the data they keep with
//! the document ([`vectorcraft_doc::plugin_data`], theirs alone); live-effect plug-ins are applied
//! like any effect (`effect.apply {effect: "plugin.<id>"}`) and drawn by `vectorcraft-effects`;
//! exporters add a file format that `document.export` writes, and importers one that
//! `document.open` reads (`fileio::plugin_formats`); a panel answers the events of its panel with
//! `plugin.panelEvent`, its commands run as one `command.batch` (only those [`panel_may_run`]
//! lets it run, with no file access). A script runs an installed object filter with `plugin.run`,
//! as part of the run's one undo step, and no other command here
//! ([`crate::script::refused_to_scripts`]).
//!
//! A filter may ask for a heavy budget (`Budget::Heavy`: minutes rather than a minute, for routing,
//! packing or simulation), and so may an exporter (more instructions per export, for a machine file
//! that takes far more work than drawing the document). Either installs only once a person agrees,
//! which loading a folder doesn't ask, so folders skip it; the app runs a heavy filter in the
//! background with Cancel ([`FilterRun`]), and a heavy exporter gets its budget wherever the export
//! runs ([`vectorcraft_plugins::export::HEAVY_FUEL`]).
//!
//! A plug-in whose manifest lists permissions installs once a person grants them (recorded with
//! the module's hash and kept in the plug-in store), and a filter does only what they allow:
//! without `doc.read` it is given no objects, without `doc.write` an output that changes the
//! document is refused, and without `state` it neither reads nor writes the data it keeps with
//! the document.
//!
//! `plugin.install {grant, allowHeavy}` takes effect only with an [`InstallApproval`], which no
//! command can set, or in a session started to accept them from requests
//! ([`Session::allow_plugin_grants_from_requests`]).
//!
//! A filter or a live effect may add menu commands of its own (its manifest's `commands`). Each
//! is the command `plugin.<plug-in id>.<command id>` while the plug-in is installed
//! ([`command_specs`], which [`super::find_command`] and the command listings read): under
//! Object › Plug-ins › the plug-in's name (Effect › Plug-ins for a live effect's), journaled so
//! actions record it, and run as a filter run of the plug-in ([`run_command`]) with the command's
//! id in `_context`, its own checked parameters and the plug-in's permissions, as one undo step.
//!
//! A plug-in of API level 2 that lists `progress` may import the host's `vc_progress`,
//! `vc_cancelled` and `vc_log` ([`vectorcraft_plugins::host`]): run inside a
//! [`vectorcraft_doc::cancel::scope`] (the app's heavy filters and background exports), its
//! progress goes to the scope's sink and it sees the scope's Cancel; its log lines go to the log
//! under its id. One that lists `settings` or `cache` may keep settings and a cache of its own
//! (`vc_settings_*`, `vc_cache_*`), in the plug-in store under its id ([`crate::store`]):
//! `plugin.clearCache` empties the cache, `plugin.list` and `plugin.info` give its size
//! (`cacheBytes`), replacing the plug-in keeps both and `plugin.remove` deletes them.
//!
//! A filter whose manifest lists `inputs` (plug-in API level 2) is also given the selected type,
//! images or symbol instances of those kinds, to read only: its output must return each of them
//! unchanged ([`objects::decode_output_with`]). At level 3 its manifest's `writes` lists the kinds
//! among them it may change: type's runs and paragraph styles, an image's transform and opacity,
//! an instance's symbol and transform, and each one's name ([`objects::decode_output_writing`]).
//!
//! The paths and compound paths a filter or a panel is given come with the anchors and segments
//! picked on them with Direct Selection ([`objects::encode_input_picked`]).
//!
//! A filter, or a live effect's command, whose manifest lists `context` (plug-in API level 3) is
//! also given the parts of the active document it names in `_context.document`, whether or not
//! anything is selected: the settings, artboards, layers and swatches, as plain values
//! ([`context`]).
//!
//! A filter may be written in JavaScript ([`vectorcraft_plugins::js`]): `plugin.install {path}`
//! takes its `.vcplugin` manifest and reads the `.js` file the manifest names beside it, and the
//! plug-in store keeps the two as one module.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use serde_json::{Map, Value, json};
use vectorcraft_doc::process_setting::{ProcessSetting, SavedSetting};
use vectorcraft_doc::{Document, Effect, Node, NodeKind};
use vectorcraft_plugins::gradients::GivenGradients;
use vectorcraft_plugins::{Budget, Command, InputScope, Kind, PanelEvent, Plugin, effect, export, objects, panel, registry, safe_mode};

use super::{CommandSpec, EngineError, NodeId, Result, Session, always, bad, cmd, has_doc, ids_param, str_param, switch_or};
use crate::store::{PluginLoad, StoreTurn};

use vectorcraft_plugins::permissions::{self, Grant, GrantToken, Permission};
use vectorcraft_plugins::picked::PickedFiles;

mod context;
mod mapped_art;
mod reshaped;
mod waiting;
pub use context::{CONTEXT_FUEL_PER_ITEM, MAX_CONTEXT_BYTES, MAX_CONTEXT_ITEMS};
#[cfg(test)]
pub(crate) use mapped_art::GeometryLimit;
use mapped_art::GivenSymbols;
pub(crate) use mapped_art::MappedArt;
pub use waiting::{Ready, WaitingRun};

/// What a plug-in error looks like to the user. A run the caller cancelled changed nothing.
fn err(e: vectorcraft_plugins::Error) -> EngineError {
    match e {
        vectorcraft_plugins::Error::Cancelled => EngineError::Cancelled,
        e => EngineError::Other(e.to_string()),
    }
}

/// Under automation read roots, a reply names a file or folder outside them by its name alone.
fn shown_file(path: &str) -> String {
    super::fileio::shown_path(path).into_owned()
}

/// A plug-in turned off for the next launch, or the one a launch stopped at, as a reply shows it: a
/// file outside the automation read roots is named by its file name.
fn shown_item(item: &safe_mode::Item) -> Value {
    let mut v = item.to_json();
    if let Some(file) = item.file.as_deref() {
        v["file"] = json!(shown_file(file));
    }
    v
}

/// JSON description of an installed plug-in.
pub fn describe(p: &Plugin) -> Value {
    let m = p.manifest();
    let mut v = json!({
        "id": m.id, "name": m.name, "version": m.version, "kind": m.kind.name(), "author": m.author, "description": m.description,
        "params": m.params_doc(), "paramsSchema": serde_json::to_value(m).ok().and_then(|v| v.get("params").cloned()),
        "size": p.size(), "source": p.source().map(shown_file),
        "permissions": permissions::names(&m.permissions()), "hash": p.hash(), "api": m.api,
    });
    match m.kind {
        Kind::Effect => v["effect"] = json!(effect::effect_id(&m.id)),
        Kind::Exporter | Kind::Importer => {
            v["format"] = json!(export::format_id(&m.id));
            v["extensions"] = json!(m.extensions);
            if m.place {
                v["place"] = json!(true);
            }
            if m.reads_parts {
                v["readsParts"] = json!(true);
            }
        }
        Kind::Tool => {
            let shown = vectorcraft_tools::plugin_tool::info(p);
            v["tool"] = json!(shown.map(|t| t.id));
            v["toolGroup"] = json!(m.tool_group);
            v["icon"] = json!(shown.map(|t| t.icon));
            v["ownIcon"] = json!(m.icon_svg.is_some());
            v["cursor"] = json!(m.cursor.as_deref().or_else(|| vectorcraft_plugins::tool::CURSORS.first().copied()));
        }
        Kind::Filter | Kind::Generator | Kind::Panel => {}
    }
    if m.budget == Budget::Heavy {
        v["budget"] = json!("heavy");
    }
    if !m.inputs.is_empty() {
        v["inputs"] = json!(m.inputs);
    }
    if !m.input_scope.is_selection() {
        v["inputScope"] = json!(m.input_scope);
    }
    if !m.output_kinds.is_empty() {
        v["outputKinds"] = json!(m.output_kinds);
    }
    if !m.writes.is_empty() {
        v["writes"] = json!(m.writes);
    }
    if !m.delete_inputs.is_empty() {
        v["deleteInputs"] = json!(m.delete_inputs);
    }
    if !m.context.is_empty() {
        v["context"] = json!(m.context);
    }
    if m.paint_output {
        v["paintOutput"] = json!(true);
    }
    if m.appearance_output {
        v["appearanceOutput"] = json!(true);
    }
    if !m.events.is_empty() {
        v["events"] = json!(m.events);
    }
    if let Some(script) = p.script() {
        v["runtime"] = json!(m.runtime.name());
        v["script"] = json!(script);
    }
    if !m.command_allowlist.is_empty() {
        v["commandAllowlist"] = json!(m.command_allowlist);
    }
    if !m.commands.is_empty() {
        let commands: Vec<Value> = m
            .commands
            .iter()
            .map(|c| {
                let run = m.for_command(c);
                let mut entry = json!({"id": c.id, "command": command_id(&m.id, &c.id), "label": c.shown_label(), "params": run.params_doc(),
                       "paramsSchema": serde_json::to_value(&run).ok().and_then(|v| v.get("params").cloned())});
                if let Some(scope) = c.input_scope {
                    entry["inputScope"] = json!(scope);
                }
                if let Some(place) = &c.place {
                    let mut menu = json!({"path": place.path});
                    if let Some(after) = &place.after {
                        menu["after"] = json!(permissions::display_text(after, permissions::MAX_SHOWN_NAME));
                    }
                    if placed_menu(p, c).is_none() {
                        menu["placed"] = json!(false);
                    }
                    entry["menu"] = menu;
                }
                if !c.context.is_empty() {
                    entry["menu"]["context"] = json!(c.context);
                }
                entry
            })
            .collect();
        v["commands"] = json!(commands);
    }
    v
}

/// The selection IDs of a completed background filter in the replay journal.
pub const RESOLVED_SELECTION_IDS: &str = "_resolvedSelectionIds";
const RECORDED_DECLARED_SCOPE: &str = "_pluginDeclaredInputScope";
/// Marks the recorded step of a run that was given picked files ([`Session::hand_plugin_files`]).
/// The files were for that run only, so the step fails when it runs again instead of running
/// without them.
const RECORDED_PICKED_FILES: &str = "_pluginPickedFiles";

/// The plug-in's own parameters from command params: `params` if given, else the top-level keys
/// minus the ones the command itself uses.
pub fn plugin_params(p: &Value) -> Value {
    if let Some(v) = p.get("params") {
        return v.clone();
    }
    match p {
        Value::Object(m) => {
            Value::Object(m.iter().filter(|(k, _)| !matches!(k.as_str(), "id" | "ids")).map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        _ => Value::Object(Map::new()),
    }
}

fn plugin_by_id(cmd: &str, p: &Value) -> Result<Arc<Plugin>> {
    let id = str_param(p, "id").ok_or_else(|| bad(cmd, "missing `id` (see plugin.list)"))?;
    registry::get(id).ok_or_else(|| err(vectorcraft_plugins::Error::NotFound(id.into())))
}

/// One run of an object filter, split so the plug-in can compute away from the session: made from
/// the active document ([`FilterRun::prepare`]), run on any thread ([`FilterRun::run`] touches no
/// document), then handed in ([`FilterRun::hand_in`]) for `plugin.run` to apply instead of running
/// the plug-in again. The app runs a heavy filter ([`Budget::Heavy`]) this way, in the background
/// with Cancel, and the edit itself stays a `plugin.run`: journaled, guarded and undone as one step
/// like any other command.
pub struct FilterRun {
    plugin: Arc<Plugin>,
    /// The plug-in command it runs (`plugin.<id>.<command>`), if it isn't `plugin.run`'s run.
    command: Option<Command>,
    input: Vec<u8>,
    params: Vec<u8>,
    /// The objects the plug-in is given, and the container new objects go in.
    inputs: Vec<NodeId>,
    /// The symbols that the 3D effects of those objects name as the plug-in is given them: a command
    /// it calls may rename one before its output is applied.
    given_symbols: GivenSymbols,
    /// The settings of the gradients of those objects as the plug-in is given them: a command it
    /// calls may replace a gradient before its output, which may return it, is applied.
    given_gradients: GivenGradients,
    /// Objects whose editability depends on retaining newly drawn art on locked artboards.
    locked_new_art: Vec<NodeId>,
    /// The type, images and symbol instances among them (a filter that asks for them): its output
    /// must return each one as `input` gives it. These are their places in `input`.
    read_only: objects::ReadOnlySpans,
    parent: Option<NodeId>,
    /// The document it was made from, and that document's revision then, which a change of its
    /// selection moves on too.
    document: (u64, u64),
    scope: InputScope,
    active_layer: Option<NodeId>,
    isolation: Option<NodeId>,
    /// The plug-in's limits with the Plug-in Instruction Budget in force when it was made.
    limits: vectorcraft_plugins::Limits,
    /// The files a person picked for it ([`Session::hand_plugin_files`]).
    files: Option<Arc<PickedFiles>>,
}

/// What running a [`FilterRun`] away from the session takes ([`FilterRun::job`]). A run in a worker
/// is given no picked files.
pub struct FilterJob {
    pub plugin: Arc<Plugin>,
    pub input: Vec<u8>,
    pub params: Vec<u8>,
    pub limits: vectorcraft_plugins::Limits,
}

/// The run of a filter that calls commands that holds the documents ([`FilterRun::begin_calls`]):
/// the run, what its calls keep fixed, and its open undo step.
pub(crate) struct Calling {
    /// The command that applies its output: `plugin.run`, or the plug-in command it runs, and the
    /// params it was started with, which that command must be given.
    cmd: String,
    params: Value,
    run: FilterRun,
    calls: super::plugin_call::Calls,
    tx: super::plugin_call::Transaction,
}

/// A module that a load in another place checked ([`Session::hand_in_checked_plugin`]): its
/// SHA-256 and the manifest JSON that load read.
pub(crate) struct Checked {
    hash: String,
    manifest: Vec<u8>,
}

/// How many checked modules the session keeps.
const MAX_CHECKED: usize = 4;

/// A filter's output handed in by a [`FilterRun`] made away from `plugin.run`, with what the run
/// was made of: only a run of the same installation of the plug-in on the same input with the same
/// parameters takes it (a plug-in's output depends on nothing else).
pub(crate) struct HandedIn {
    serial: u64,
    input: Vec<u8>,
    params: Vec<u8>,
    output: Vec<u8>,
}

impl FilterRun {
    /// The run `plugin.run`'s params `p` ask for, on the active document: the plug-in (a filter),
    /// its checked parameters and `_context`, and the selection's objects.
    pub fn prepare(s: &Session, p: &Value) -> Result<FilterRun> {
        const C: &str = "plugin.run";
        let plugin = plugin_by_id(C, p)?;
        let m = plugin.manifest();
        match m.kind {
            Kind::Filter => {}
            Kind::Effect => {
                return Err(bad(
                    C,
                    format!("`{}` is a live effect: apply it with effect.apply {{\"effect\": \"{}\"}}", m.id, effect::effect_id(&m.id)),
                ));
            }
            Kind::Exporter => {
                return Err(bad(
                    C,
                    format!("`{}` is an exporter: export with document.export {{\"format\": \"{}\"}}", m.id, export::format_id(&m.id)),
                ));
            }
            Kind::Importer => {
                return Err(bad(
                    C,
                    format!("`{}` is an importer: open a file with document.open {{\"importer\": \"{}\"}}", m.id, export::format_id(&m.id)),
                ));
            }
            Kind::Generator => {
                return Err(bad(C, format!("`{}` is a generator: draw its art with plugin.generate {{\"id\": \"{}\"}}", m.id, m.id)));
            }
            Kind::Panel => return Err(bad(C, format!("`{}` is a panel: send it its events with plugin.panelEvent", m.id))),
            Kind::Tool => {
                let tool = vectorcraft_tools::plugin_tool::tool_id(&m.id);
                return Err(bad(
                    C,
                    format!("`{}` is a tool: choose it with tool.select {{\"tool\": \"{tool}\"}} and draw with it on the canvas", m.id),
                ));
            }
        }
        Self::prepare_with(s, plugin, None, C, p)
    }

    /// The run of `plugin`, or of its `command`, that command `c`'s params `p` ask for, on the
    /// active document. Bad parameters fail before anything runs.
    fn prepare_with(s: &Session, plugin: Arc<Plugin>, command: Option<Command>, c: &str, p: &Value) -> Result<FilterRun> {
        let m = plugin.manifest();
        let own = command.as_ref().map(|cmd| m.for_command(cmd));
        let own = own.as_ref().unwrap_or(m);
        let mut params = Value::Object(own.resolve_params(&plugin_params(p)).map_err(|e| bad(c, e.to_string()))?);
        // The files a person picked for this run: the plug-in is given their handles.
        let files = s.handed_plugin_files(&plugin, c);
        if let Some(files) = &files {
            for key in own.file_params() {
                params[key] = files.param(key);
            }
        } else if p.get(RECORDED_PICKED_FILES).and_then(Value::as_bool) == Some(true) {
            let why = "this step read files that a person chose for one run: run the plug-in from its menu and choose the files again";
            return Err(EngineError::Other(why.into()));
        }
        let may = m.permissions();
        let st = s.doc()?;
        let saved_null_ids = s.replaying() && p.get("ids").is_some_and(Value::is_null);
        let ids = if saved_null_ids { None } else { ids_param(p, "ids", c)? };
        let declared = command.as_ref().and_then(|cmd| cmd.input_scope).unwrap_or(m.input_scope);
        let use_selection = match p.get("useSelection").filter(|_| command.is_none()) {
            Some(value) if p.get("params").is_some() => value.as_bool().ok_or_else(|| bad(c, "useSelection must be a boolean"))?,
            Some(_) if !m.params.iter().any(|(name, _)| name == "useSelection") => return Err(bad(c, "useSelection requires params")),
            _ => false,
        };
        let saved_selection = s.replaying() && (saved_null_ids || p.get(RECORDED_DECLARED_SCOPE).and_then(Value::as_bool) != Some(true));
        let scope = if ids.is_some() || use_selection || saved_selection { InputScope::Selection } else { declared };
        let kinds = m.input_kinds();
        let inputs = if scope.is_selection() {
            let selected = match ids {
                Some(ids) => ids,
                None => {
                    validate_filter_selection(s)?;
                    st.selection.objects.clone()
                }
            };
            if may.contains(&Permission::DocRead) {
                let editable = st.doc.editable();
                objects::filter_targets_with(&st.doc, &selected, &kinds).into_iter().filter(|id| editable(*id)).collect()
            } else {
                Vec::new()
            }
        } else if may.contains(&Permission::DocRead) {
            let doc = &st.doc;
            let isolation = st.isolation.and_then(|id| doc.node(id));
            let active_layer = st.current_layer();
            let locks = doc.locked_artboards();
            let editable =
                |id| doc.is_editable_with(&locks, id) && (locks.is_empty() || !doc.layer_object(id).is_some_and(|node| locks.overlaps(node)));
            if let Some(node) = isolation
                && let Some(ancestors) = doc.ancestry(node.id)
                && let Some(compound) =
                    ancestors.iter().copied().find(|id| doc.node(*id).is_some_and(|node| matches!(node.kind, NodeKind::Compound { .. })))
                && (scope == InputScope::Document || active_layer.is_some_and(|layer| ancestors.contains(&layer)))
                && editable(compound)
                && !objects::filter_targets_within(doc, &[compound], &kinds).is_empty()
                && !super::select::selectable(doc, st.isolation).is_empty()
            {
                return Err(bad(c, "Scoped input cannot read isolated compound path members"));
            }
            let roots = match (scope, st.isolation) {
                (InputScope::ActiveLayer, Some(isolated)) => active_layer
                    .and_then(|layer| {
                        if layer == isolated || super::layer::in_isolation(doc, Some(isolated), layer) {
                            Some(layer)
                        } else {
                            super::layer::in_isolation(doc, Some(layer), isolated).then_some(isolated)
                        }
                    })
                    .into_iter()
                    .collect(),
                (InputScope::ActiveLayer, None) => active_layer.into_iter().collect(),
                (InputScope::Document, Some(isolated)) => vec![isolated],
                (InputScope::Document, None) => doc.layers.iter().map(|node| node.id).collect(),
                (InputScope::Selection, _) => Vec::new(),
            };
            objects::filter_targets_within(doc, &roots, &kinds).into_iter().filter(|&id| editable(id)).collect()
        } else {
            Vec::new()
        };
        let locked_new_art = if scope.is_selection() && !st.selection.new_art.is_empty() {
            let locks = st.doc.locked_artboards();
            inputs
                .iter()
                .filter_map(|&id| st.doc.layer_object(id))
                .filter(|node| st.selection.new_art.contains(&node.id) && locks.overlaps(node))
                .map(|node| node.id)
                .collect()
        } else {
            Vec::new()
        };
        let parent = st.insertion_parent();
        let bounds = st.doc.bounds_of(&inputs, false);
        let board = bounds.and_then(|b| st.doc.artboard_at(b.center())).and_then(|i| st.doc.artboards.get(i)).or(st.doc.artboards.first());
        let rect = |r: craft_geom::Rect| json!([r.x0, r.y0, r.x1, r.y1]);
        // What the plug-in keeps with the document, as it last wrote it.
        let data = st.doc.plugin_data(&m.id).filter(|_| may.contains(&Permission::State)).cloned().unwrap_or(Value::Null);
        params["_context"] = json!({"mode": "filter", "bounds": bounds.map(rect), "artboard": board.map(|a| rect(a.rect)), "documentData": data});
        if !declared.is_selection() {
            params["_context"]["inputScope"] = json!(scope.name());
        }
        // A command run says which command it is.
        if let Some(cmd) = &command {
            params["_context"]["mode"] = json!("command");
            params["_context"]["command"] = json!(cmd.id);
        }
        // The parts of the document its manifest asks for (`context`), selection or not. Each row
        // costs the run [`context::CONTEXT_FUEL_PER_ITEM`] instructions.
        let sections = m.context_sections();
        let mut charged = 0;
        if !sections.is_empty() && may.contains(&Permission::DocRead) {
            let given = context::document_context(st, &sections, c)?;
            params["_context"]["document"] = given.value;
            charged = (given.items as u64).saturating_mul(context::CONTEXT_FUEL_PER_ITEM);
        }
        let params = serde_json::to_vec(&params).map_err(|e| bad(c, e.to_string()))?;
        // The input and the parameters share what a run takes.
        let capacity = plugin.max_input_bytes().saturating_sub(params.len());
        let (input, read_only) =
            objects::encode_input_picked(&st.doc, &inputs, &kinds, Some(&st.selection), capacity).map_err(|error| match error {
                vectorcraft_plugins::Error::Limit(ref message) if message == InputScope::Selection.too_large() => {
                    err(vectorcraft_plugins::Error::Limit(scope.too_large().into()))
                }
                other => err(other),
            })?;
        if !scope.is_selection() && !plugin.takes(input.len().saturating_add(params.len())) {
            return Err(err(vectorcraft_plugins::Error::Limit(scope.too_large().into())));
        }
        let document = (st.uid, st.revision);
        let mut limits = match s.prefs.plugin_instruction_budget {
            crate::PluginBudget::Normal => plugin.limits().clone(),
            crate::PluginBudget::Large => plugin.large_limits(),
        };
        limits.fuel_base = limits.fuel_base.saturating_sub(charged);
        let given_symbols = GivenSymbols::of(&st.doc, inputs.iter().filter_map(|id| st.doc.node(*id)));
        let given_gradients = GivenGradients::of_objects(inputs.iter().filter_map(|id| st.doc.node(*id)));
        Ok(FilterRun {
            plugin,
            command,
            input,
            params,
            inputs,
            given_symbols,
            given_gradients,
            locked_new_art,
            read_only,
            parent,
            document,
            scope,
            active_layer: st.current_layer(),
            isolation: st.isolation,
            limits,
            files,
        })
    }

    /// The plug-in, for its name and budget.
    pub fn plugin(&self) -> &Arc<Plugin> {
        &self.plugin
    }

    /// The objects it gives the plug-in: `plugin.run`'s `ids` that make this same run again.
    pub fn inputs(&self) -> &[NodeId] {
        &self.inputs
    }

    /// Whether replay should reevaluate the manifest's scope instead of freezing explicit IDs.
    pub fn has_scoped_input(&self) -> bool {
        !self.scope.is_selection()
    }

    /// The document it was made from (`DocState::uid`).
    pub fn document(&self) -> u64 {
        self.document.0
    }

    /// Does it still apply: is the active document the one it was made from, it and its selection
    /// (the picked anchors and segments included) unchanged since, and the plug-in still installed
    /// as it was? An edit the active tool computes on another thread is not in the document yet:
    /// apply it first ([`Session::finish_tool_edit`]).
    pub fn current(&self, s: &Session) -> bool {
        self.installed() && s.active().is_some_and(|st| (st.uid, st.revision) == self.document && self.same_scope(st))
    }

    /// Is the plug-in still installed as it was?
    fn installed(&self) -> bool {
        registry::get(self.plugin.id()).is_some_and(|p| p.serial() == self.plugin.serial())
    }

    /// Does `st`, the document it was made from, still have what its input was chosen by that can
    /// change without a new revision: the isolated object with the container new objects go in, the
    /// current layer, and the new art that stays editable on locked artboards?
    fn same_scope(&self, st: &crate::DocState) -> bool {
        (!self.has_scoped_input() || (st.isolation == self.isolation && st.insertion_parent() == self.parent))
            && (self.scope != InputScope::ActiveLayer || st.current_layer() == self.active_layer)
            && self.locked_new_art.iter().all(|id| st.selection.new_art.contains(id))
    }

    /// Runs the plug-in → its output, or why it failed or stopped. It touches no document, so it
    /// can run on any thread; inside a [`vectorcraft_doc::cancel::scope`] Cancel stops it between
    /// two slices of its budget.
    pub fn run(&self) -> Result<Vec<u8>> {
        self.plugin.run_picked(&self.input, &self.params, &self.limits, self.files.as_ref(), None).0.map_err(err)
    }

    /// The limits it runs under: the plug-in's, with the Plug-in Instruction Budget in force when
    /// it was made, less what its document context costs.
    pub fn limits(&self) -> &vectorcraft_plugins::Limits {
        &self.limits
    }

    /// The input JSON it gives the plug-in: the objects.
    pub fn input(&self) -> &[u8] {
        &self.input
    }

    /// The parameters JSON it gives the plug-in, `_context` included.
    pub fn params(&self) -> &[u8] {
        &self.params
    }

    /// What running it away from the session takes: the plug-in, its input and parameters, and the
    /// limits it runs under.
    pub fn job(&self) -> FilterJob {
        FilterJob { plugin: Arc::clone(&self.plugin), input: self.input.clone(), params: self.params.clone(), limits: self.limits.clone() }
    }

    /// [`FilterRun::prepare_for`] command `c` (`plugin.run` or a plug-in command) of a filter that
    /// calls commands, which runs away from the session (the web build's plug-in worker) while the
    /// session makes its command calls ([`Session::plugin_call`]). The edit in progress is kept
    /// first, as `c` keeps it. The session then holds the run's undo step open and refuses every
    /// command but queries and `c` ([`EngineError::PluginBusy`]) until `c` applies the output handed
    /// in for it ([`Session::hand_in_plugin_calls`]) or [`Session::end_plugin_calls`] ends it → what
    /// running it takes. A run on the selection is given the objects that `p` records
    /// ([`RESOLVED_SELECTION_IDS`]), also when other objects are selected by now.
    pub fn begin_calls(s: &mut Session, c: &str, p: &Value) -> Result<FilterJob> {
        if s.plugin_calls_open() {
            return Err(EngineError::PluginBusy);
        }
        let resolved = if c == "plugin.run" { on_resolved_selection(p) } else { None };
        let asked = resolved.as_ref().unwrap_or(p);
        let r = FilterRun::prepare_for(s, c, asked)?;
        let r = if super::plugin_call::settle(s)? { FilterRun::prepare_for(s, c, asked)? } else { r };
        let tx = super::plugin_call::Transaction::begin(s, &r.label())?;
        let may = r.plugin.manifest().permissions();
        let calls = super::plugin_call::Calls::of(s, may.contains(&Permission::DocRead), may.contains(&Permission::DocWrite));
        let job = r.job();
        s.plugin_calling = Some(Box::new(Calling { cmd: c.to_string(), params: p.clone(), run: r, calls, tx }));
        Ok(job)
    }

    /// The run command `c`'s params `p` ask for: `plugin.run`'s ([`FilterRun::prepare`]), or a
    /// plug-in command's (`plugin.<id>.<command>`), on the active document.
    pub fn prepare_for(s: &Session, c: &str, p: &Value) -> Result<FilterRun> {
        if c == "plugin.run" {
            return FilterRun::prepare(s, p);
        }
        let (plugin, command) = command_of(c).ok_or_else(|| EngineError::UnknownCommand(c.into()))?;
        FilterRun::prepare_with(s, plugin, Some(command), c, p)
    }

    /// The parameters it hands the plug-in, `_context` included.
    #[cfg(test)]
    pub(crate) fn params_json(&self) -> Value {
        serde_json::from_slice(&self.params).unwrap_or(Value::Null)
    }

    /// Does the plug-in call commands (its manifest's `commandAllowlist`)? Then it runs only in the
    /// session ([`FilterRun::run_with_calls`]).
    pub fn calls(&self) -> bool {
        !self.plugin.manifest().command_allowlist.is_empty()
    }

    /// Runs the plug-in in `s`, making the command calls it asks for on the active document
    /// ([`GivenSymbols::call`]) → its output.
    fn run_calling(&mut self, s: &mut Session) -> Result<Vec<u8>> {
        let may = self.plugin.manifest().permissions();
        let calls = super::plugin_call::Calls::of(s, may.contains(&Permission::DocRead), may.contains(&Permission::DocWrite));
        let given = &mut self.given_symbols;
        let mut bridge = |id: &str, args: &Value| given.call(s, &calls, id, args);
        self.plugin.run_picked(&self.input, &self.params, &self.limits, self.files.as_ref(), Some(&mut bridge)).0.map_err(err)
    }

    /// Runs a plug-in that calls commands and applies its output: the calls and the output are one
    /// undo step, and a run that fails changes nothing ([`super::plugin_call::transaction`]).
    fn run_with_calls(mut self, s: &mut Session) -> Result<Value> {
        let label = self.label();
        super::plugin_call::transaction(s, &label, |s| {
            let output = self.run_calling(s)?;
            self.finish(s, &output)
        })
    }

    /// The name of its undo step: the plug-in's, or its command's.
    fn label(&self) -> String {
        let m = self.plugin.manifest();
        self.command.as_ref().map_or_else(|| m.name.trim_end_matches('…').to_string(), Command::shown_label)
    }

    /// Hands in `output`, which [`FilterRun::run`] returned: the next `plugin.run` that makes this
    /// same run (same plug-in, `ids` and parameters, the document unchanged) applies it instead of
    /// running the plug-in. Any other run drops it. The files picked for it are handed over again
    /// with it, since the run is the same only with them; [`Session::clear_plugin_files`] drops them
    /// when no run took them.
    pub fn hand_in(self, s: &mut Session, output: Vec<u8>) {
        self.hand_files(s);
        s.plugin_output = Some(HandedIn { serial: self.plugin.serial(), input: self.input, params: self.params, output });
    }

    /// Hands the files picked for it over again, to the next run of its command.
    fn hand_files(&self, s: &mut Session) {
        if let Some(files) = &self.files {
            let command = self.command.as_ref().map_or_else(|| "plugin.run".to_string(), |c| command_id(self.plugin.id(), &c.id));
            s.hand_plugin_files(&command, Arc::clone(files));
        }
    }

    /// Applies the plug-in's `output` to the active document as one undo step: its objects, and what
    /// it keeps with the document from now on. An output its permissions don't allow, and one that
    /// changes or leaves out a read-only object it was given, is refused, and the document stays as
    /// it was. An output that changes neither the objects nor the kept data records no undo step and
    /// leaves the document unmodified; its objects are still selected. Either way the anchors and
    /// segments picked on them stay picked where the output kept their numbers
    /// ([`vectorcraft_doc::Selection::set_keeping_picks`]), so the next run is given them again.
    fn finish(self, s: &mut Session, output: &[u8]) -> Result<Value> {
        let m = self.plugin.manifest();
        let may = m.permissions();
        let out = objects::decode_output_with_typed_edits(output, &self.input, &self.read_only, &m.write_kinds(), &m.delete_kinds()).map_err(err)?;
        if out.document_data.is_some() && !may.contains(&Permission::State) {
            return Err(not_granted(&m.name, Permission::State));
        }
        let may_write = may.contains(&Permission::DocWrite);
        // A command's undo step is named after the command.
        let label = self.label();
        let (inputs, parent) = (self.inputs, self.parent);
        let notice = out.notice;
        // The output is applied to a copy of the document, as `colorcmds::edit_if_changed` applies
        // its pass: only a copy whose objects or kept data differ becomes the document, as one undo
        // step. Otherwise the document, its undo and redo steps and its saved state stay as they
        // were, and only the selection is set.
        if s.script_running() {
            return Err(EngineError::Busy);
        }
        // Typing whose text isn't in the document yet isn't in what the
        // plug-in was given, and the output would replace it ([`keep_unapplied_typing`] keeps it
        // before the run is prepared).
        if unapplied_typing(s) {
            return Err(err(vectorcraft_plugins::Error::Output(
                "typing in progress isn't in what the plug-in was given: nothing was changed".into(),
            )));
        }
        let data = out.document_data;
        // Preflight and reapplication after keeping typed text share one allowance.
        let textures = TextureBudget::new();
        // The output applied to `now`, with the checks that refuse it.
        let build = |now: &Document, mut objects: Vec<objects::OutObject>| -> Result<(Document, Vec<NodeId>)> {
            self.given_symbols.follow_renames(now, &mut objects);
            let mut d = now.clone();
            let before = (!may_write).then(|| d.layers.clone());
            let art = self.given_symbols.mapped_art();
            let admit = |d: &Document, fx: &[Effect], n: &Node| admit_effects("plugin.run", &art, d, fx, n, &textures);
            let ids = objects::apply_output_given(&mut d, &inputs, &self.given_gradients, objects, parent, &admit)
                .map_err(|e| textures.admission_error(e, err))?;
            if before.is_some_and(|b| b != d.layers) {
                return Err(not_granted(&m.name, Permission::DocWrite));
            }
            // Type whose text the output changed is laid out again.
            let retyped = retyped(now, &d, &ids);
            super::typecmd::refresh_bounds_of(&mut d, &retyped);
            art.check_reshaped(Some((now, inputs.as_slice())), &d, &ids)?;
            if let Some(data) = data.clone() {
                d.set_plugin_data(&m.id, data);
            }
            Ok((d, ids))
        };
        // Typing in progress, its text already in the document, is kept as `s.edit` keeps it once
        // nothing can refuse the output, so a refused output leaves it in progress. Keeping it can
        // change the document, and the output is then applied to the document as kept.
        let typing = !s.previewing && super::typing_in_progress(s);
        let again = typing.then(|| out.objects.clone());
        let mut now = s.doc()?.doc.clone();
        let (mut d, mut ids) = build(&now, out.objects)?;
        if let Some(objects) = again {
            settle_filter_typing(s, |s| {
                let kept = s.doc()?.doc.clone();
                if !Arc::ptr_eq(&kept, &now) {
                    now = kept;
                    (d, ids) = build(&now, objects)?;
                }
                Ok(())
            })?;
        }
        let selectable = |d: &Document| ids.iter().copied().filter(|&id| d.node(id).is_some_and(objects::selectable)).collect::<Vec<_>>();
        if same_art(&d.layers, &now.layers) && d.plugin_data(&m.id) == now.plugin_data(&m.id) {
            let st = s.doc()?;
            let mut sel = st.selection.clone();
            sel.set_keeping_picks(selectable(&st.doc), &st.doc, &st.doc);
            if sel != st.selection {
                s.select(|_, selection| *selection = sel)?;
            }
        } else {
            // The document is shared with `now` no longer, so `s.edit` does not copy it again.
            drop(now);
            s.edit(&label, |doc, sel| {
                sel.set_keeping_picks(selectable(&d), doc, &d);
                *doc = d;
                Ok(())
            })?;
        }
        if !self.scope.is_selection() {
            s.note_journal(RECORDED_DECLARED_SCOPE, json!(true));
        }
        if self.files.is_some() {
            s.note_journal(RECORDED_PICKED_FILES, json!(true));
        }
        let mut out = json!({"plugin": m.id, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()});
        if let Some(cmd) = &self.command {
            out["command"] = json!(cmd.id);
        }
        // Only an output that was applied reports its notice, with the name of the plug-in that ran.
        if let Some(notice) = notice {
            out["notice"] = json!(notice);
            out["pluginName"] = json!(m.name);
        }
        Ok(out)
    }
}

/// Reapplying output to the kept document can fail. Restore interaction,
/// journal and history if it does, before the Type tool ends typing.
pub(crate) fn settle_filter_typing(s: &mut Session, check: impl FnOnce(&Session) -> Result<()>) -> Result<()> {
    let saved = crate::script::Savepoint::take(s, "plugin.run");
    // Settlement can append a journal entry. A refused build must not evict older
    // entries or their take-back info before the savepoint truncates the new tail.
    let previous = s.journal.defer_trim(true);
    let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::edit::settle_interaction_checked(s, check)));
    match checked {
        Ok(Ok(())) => {
            saved.keep(s);
            s.journal.defer_trim(previous);
            Ok(())
        }
        Ok(Err(error)) => {
            saved.restore(s);
            s.journal.defer_trim(previous);
            Err(error)
        }
        Err(panic) => {
            saved.restore(s);
            s.journal.defer_trim(previous);
            std::panic::resume_unwind(panic)
        }
    }
}

/// The type of `ids` whose text or paragraph settings are others in `new` than in `old`.
fn retyped(old: &Document, new: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let changed = |id: &NodeId| match (new.node(*id).map(|n| &n.kind), old.node(*id).map(|n| &n.kind)) {
        (Some(NodeKind::Text(new)), Some(NodeKind::Text(old))) => new.runs != old.runs || new.paras != old.paras || new.para != old.para,
        _ => false,
    };
    ids.iter().copied().filter(changed).collect()
}

/// Whether layer lists `a` and `b` hold the same art: a layer that is shared is not compared again.
pub(super) fn same_art(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Arc::ptr_eq(x, y) || x == y)
}

/// The error of a filter `name` whose output needs `permission`, which it wasn't granted.
fn not_granted(name: &str, permission: Permission) -> EngineError {
    let (name, p) = (permissions::display_text(name, permissions::MAX_SHOWN_NAME), permission.name());
    err(vectorcraft_plugins::Error::Output(format!("“{name}” wasn't granted `{p}`, which its output needs: nothing was changed")))
}

/// Is typing in progress whose text isn't in the document yet (not in a preview's run)? A run
/// prepared now isn't given that text.
pub fn unapplied_typing(s: &Session) -> bool {
    !s.previewing && super::typing_in_progress(s) && s.unapplied_interaction_preview().is_some()
}

/// Keeps typing in progress whose text isn't in the document yet
/// ([`super::settle_interaction`]) → whether there was any. A run prepared after it is given the
/// typed text; one prepared before it is prepared again.
pub fn keep_unapplied_typing(s: &mut Session) -> Result<bool> {
    if !unapplied_typing(s) {
        return Ok(false);
    }
    super::settle_interaction(s)?;
    Ok(true)
}

/// `plugin.run`: runs filter `id` on `ids` (else the selected paths and compound paths) with its
/// parameters and `_context` (what it keeps with the document included), and applies its output as
/// one undo step ([`objects::apply_output`]; effect records as [`admit_effects`] admits them), with
/// what it keeps with the document from now on: the output handed in for this very run when there
/// is one ([`FilterRun::hand_in`]), else the plug-in's, run now. → `{plugin, ids, notice?,
/// pluginName?}`: what it made or changed, which is then selected, and the output's `notice` once it
/// was applied, with the plug-in's name. Files a person picked for it ([`Session::hand_plugin_files`])
/// are for this run only.
fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let r = run_filter(s, p);
    s.clear_plugin_files();
    r
}

/// `plugin.run`'s params `p` with the objects recorded for a run on the selection
/// ([`RESOLVED_SELECTION_IDS`]) as its `ids`. `None` when `p` records none or has `ids` of its own.
fn on_resolved_selection(p: &Value) -> Option<Value> {
    let recorded = p.get(RESOLVED_SELECTION_IDS)?;
    // test-lint: allow ignored-type `FilterRun::prepare` refuses a `useSelection` of another type
    let selection = p.get("ids").is_none() && p.get("params").is_some() && p.get("useSelection").and_then(Value::as_bool) == Some(true);
    selection.then(|| {
        let mut resolved = p.clone();
        resolved["ids"] = recorded.clone();
        resolved
    })
}

fn run_filter(s: &mut Session, p: &Value) -> Result<Value> {
    // An output handed in is for this run only (the app hands it in just before), whatever it does.
    let mut handed = s.plugin_output.take();
    if let Some(r) = end_held(s, "plugin.run", p, &mut handed) {
        return r;
    }
    let resolved = if handed.is_some() || super::is_reading_saved_step() { on_resolved_selection(p) } else { None };
    let p = resolved.as_ref().unwrap_or(p);
    let r = FilterRun::prepare(s, p)?;
    // One that calls commands runs here, where it can make them, on the document with any edit in
    // progress committed.
    if r.calls() {
        let r = if super::plugin_call::settle(s)? { FilterRun::prepare(s, p)? } else { r };
        return r.run_with_calls(s);
    }
    // Typing that isn't in the document yet is kept first, so the plug-in is given it.
    let r = if keep_unapplied_typing(s)? { FilterRun::prepare(s, p)? } else { r };
    // Handed in for this very run (the app ran it in the background), it is what running the
    // plug-in again would return.
    let handed = handed.filter(|h| (h.serial, &h.input, &h.params) == (r.plugin.serial(), &r.input, &r.params));
    let output = match handed {
        Some(h) => h.output,
        None => r.run()?,
    };
    r.finish(s, &output)
}

/// `plugin.panelEvent`: panel `id`'s answer to `event`. It is given the event, what it kept at its
/// last event and the panel's `values`; with `doc.read`, the selected paths and compound paths (as
/// a filter is, within its input allowance and with an edit in progress committed first), and with
/// `state`, the data it keeps with the document. It returns what its panel
/// shows, what it keeps and commands, which run as one `command.batch`: one undo step, all rolled
/// back when one fails, journaled as the batch (the event itself isn't). Each command must be one
/// its manifest's `commandAllowlist` names and a plug-in may call, with arguments that name no
/// file and no plug-in ([`super::plugin_call::panel_refuses`]); one that isn't refuses them all
/// before any runs, and so does any command in answer to a `selection` event, which only a panel
/// that asks for it is sent. The batch runs with no file access
/// ([`crate::file_access::AutomationRoots::none`]). What it keeps changes only once its commands
/// ran. It runs on its own, never as a step of a `command.batch` or an action. → `{plugin, panel,
/// results}`.
fn panel_event(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.panelEvent";
    if s.batch_stash.is_some() {
        return Err(bad(C, "a panel event runs on its own, not as a step of a batch or an action"));
    }
    // What it kept ends when it was removed since, in this session or another one. The stamp is read
    // before the plug-in is looked up, so a removal between the two leaves what it keeps stale.
    let removed = str_param(p, "id").map_or(0, registry::removed_at);
    let plugin = plugin_by_id(C, p)?;
    let m = plugin.manifest();
    if m.kind != Kind::Panel {
        return Err(bad(C, format!("`{}` is a {}, not a panel", m.id, m.kind.name())));
    }
    let event = match panel::Event::parse(p.get("event").unwrap_or(&Value::Null)).map_err(|e| bad(C, e))? {
        // A picked file's bytes reach the plug-in as plain base64 (no white space) it can decode,
        // and no more of them than a panel takes.
        panel::Event::File { target, name, data_base64 } => match vectorcraft_format::base64_decode(&data_base64) {
            Some(bytes) if bytes.len() <= panel::MAX_FILE => {
                panel::Event::File { target, name, data_base64: vectorcraft_format::base64_encode(&bytes) }
            }
            Some(_) => return Err(bad(C, format!("the file is larger than {} bytes", panel::MAX_FILE))),
            None => return Err(bad(C, "`event.dataBase64` is not base64")),
        },
        // Only to a panel that asked for it.
        panel::Event::Selection if !m.panel_events.contains(&PanelEvent::Selection) => {
            return Err(bad(C, format!("{} doesn't ask for selection events (`panelEvents` in its manifest)", m.name)));
        }
        panel::Event::Document if !m.panel_events.contains(&PanelEvent::Document) => {
            return Err(bad(C, format!("{} doesn't ask for document events (`panelEvents` in its manifest)", m.name)));
        }
        panel::Event::Theme { .. } if !m.panel_events.contains(&PanelEvent::Theme) => {
            return Err(bad(C, format!("{} doesn't ask for theme events (`panelEvents` in its manifest)", m.name)));
        }
        event => event,
    };
    let values = match p.get("values") {
        None | Some(Value::Null) => json!({}),
        Some(v @ Value::Object(_)) => v.clone(),
        Some(_) => return Err(bad(C, "`values` must be an object of the panel's fields")),
    };
    // The active artboard the app passes, for the batch's steps that act on it.
    let artboard = match p.get("artboard") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(C, "`artboard` must be a whole number of 0 or more"))?),
    };
    // The panel is given the document with the edit the active tool computes on another thread (a
    // Shape Builder merge) applied and an edit in progress committed, as a filter that calls
    // commands is, so the commands it answers with act on what it was given. While a run holds
    // the documents, its edit stays open (its commands are refused below), and so does the edit
    // when the event is automatic, whose answer runs no commands.
    if !matches!(event, panel::Event::Selection | panel::Event::Document | panel::Event::Theme { .. }) && !s.plugin_calls_open() {
        s.settle_for_plugin_run()?;
    }
    let state = s.panel_states.get(&m.id).filter(|(at, _)| *at == removed).map(|(_, v)| v.clone()).unwrap_or(Value::Null);
    let may = m.permissions();
    let (targets, document_data) = match s.active() {
        Some(st) => {
            let targets = may.contains(&Permission::DocRead).then(|| objects::filter_targets(&st.doc, &st.selection.objects));
            let data = if may.contains(&Permission::State) { st.doc.plugin_data(&m.id).cloned() } else { None };
            (targets, data.unwrap_or(Value::Null))
        }
        None => (None, Value::Null),
    };
    let objects = s.active().zip(targets.as_deref()).map(|(st, ids)| (&*st.doc, ids));
    let selection = s.active().map(|st| &st.selection);
    let answer =
        panel::run(&plugin, panel::Given { event: &event, state: &state, values: &values, objects, selection, document_data }).map_err(err)?;
    // Commands that select would send the panel another selection event, and so on.
    if event == panel::Event::Selection && !answer.commands.is_empty() {
        return Err(bad(C, format!("{} may not run commands in answer to a selection event: they could change the selection again", m.name)));
    }
    if event == panel::Event::Document && !answer.commands.is_empty() {
        return Err(bad(C, format!("{} may not run commands in answer to a document event: they could change the document again", m.name)));
    }
    if matches!(event, panel::Event::Theme { .. }) && !answer.commands.is_empty() {
        return Err(bad(C, format!("{} may not run commands in answer to a theme event", m.name)));
    }
    if let Some((c, why)) = answer.commands.iter().find_map(|c| super::plugin_call::panel_refuses(m, &c.command, &c.params).map(|why| (c, why))) {
        let (name, command) =
            (permissions::display_text(&m.name, permissions::MAX_SHOWN_NAME), permissions::display_text(&c.command, permissions::MAX_SHOWN_FIELD));
        return Err(bad(C, format!("{name} may not run `{command}`: {why}")));
    }
    let results = if answer.commands.is_empty() {
        Value::Array(vec![])
    } else {
        // The batch would keep the edit in progress first, the undo step of a run that holds the
        // documents among them.
        if s.plugin_calls_open() {
            return Err(EngineError::PluginBusy);
        }
        let commands: Vec<Value> = answer.commands.iter().map(|c| json!({"command": c.command, "params": c.params})).collect();
        let label = m.name.trim_end_matches('…');
        // A plug-in never has the host touch a file: not by a path it names, nor by one it put in
        // the document (an image variable's value in a data set). The batch's journal entry keeps
        // `fileAccess: false`, so a replay reads no file either.
        let mut batch = json!({"label": label, "commands": commands, "fileAccess": false});
        if let (Some(n), Some(o)) = (artboard, batch.as_object_mut()) {
            o.insert("artboard".into(), json!(n));
        }
        // The batch rolls the documents back when a command fails; what the commands changed in the
        // session outside them (paint defaults, a command's options for its next run) goes back too.
        let saved = super::plugin_call::Saved::of(s);
        match s.execute("command.batch", &batch) {
            Ok(r) => r.get("results").cloned().unwrap_or(Value::Array(vec![])),
            Err(e) => {
                saved.restore(s);
                return Err(e);
            }
        }
    };
    match answer.state {
        Some(Value::Null) => {
            s.panel_states.remove(&m.id);
        }
        Some(state) => {
            s.panel_states.insert(m.id.clone(), (removed, state));
        }
        None => {}
    }
    Ok(json!({"plugin": m.id, "panel": answer.panel, "results": results}))
}

/// Ends the run that holds the documents ([`FilterRun::begin_calls`]) when command `c` (with params
/// `p`, the params the run was started with) is the one that applies its output and `handed` is
/// that output: applied in the run's own undo step, to the objects the run was given → the
/// command's result. Any other command, or other params, is refused while a run holds them, and so
/// is the output once the plug-in is no longer installed as the run had it. `None`: no run holds
/// them.
fn end_held(s: &mut Session, c: &str, p: &Value, handed: &mut Option<HandedIn>) -> Option<Result<Value>> {
    let held = s.plugin_calling.take()?;
    let serial = held.run.plugin.serial();
    let installed = registry::get(held.run.plugin.id()).is_some_and(|plugin| plugin.serial() == serial);
    let same = held.cmd == c && *p == held.params && installed;
    let mine = handed.take().filter(|h| same && (h.serial, &h.input, &h.params) == (serial, &held.run.input, &held.run.params));
    let Some(h) = mine else {
        s.plugin_calling = Some(held);
        return Some(Err(EngineError::PluginBusy));
    };
    let Calling { cmd, run, calls, tx, .. } = *held;
    // A panic applying the output still ends the run, so what its calls did is undone.
    let r = if calls.kept(s) {
        crate::guard::catch_panic(|| run.finish(s, &h.output)).unwrap_or_else(|msg| Err(EngineError::Internal { cmd, msg }))
    } else {
        Err(EngineError::Cancelled)
    };
    Some(tx.end(s, r))
}

/// The command id of plug-in `plugin`'s command `command`: `plugin.<plugin>.<command>`.
pub fn command_id(plugin: &str, command: &str) -> String {
    format!("{}{plugin}.{command}", vectorcraft_plugins::PREFIX)
}

/// Is `id` shaped as a plug-in command's id (`plugin.<plug-in id>.<command id>`)? This module's
/// own `plugin.*` commands have no dot after the prefix, and a command id has none.
pub fn is_command_id(id: &str) -> bool {
    id.strip_prefix(vectorcraft_plugins::PREFIX).is_some_and(|rest| rest.contains('.'))
}

/// The installed plug-in and its command that command id `id` names.
pub fn command_of(id: &str) -> Option<(Arc<Plugin>, Command)> {
    let (plugin, command) = id.strip_prefix(vectorcraft_plugins::PREFIX)?.rsplit_once('.')?;
    let p = registry::get(plugin)?;
    let c = p.manifest().command(command)?.clone();
    Some((p, c))
}

/// The plug-in commands of the installed plug-ins, the registry revision they were listed at, and
/// a count that changes whenever the list does ([`commands_generation`]).
struct Listed {
    revision: Option<u64>,
    generation: u64,
    specs: Vec<&'static CommandSpec>,
}

static LISTED: RwLock<Listed> = RwLock::new(Listed { revision: None, generation: 0, specs: Vec::new() });

/// Every command spec made for a plug-in command, made once: specs hold static strings, so memory
/// stays bounded by the plug-in commands ever installed.
static MADE: Mutex<Vec<&'static CommandSpec>> = Mutex::new(Vec::new());

/// The commands the installed plug-ins add, in plug-in id order and then in each manifest's order.
pub fn command_specs() -> Vec<&'static CommandSpec> {
    let revision = registry::revision();
    if let Ok(l) = LISTED.read()
        && l.revision == Some(revision)
    {
        return l.specs.clone();
    }
    let specs: Vec<&'static CommandSpec> =
        registry::list().iter().flat_map(|p| p.manifest().commands.iter().map(|c| spec_of(p, c)).collect::<Vec<_>>()).collect();
    // When a plug-in was installed or removed during the listing, the list may not match
    // `revision`. It is returned without being cached, and the next call lists again.
    if registry::revision() != revision {
        return specs;
    }
    let mut l = LISTED.write().unwrap_or_else(|e| e.into_inner());
    if l.specs.len() != specs.len() || l.specs.iter().zip(&specs).any(|(a, b)| !std::ptr::eq(*a, *b)) {
        l.generation += 1;
    }
    l.revision = Some(revision);
    l.specs.clone_from(&specs);
    specs
}

/// Changes whenever the plug-in commands [`command_specs`] lists change, for caches built from
/// them (the keyboard shortcuts' catalogue).
pub fn commands_generation() -> u64 {
    command_specs();
    LISTED.read().map(|l| l.generation).unwrap_or_else(|e| e.into_inner().generation)
}

/// The spec of installed plug-in command `id`.
pub fn find_spec(id: &str) -> Option<&'static CommandSpec> {
    if !is_command_id(id) {
        return None;
    }
    command_specs().into_iter().find(|c| c.id == id)
}

/// The letters and digits of `label`, lowercased. Two labels with the same key read alike in a menu
/// (`Paste (in Place)` and `Paste in Place`).
fn label_key(label: &str) -> String {
    label.chars().filter(|ch| ch.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The labels of engine commands whose menu item switches to the label of [`other_state`] (the
/// desktop app's dynamic labels).
pub const SWITCHING_LABELS: &[&str] = &[
    "Preview",
    "Outline",
    "Show Rulers",
    "Change to Global Rulers",
    "Show Transparency Grid",
    "Lock Guides",
    "Hide Slices",
    "Show Print Tiling",
    "Show Missing Links",
    "Lock Grid",
    "Edit Envelope",
    "Edit Contents",
    "Start Global Edit",
];

/// The label of `label`'s other state, for a menu item that switches between two labels: `Show
/// Edges` for `Hide Edges`, `Unlock Guides` for `Lock Guides`, `Stop Global Edit` for `Start Global
/// Edit`, and the reverse.
pub fn other_state(label: &str) -> Option<String> {
    const PAIRS: &[(&str, &str)] = &[
        ("Preview", "Outline"),
        ("Change to Global Rulers", "Change to Artboard Rulers"),
        ("Edit Envelope", "Edit Contents"),
        ("Start Global Edit", "Stop Global Edit"),
    ];
    let paired = |&(a, b): &(&'static str, &'static str)| {
        if label == a {
            Some(b)
        } else if label == b {
            Some(a)
        } else {
            None
        }
    };
    if let Some(other) = PAIRS.iter().find_map(paired) {
        return Some(other.to_string());
    }
    [("Hide ", "Show "), ("Show ", "Hide "), ("Lock ", "Unlock "), ("Unlock ", "Lock ")]
        .iter()
        .find_map(|(from, to)| label.strip_prefix(from).map(|rest| format!("{to}{rest}")))
}

/// The menu that plug-in `p`'s command `c` is listed in when its manifest's `menu` places it in
/// another menu: that menu's path, or `None` when `c` stays in its plug-in's submenu. It stays
/// there when its menu label ([`Command::menu_label`]) has the same letters and digits, ignoring
/// case, as an engine command listed in that menu (either label of one of [`SWITCHING_LABELS`]),
/// an item of [`DESKTOP_MENU_ITEMS`] there, or a command that a plug-in with a lower id, or an
/// earlier command of `p`, places in that menu. The result is the same with and without the
/// desktop app. Results for installed plug-ins are kept until the registry changes.
pub fn placed_menu(p: &Plugin, c: &Command) -> Option<&'static [&'static str]> {
    type Placed = HashMap<String, Option<&'static [&'static str]>>;
    static PLACED: Mutex<Option<(u64, Placed)>> = Mutex::new(None);
    c.place.as_ref()?;
    let m = p.manifest();
    // Read before the registry, so a result found while the registry changes is kept under the
    // revision before the change.
    let revision = registry::revision();
    // `plugin.inspect` describes a module that is not installed, or not yet in place of the
    // installed one: never kept.
    if !registry::get(&m.id).is_some_and(|q| std::ptr::eq(&*q, p)) {
        return find_place(p, c);
    }
    let id = command_id(&m.id, &c.id);
    if let Ok(placed) = PLACED.lock()
        && let Some((at, known)) = placed.as_ref()
        && *at == revision
        && let Some(found) = known.get(&id)
    {
        return *found;
    }
    let found = find_place(p, c);
    if let Ok(mut placed) = PLACED.lock() {
        let (at, known) = placed.get_or_insert_with(|| (revision, HashMap::new()));
        if *at != revision {
            *at = revision;
            known.clear();
        }
        known.insert(id, found);
    }
    found
}

/// [`placed_menu`], found again.
fn find_place(p: &Plugin, c: &Command) -> Option<&'static [&'static str]> {
    let place = c.place.as_ref()?;
    let m = p.manifest();
    let key = label_key(&c.menu_label(&m.name));
    let reads_like =
        |label: &str| label_key(label) == key || SWITCHING_LABELS.contains(&label) && other_state(label).is_some_and(|o| label_key(&o) == key);
    if super::command_specs().iter().any(|s| s.menu == place.path && reads_like(s.label))
        || DESKTOP_MENU_ITEMS.iter().any(|(path, label)| *path == place.path && label_key(label) == key)
        || cfg!(target_arch = "wasm32") && WEB_MENU_ITEMS.iter().any(|(path, label)| *path == place.path && label_key(label) == key)
    {
        return None;
    }
    let taken = |name: &str, d: &Command| d.place.as_ref().is_some_and(|e| e.path == place.path) && label_key(&d.menu_label(name)) == key;
    // The registry lists plug-ins in id order. `p` itself may not be installed yet (`plugin.inspect`),
    // or be replacing the installed module of its id, so its own commands come from `m`.
    for q in registry::list() {
        let qm = q.manifest();
        if qm.id >= m.id {
            break;
        }
        if qm.commands.iter().any(|d| taken(&qm.name, d)) {
            return None;
        }
    }
    for d in &m.commands {
        if d.id == c.id {
            return Some(place.path);
        }
        if taken(&m.name, d) {
            return None;
        }
    }
    Some(place.path)
}

/// Additional labels reserved by the browser's built-in menus.
pub const WEB_MENU_ITEMS: &[(&[&str], &str)] = &[(&["Type"], "Add Font Files…"), (&["Type"], "Added Fonts…")];

/// The labels of the desktop app's own items (not engine commands) in the menus of
/// [`vectorcraft_plugins::manifest::MENU_PLACES`], with both labels of an item that switches
/// between two. [`placed_menu`] reads them, so its result is the same with and without the desktop
/// app.
pub const DESKTOP_MENU_ITEMS: &[(&[&str], &str)] = &[
    (&["Edit"], "Replay Recorded Operation"),
    (&["Edit"], "Recorded Operations"),
    (&["Edit"], "Spelling"),
    (&["Edit"], "Edit Custom Dictionary…"),
    (&["Edit"], "Edit Colors"),
    (&["Edit"], "Edit Original"),
    (&["Edit"], "Transparency Flattener Presets…"),
    (&["Edit"], "Print Presets…"),
    (&["Edit"], "PDF Presets…"),
    (&["Edit"], "Tracing Presets…"),
    (&["Edit"], "Perspective Grid Presets…"),
    (&["Edit"], "Refresh Monitor Profile"),
    (&["Edit"], "Keyboard Shortcuts…"),
    (&["Edit"], "Preferences…"),
    (&["Edit", "Edit Colors"], "Recolor with Preset"),
    (&["Object"], "Transform"),
    (&["Object"], "Arrange"),
    (&["Object"], "Align"),
    (&["Object"], "Distribute"),
    (&["Object"], "Lock"),
    (&["Object"], "Hide"),
    (&["Object"], "Cutting"),
    (&["Object"], "Slice"),
    (&["Object"], "Path"),
    (&["Object"], "Shape"),
    (&["Object"], "Pattern"),
    (&["Object"], "Repeat"),
    (&["Object"], "Intertwine"),
    (&["Object"], "Objects on Path"),
    (&["Object"], "Blend"),
    (&["Object"], "Envelope Distort"),
    (&["Object"], "Perspective"),
    (&["Object"], "Live Paint"),
    (&["Object"], "Image Trace"),
    (&["Object"], "Concept to Vector…"),
    (&["Object"], "Mockup"),
    (&["Object"], "Text Wrap"),
    (&["Object"], "Clipping Mask"),
    (&["Object"], "Compound Path"),
    (&["Object"], "Artboards"),
    (&["Object"], "Graph"),
    (&["Object"], "Collect for Export"),
    (&["Object"], "Plug-ins"),
    (&["Type"], "Font"),
    (&["Type"], "Recent Fonts"),
    (&["Type"], "Size"),
    (&["Type"], "Bold"),
    (&["Type"], "Italic"),
    (&["Type"], "Glyphs"),
    (&["Type"], "Insert Special Character"),
    (&["Type"], "Insert Whitespace Character"),
    (&["Type"], "Insert Break Character"),
    (&["Type"], "Type on a Path"),
    (&["Type"], "Dynamic Text Presets"),
    (&["Type"], "Threaded Text"),
    (&["Type"], "Create Font…"),
    (&["Type"], "Add Selection as Characters…"),
    (&["Type"], "Find Font…"),
    (&["Type"], "Compare Fonts…"),
    (&["Type"], "Change Case"),
    (&["Type"], "Bullets and Numbering"),
    (&["Type"], "Retype to Editable Text"),
    (&["Type"], "Show Hidden Characters"),
    (&["Type"], "Hide Hidden Characters"),
    (&["Type"], "Type Orientation"),
    (&["Select"], "Same"),
    (&["Select"], "Object"),
    (&["Select"], "Saved Selection"),
    (&["Effect"], "Apply Last Effect"),
    (&["Effect"], "Last Effect…"),
    (&["Effect"], "3D and Materials"),
    (&["Effect"], "Color Adjustments"),
    (&["Effect"], "Color Effects"),
    (&["Effect"], "Convert to Shape"),
    (&["Effect"], "Crop Marks"),
    (&["Effect"], "Distort & Transform"),
    (&["Effect"], "Path"),
    (&["Effect"], "Path Effects"),
    (&["Effect"], "Pathfinder"),
    (&["Effect"], "Rasterize…"),
    (&["Effect"], "Stylize"),
    (&["Effect"], "SVG Filters"),
    (&["Effect"], "Warp"),
    (&["Effect"], "Effect Gallery…"),
    (&["Effect"], "Artistic"),
    (&["Effect"], "Blur"),
    (&["Effect"], "Brush Strokes"),
    (&["Effect"], "Distort"),
    (&["Effect"], "Pixelate"),
    (&["Effect"], "Sharpen"),
    (&["Effect"], "Sketch"),
    (&["Effect"], "Texture"),
    (&["Effect"], "Video"),
    (&["Effect"], "Plug-ins"),
    (&["View"], "Outline"),
    (&["View"], "Preview"),
    (&["View"], "Pixel Preview"),
    (&["View"], "Trim View"),
    (&["View"], "Presentation Mode"),
    (&["View"], "Screen Mode"),
    (&["View"], "Proof Setup"),
    (&["View"], "Zoom In"),
    (&["View"], "Zoom Out"),
    (&["View"], "Fit Artboard in Window"),
    (&["View"], "Fit All in Window"),
    (&["View"], "Actual Size"),
    (&["View"], "Rotate View"),
    (&["View"], "Rotate View to Selection"),
    (&["View"], "Reset Rotate View"),
    (&["View"], "Hide Edges"),
    (&["View"], "Show Edges"),
    (&["View"], "Hide Artboards"),
    (&["View"], "Show Artboards"),
    (&["View"], "Hide Template"),
    (&["View"], "Show Template"),
    (&["View"], "Rulers"),
    (&["View"], "Hide Bounding Box"),
    (&["View"], "Show Bounding Box"),
    (&["View"], "Keep Bounding Box Square to the Page"),
    (&["View"], "Hide Text Threads"),
    (&["View"], "Show Text Threads"),
    (&["View"], "Hide Gradient Annotator"),
    (&["View"], "Show Gradient Annotator"),
    (&["View"], "Hide Corner Widget"),
    (&["View"], "Show Corner Widget"),
    (&["View"], "Show Live Paint Gaps"),
    (&["View"], "Hide Live Paint Gaps"),
    (&["View"], "Show Curvature Comb"),
    (&["View"], "Hide Curvature Comb"),
    (&["View"], "Show Font Metric Guides"),
    (&["View"], "Hide Font Metric Guides"),
    (&["View"], "Show Object Centers"),
    (&["View"], "Hide Object Centers"),
    (&["View"], "Guides"),
    (&["View"], "Smart Guides"),
    (&["View"], "Perspective Grid"),
    (&["View"], "Show Grid"),
    (&["View"], "Hide Grid"),
    (&["View"], "Snap to Grid"),
    (&["View"], "Snap to Pixel"),
    (&["View"], "Snap to Point"),
    (&["View"], "Snap to Glyph"),
    (&["View"], "Snapping"),
    (&["View"], "Saved View"),
];

/// The command spec of plug-in `p`'s command `c`: its id, its label as menus show it (escaped and
/// capped, and followed by the plug-in's name when it is listed in another menu), its menu
/// ([`placed_menu`], else Object › Plug-ins › the plug-in's name, or Effect › Plug-ins › it for a
/// live effect) and its params description.
/// Check whether the selection can serve as the input for a filter.
pub fn validate_filter_selection(s: &Session) -> Result<()> {
    super::edit::refuse_symbol_part(s)
}

/// Check explicit filter target IDs before opening a parameter dialog.
pub fn validate_filter_ids(params: &Value, command: &str) -> Result<()> {
    ids_param(params, "ids", command).map(|_| ())
}

fn spec_of(p: &Plugin, c: &Command) -> &'static CommandSpec {
    let m = p.manifest();
    let id = command_id(&m.id, &c.id);
    let placed = placed_menu(p, c);
    let label = if placed.is_some() { c.menu_label(&m.name) } else { c.shown_label() };
    let top = if m.kind == Kind::Effect { "Effect" } else { "Object" };
    let name = permissions::display_text(m.name.trim(), permissions::MAX_SHOWN_NAME);
    let submenu = [top, "Plug-ins", name.as_str()];
    let path: &[&str] = placed.unwrap_or(&submenu);
    let command = m.for_command(c);
    let scope = command.input_scope.name();
    let mut fields = format!(
        "ids?: [object id] (left out: {scope}; null in a saved step: current selection), params?: {{…}} (its parameters; or give them as top-level keys)"
    );
    let doc = command.params_doc();
    if let Some(own) = doc.strip_prefix('{').and_then(|d| d.strip_suffix('}')).filter(|d| !d.is_empty()) {
        fields.push_str(", ");
        fields.push_str(own);
    }
    let params = format!(
        "{{{fields}}} run “{label}”, a command of plug-in {}, on the paths and compound paths within the resolved input scope, with _context.command {:?}: one undo step, none when the run changes nothing → {{plugin, command, ids, notice?, pluginName?}} (pluginName, the plug-in's name, comes with notice)",
        m.id, c.id
    );
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let same = |s: &&&'static CommandSpec| s.id == id && s.label == label && s.menu == path && s.params == params;
    if let Some(s) = made.iter().find(same) {
        return s;
    }
    let menu: &'static [&'static str] = match placed {
        Some(path) => path,
        None => Box::leak(vec![top, "Plug-ins", registry::intern(&name)].into_boxed_slice()),
    };
    let spec: &'static CommandSpec = Box::leak(Box::new(CommandSpec {
        id: registry::intern(&id),
        label: registry::intern(&label),
        menu,
        shortcut: None,
        params: registry::intern(&params),
        enabled: has_doc,
        run: unrouted,
        journal: true,
        schema: None,
    }));
    made.push(spec);
    spec
}

/// A plug-in command's `run`: plug-in commands run through [`super::run_spec`], which passes
/// [`run_command`] the command id.
fn unrouted(_: &mut Session, _: &Value) -> Result<Value> {
    Err(EngineError::Internal { cmd: "plugin".into(), msg: "a plug-in command runs through Session::execute".into() })
}

/// Runs plug-in command `id` (`plugin.<plug-in id>.<command id>`): a filter run of the plug-in on
/// `ids` (else the selection) with the command's own parameters, checked before it runs, and
/// `_context.command`, under the plug-in's permissions and budget, applied as one undo step named
/// after the command → `{plugin, command, ids, notice?, pluginName?}`. A run that fails (a trap, an exhausted
/// budget, an output it may not make) leaves the document as it was, and the error names the
/// plug-in and the command. An output handed in for this very run ([`FilterRun::hand_in`]) is
/// applied instead of running the plug-in, as `plugin.run` applies one, and files a person picked for
/// it are for this run only.
pub(crate) fn run_command(s: &mut Session, id: &str, p: &Value) -> Result<Value> {
    let r = run_plugin_command(s, id, p);
    s.clear_plugin_files();
    r
}

fn run_plugin_command(s: &mut Session, id: &str, p: &Value) -> Result<Value> {
    // An output handed in is for this run only, whatever it does.
    let mut handed = s.plugin_output.take();
    let (plugin, command) = command_of(id).ok_or_else(|| EngineError::UnknownCommand(id.into()))?;
    let failed = {
        let (name, label) = (permissions::display_text(&plugin.manifest().name, permissions::MAX_SHOWN_NAME), command.shown_label());
        move |e: EngineError| match e {
            EngineError::Cancelled => EngineError::Cancelled,
            e => EngineError::Other(format!("“{name}” › {label}: {e}")),
        }
    };
    if let Some(r) = end_held(s, id, p, &mut handed) {
        return r.map_err(failed);
    }
    let r = FilterRun::prepare_with(s, plugin, Some(command), id, p)?;
    if r.calls() {
        let r = match super::plugin_call::settle(s)? {
            true => {
                let (plugin, command) = command_of(id).ok_or_else(|| EngineError::UnknownCommand(id.into()))?;
                FilterRun::prepare_with(s, plugin, Some(command), id, p)?
            }
            false => r,
        };
        return r.run_with_calls(s).map_err(failed);
    }
    let r = match keep_unapplied_typing(s)? {
        true => {
            let (plugin, command) = command_of(id).ok_or_else(|| EngineError::UnknownCommand(id.into()))?;
            FilterRun::prepare_with(s, plugin, Some(command), id, p)?
        }
        false => r,
    };
    let handed = handed.filter(|h| (h.serial, &h.input, &h.params) == (r.plugin.serial(), &r.input, &r.params));
    let output = match handed {
        Some(h) => h.output,
        None => r.run().map_err(&failed)?,
    };
    r.finish(s, &output).map_err(failed)
}

/// Total decoded gray pixels for one output, including repeat decodes after cache eviction.
const MAX_TEXTURE_PIXELS: usize = vectorcraft_plugins::painted::MAX_DECODED_TEXTURE_PIXELS;

/// The texture decoding allowance shared by every object in one plug-in output.
pub(crate) struct TextureBudget {
    pixels: std::cell::Cell<usize>,
    limit: usize,
    cancelled: std::cell::Cell<bool>,
}

impl TextureBudget {
    pub(crate) fn new() -> Self {
        Self::with_pixels(MAX_TEXTURE_PIXELS)
    }

    fn with_pixels(limit: usize) -> Self {
        Self { pixels: std::cell::Cell::new(limit), limit, cancelled: std::cell::Cell::new(false) }
    }

    /// Preserve cancellation without interpreting the text of a plug-in error.
    pub(crate) fn admission_error<E>(&self, e: E, ordinary: impl FnOnce(E) -> EngineError) -> EngineError {
        if self.cancelled.get() { EngineError::Cancelled } else { ordinary(e) }
    }
}

/// Admits the effect records a filter returned for object `n` (written, its effects still its own)
/// as `effect.apply` would apply them: each new record a known effect (one of ours, or an installed
/// live-effect plug-in) with parameters it takes, filled in to their defaults. A record the object
/// already had stays as it was, and [`MappedArt::check_reshaped`] counts the 3D effects among those
/// that build from another shape now. An object takes one 3D effect (its fills' and strokes' own
/// counted), which must fit it and, with those of the whole output, the limit on building them
/// ([`MappedArt::within_geometry`]), and the `textureImage` of an effect with Load Texture (Glass,
/// Texturizer, Rough Pastels) comes as the effect stores it, never as a file to read: a plug-in
/// can't have the host read one.
///
/// The symbols a 3D effect's graphics and Map Art name are those of `doc`, the document the object
/// goes into: each has to be there, unless the art `art` was made from already names it
/// ([`MappedArt::missing`]), and the art of a visible effect's symbols has to fit the limits, those
/// of `art` over the whole output included. Bad parameters name command `cmd`.
pub(crate) fn admit_effects(
    cmd: &str,
    art: &MappedArt,
    doc: &Document,
    fx: &[Effect],
    n: &Node,
    budget: &TextureBudget,
) -> std::result::Result<Vec<Effect>, String> {
    use vectorcraft_render::effects;
    let mut out = Vec::with_capacity(fx.len());
    for (j, e) in fx.iter().enumerate() {
        if n.appearance.effects.contains(e) {
            out.push(e.clone());
            continue;
        }
        let refuse = |why: String| format!("[{j}] `{}`: {why}", e.id);
        let params = if e.params.is_null() { json!({}) } else { e.params.clone() };
        match effect::installed(&e.id) {
            Some(plugin) => {
                plugin.manifest().resolve_params(&params).map_err(|why| refuse(why.to_string()))?;
            }
            None => super::params::check_effect_params(cmd, &e.id, &params).map_err(|why| refuse(why.to_string()))?,
        }
        if super::effectcmd::texture_load_effect(&e.id)
            && let Some(t) = params.get(effects::pixel::TEXTURE_IMAGE)
        {
            let invalid = || refuse("`textureImage` must be a texture as effect.list gives it".into());
            let text = t.as_str().ok_or_else(invalid)?;
            crate::cancel::check().map_err(|e| {
                budget.cancelled.set(true);
                e.to_string()
            })?;
            match effects::pixel::texture_within(text, &budget.pixels) {
                Ok(_) => {}
                Err(effects::pixel::TextureError::Invalid) => return Err(invalid()),
                Err(effects::pixel::TextureError::Budget) => {
                    return Err(refuse(format!("the output exceeds the texture decoding limit of {} pixels", budget.limit)));
                }
            }
        }
        let mut admitted = effects::new_effect(&e.id, &params).ok_or_else(|| refuse("no such effect".into()))?;
        if effects::is_three_d(&e.id) {
            // A hidden effect draws nothing: its symbols' art is not read, only looked up.
            let named = mapped_art::names(&admitted.params);
            let reads = e.visible && !named.is_empty();
            let before = effects::graphics_work();
            // The solids are built from the shape after the geometry effects before this one.
            let mut shape = n.clone();
            shape.appearance.effects.clone_from(&out);
            art.within_geometry(|| effects::validate_three_d_in(reads.then_some(doc), &shape, &e.id, &admitted.params)).map_err(refuse)?;
            art.charge(effects::graphics_work().saturating_sub(before)).map_err(refuse)?;
            if let Some(name) = art.missing(doc, &named) {
                return Err(refuse(format!("no symbol named `{name}`")));
            }
            art.admitted.borrow_mut().insert(n.id);
        }
        admitted.visible = e.visible;
        out.push(admitted);
    }
    let items = n.appearance.items.iter().flat_map(|i| i.effects());
    if out.iter().chain(items).filter(|e| effects::is_three_d(&e.id)).count() > 1 {
        return Err(super::effectcmd::ONE_3D.into());
    }
    Ok(out)
}

/// Largest base64 payload `plugin.install` accepts (the module limit, encoded).
const MAX_DATA_CHARS: usize = (32 << 20) / 3 * 4 + 4;

/// The extensions plug-in files have (File › Open installs them): a WebAssembly module, and a
/// JavaScript plug-in's manifest.
pub const EXTS: &[&str] = &["wasm", vectorcraft_plugins::js::PACKAGE_EXT];

/// The extension of the archives `plugin.install` and `plugin.inspect` read a plug-in from while
/// the Look Inside ZIP Archives preference is on (desktop only).
pub const ARCHIVE_EXT: &str = "zip";

/// The error of a `.zip` `path` while the Look Inside ZIP Archives preference is off.
pub const ARCHIVES_OFF: &str =
    "`path` is a .zip archive: turn on Preferences › Plug-ins & Scratch Disks › Look Inside ZIP Archives to install a plug-in from one";

/// Largest `.zip` archive read, in bytes.
#[cfg(not(target_arch = "wasm32"))]
const MAX_ARCHIVE_BYTES: usize = 64 << 20;

/// Most entries a `.zip` archive read may declare.
#[cfg(not(target_arch = "wasm32"))]
const MAX_ARCHIVE_ENTRIES: u64 = 4096;

/// Does `path` name a `.zip` archive ([`ARCHIVE_EXT`], any letter case)?
pub fn is_archive(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|x| x.eq_ignore_ascii_case(ARCHIVE_EXT))
}

/// The archive param `key` (`entry` or `archiveHash`) command `c`'s params give: `None` when it is
/// left out (or null). Anything but a non-empty string is an error, which `rule` describes.
fn archive_param<'a>(c: &str, p: &'a Value, key: &str, rule: &str) -> Result<Option<&'a str>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(e)) if !e.is_empty() => Ok(Some(e)),
        Some(_) => Err(bad(c, rule)),
    }
}

/// The plug-in module command `c`'s params give, loaded and checked, and its bytes: `path` (a
/// `.wasm` file, a `.vcplugin` manifest, or with the Look Inside ZIP Archives preference on a
/// `.zip` archive and the plug-in `entry` names in it, checked against `archiveHash` when given,
/// [`load_archive`]) or `dataBase64` (the module, with `name` shown as its source). A module that a
/// load in another place checked ([`Session::hand_in_checked_plugin`]) runs none of its code here.
fn load_given(s: &Session, c: &str, p: &Value) -> Result<(Plugin, Vec<u8>)> {
    let entry = archive_param(c, p, "entry", "`entry` must be the name of a .wasm or .vcplugin file in the .zip archive `path` gives")?;
    let archive_hash = archive_param(c, p, "archiveHash", "`archiveHash` must be the SHA-256 of the .zip archive `path` gives")?;
    let path = str_param(p, "path").filter(|s| !s.is_empty());
    let data = str_param(p, "dataBase64");
    let name = super::recorded_text(p, "name", c)?;
    if (entry.is_some() || archive_hash.is_some()) && (data.is_some() || !path.is_some_and(is_archive)) {
        return Err(bad(c, "`entry` and `archiveHash` name a plug-in in the .zip archive `path` gives, and need one"));
    }
    match (path, data) {
        (Some(path), None) if is_archive(path) => {
            #[cfg(not(target_arch = "wasm32"))]
            if !s.prefs.plugin_zip_archives {
                return Err(bad(c, ARCHIVES_OFF));
            }
            load_archive(c, path, entry, archive_hash)
        }
        (_, Some(data)) => {
            if data.len() > MAX_DATA_CHARS {
                return Err(bad(c, "`dataBase64` is larger than the module limit"));
            }
            let bytes = vectorcraft_format::base64_decode(data).ok_or_else(|| bad(c, "`dataBase64` is not valid base64"))?;
            let limits = vectorcraft_plugins::Limits::default();
            let hash = permissions::sha256_hex(&bytes);
            let plugin = match s.plugin_checked.iter().find(|k| k.hash == hash) {
                Some(k) => Plugin::load_checked(&bytes, limits, &k.manifest),
                None => Plugin::load(&bytes, limits),
            }
            .map_err(err)?;
            let plugin = match name {
                Some(name) => plugin.with_source(name),
                None => plugin,
            };
            Ok((plugin, bytes))
        }
        (Some(path), None) => load_path(path),
        (None, None) => Err(bad(c, "give `path` (a .wasm file) or `dataBase64` (the module)")),
    }
}

/// The permissions `grant` lists in command `c`'s params: `None` when it is left out (or null).
/// Anything but a list of permission names is an error.
fn grant_param(c: &str, p: &Value) -> Result<Option<Vec<Permission>>> {
    let Some(v) = p.get("grant").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let names = v.as_array().ok_or_else(|| bad(c, "`grant` must be a list of permission names"))?;
    let mut out = Vec::with_capacity(names.len());
    for n in names {
        let name = n.as_str().ok_or_else(|| bad(c, "`grant` must be a list of permission names"))?;
        let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
        out.push(Permission::parse(name).ok_or_else(|| bad(c, format!("`grant` names an unknown permission `{shown}`")))?);
    }
    Ok(Some(out))
}

/// What a person approved for one install: the module they were shown (its id, SHA-256 and the
/// permissions it lists) and whether they agreed to its heavy budget. Only the code that asked the
/// person sets it ([`Session::approve_plugin_install`]); no command can.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallApproval {
    pub id: String,
    pub hash: String,
    pub permissions: Vec<String>,
    pub heavy: bool,
}

impl InstallApproval {
    /// Is `plugin` the module this approval was given for?
    fn covers(&self, plugin: &Plugin) -> bool {
        let m = plugin.manifest();
        self.id == m.id && self.hash == plugin.hash() && self.permissions.iter().map(String::as_str).eq(permissions::names(&m.permissions()))
    }
}

impl Session {
    /// Hands in the manifest JSON `manifest` that a load of the module with SHA-256 `hash` read in
    /// another place (the web build's plug-in worker, [`vectorcraft_plugins::worker`]): a
    /// `plugin.inspect` or `plugin.install` of those very bytes (`dataBase64`) then loads the module
    /// with [`Plugin::load_checked`], which runs none of its code here. The newest
    /// [`MAX_CHECKED`] are kept.
    pub fn hand_in_checked_plugin(&mut self, hash: &str, manifest: Vec<u8>) {
        self.plugin_checked.retain(|c| c.hash != hash);
        if self.plugin_checked.len() >= MAX_CHECKED {
            self.plugin_checked.remove(0);
        }
        self.plugin_checked.push(Checked { hash: hash.to_string(), manifest });
    }

    /// Has a load in another place checked the module with SHA-256 `hash`
    /// ([`Session::hand_in_checked_plugin`])?
    pub fn plugin_checked(&self, hash: &str) -> bool {
        self.plugin_checked.iter().any(|c| c.hash == hash)
    }

    /// Does a plug-in run that calls commands hold the documents ([`FilterRun::begin_calls`])?
    pub fn plugin_calls_open(&self) -> bool {
        self.plugin_calling.is_some()
    }

    /// Applies the edit the active tool computes on another thread (a Shape Builder merge), as a
    /// command that edits waits for it, and keeps the edit in progress (a drag, a preview, typing)
    /// as its own undo step, as a run that calls commands does before it starts, so a run made away
    /// from the session is given the document with them and applies as an undo step of its own →
    /// whether that changed the document or the selection.
    pub fn settle_for_plugin_run(&mut self) -> Result<bool> {
        let before = self.active().map(|d| (Arc::clone(&d.doc), d.selection.clone()));
        self.finish_tool_edit_later()?;
        let finished = match (&before, self.active()) {
            (Some((doc, selection)), Some(d)) => !Arc::ptr_eq(doc, &d.doc) || *selection != d.selection,
            (None, None) => false,
            _ => true,
        };
        Ok(super::plugin_call::settle(self)? || finished)
    }

    /// Is command `id` the one that applies the output of the run that holds the documents?
    pub fn plugin_calls_end_with(&self, id: &str) -> bool {
        self.plugin_calling.as_ref().is_some_and(|c| c.cmd == id)
    }

    /// Makes the command call `id` with `args` that the run [`FilterRun::begin_calls`] started asked
    /// for, as a call of that run on the page makes it → its result, or why it didn't run. With no
    /// such run, nothing runs.
    pub fn plugin_call(&mut self, id: &str, args: &Value) -> std::result::Result<Value, vectorcraft_plugins::host::CallFailure> {
        let Some(mut c) = self.plugin_calling.take() else {
            return Err(vectorcraft_plugins::host::CallFailure {
                code: vectorcraft_plugins::host::CALL_NO_CONTEXT,
                why: EngineError::Cancelled.to_string(),
            });
        };
        // As a step of `plugin.run`: not journaled on its own, and a panic fails the call.
        let depth = self.depth;
        self.depth += 1;
        let r = crate::guard::catch_panic(|| c.run.given_symbols.call(self, &c.calls, id, args));
        self.depth = depth;
        self.plugin_calling = Some(c);
        r.unwrap_or_else(|msg| {
            let why = EngineError::Internal { cmd: id.to_string(), msg }.to_string();
            Err(vectorcraft_plugins::host::CallFailure { code: vectorcraft_plugins::host::CALL_COMMAND_FAILED, why })
        })
    }

    /// Hands in `output`, the output of the run [`FilterRun::begin_calls`] started, for the next run
    /// of the command that started it, with that run's params, to apply in its undo step.
    pub fn hand_in_plugin_calls(&mut self, output: Vec<u8>) {
        if let Some(c) = &self.plugin_calling {
            let r = &c.run;
            self.plugin_output = Some(HandedIn { serial: r.plugin.serial(), input: r.input.clone(), params: r.params.clone(), output });
        }
    }

    /// Ends the run [`FilterRun::begin_calls`] started, which has no output (it failed, or was
    /// canceled): every document and the session state go back to how they were before it.
    pub fn end_plugin_calls(&mut self) {
        if let Some(c) = self.plugin_calling.take() {
            // An output handed in for it is dropped with it: a later run with the same input and
            // params is not given it.
            self.plugin_output = None;
            let _ = c.tx.end(self, Err(EngineError::Cancelled));
        }
    }

    /// Lets the next `plugin.install` take its `grant` and `allowHeavy`, for the module `approval`
    /// describes. Call it only with what a person approved, just before that install.
    pub fn approve_plugin_install(&mut self, approval: InstallApproval) {
        self.plugin_install_approval = Some(approval);
    }

    /// Drops an approval that no install has spent.
    pub fn clear_plugin_install_approval(&mut self) {
        self.plugin_install_approval = None;
    }

    /// Makes `plugin.install` accept `grant` and `allowHeavy` from any request in this session.
    /// For the person starting the process (`vectorcraft-cli --allow-plugin-grants`), never for
    /// a request.
    pub fn allow_plugin_grants_from_requests(&mut self) {
        self.plugin_grants_from_requests = true;
    }
}

/// Would installing `plugin` take another module's place: one installed with its id and other
/// bytes, or, with none installed, the settings and cache the plug-in store keeps for its id?
fn takes_over(s: &Session, plugin: &Plugin) -> bool {
    match registry::get(plugin.id()) {
        Some(installed) => installed.hash() != plugin.hash(),
        None => s.has_plugin_storage(plugin.id()),
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: runs once in the next `plugin.install` on this thread after its checks and before it
    /// installs, as another session changing the plug-ins in between would.
    pub(crate) static BEFORE_INSTALL: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs once in the next `plugin.install` on this thread right after it reads the grant
    /// held for the id.
    pub(crate) static AFTER_GRANT_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs once in the next `plugin.install` on this thread after it installs and before it
    /// writes the store.
    pub(crate) static BEFORE_STORE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs once on this thread when [`keep_installed`] has written the module to the store
    /// and before it writes the grant.
    pub(crate) static BEFORE_GRANT_STORED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs once on this thread when [`hold_plugin_changes`] finds the lock held and waits.
    pub(crate) static WHILE_WAITING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs once in the next `plugin.reload` on this thread after its load started and before
    /// it installs, as another session loading a folder in between would.
    pub(crate) static BEFORE_RELOAD_INSTALLS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs once on this thread when a `plugin.retry` has loaded a folder file again and
    /// before it updates the folder's report.
    pub(crate) static AFTER_FILE_RETRIED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Held by `plugin.install` from its first read of the grant until the store holds what it
/// installed, throughout by `plugin.remove`, and while the loads of the stored plug-ins
/// ([`Session::load_stored_plugins`]) and of a plug-ins folder install what they loaded: these run
/// one after the other across sessions. It is not held while the modules load, so a session's
/// plug-in commands don't wait for another session's loads.
static PLUGIN_CHANGES: Mutex<()> = Mutex::new(());

/// Takes [`PLUGIN_CHANGES`], waiting while another session holds it.
pub(crate) fn hold_plugin_changes() -> std::sync::MutexGuard<'static, ()> {
    match PLUGIN_CHANGES.try_lock() {
        Ok(held) => held,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            #[cfg(test)]
            if let Some(waiting) = WHILE_WAITING.take() {
                waiting();
            }
            PLUGIN_CHANGES.lock().unwrap_or_else(|e| e.into_inner())
        }
    }
}

/// Takes [`PLUGIN_CHANGES`] when no other session holds it, without waiting.
pub(crate) fn try_hold_plugin_changes() -> Option<std::sync::MutexGuard<'static, ()>> {
    match PLUGIN_CHANGES.try_lock() {
        Ok(held) => Some(held),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// Tests: whether [`PLUGIN_CHANGES`] could be taken now.
#[cfg(test)]
pub(crate) fn plugin_changes_free() -> bool {
    !matches!(PLUGIN_CHANGES.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

/// `plugin.install`: loads and checks the module, refuses `grant` and `allowHeavy` that neither an
/// [`InstallApproval`] for this module nor the session allows, one that asks for a heavy budget
/// unless `allowHeavy` says a person agreed, one that lists permissions no person has granted this
/// very module unless `grant` lists them all, one that would take another module's place
/// ([`takes_over`]) unless `replace` is true, and one whose SHA-256 isn't the `hash` given. It then
/// checks the plug-in installed under the id and its grant again while it records the grant with
/// the module's hash and installs it ([`registry::install_checked`]), and only then keeps both for
/// the next start → its `plugin.list` entry. A refused install changes neither the plug-in store
/// nor the plug-ins and grants of the process. A module that lists no permissions ends any grant
/// held for its id. A `plugin.remove` in another session waits until the install has written the
/// store. With a plug-in store, all of it happens in a turn on the store ([`StoreTurn`]), so another
/// process using the same folder changes it before or after; when the store can't be locked, nothing
/// is installed.
fn install(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.install";
    // One use: spent whatever this install does.
    let approval = s.plugin_install_approval.take();
    let replace = match super::given(p, "replace") {
        None => None,
        Some(_) => Some(switch_or(p, "replace", false, C)?),
    };
    let allow_heavy = switch_or(p, "allowHeavy", false, C)?;
    let grant = grant_param(C, p)?;
    let (plugin, bytes) = load_given(s, C, p)?;
    // `hash` pins the module the user was shown: one with other bytes is refused.
    if let Some(h) = p.get("hash").filter(|v| !v.is_null())
        && h.as_str() != Some(plugin.hash())
    {
        return Err(bad(C, "the module doesn't have the SHA-256 `hash` gives: nothing was installed"));
    }
    // A removal in another session waits until the store holds what this install wrote, and so
    // does a change of the store by another process.
    let _held = hold_plugin_changes();
    let turn =
        s.plugin_store_turn().map_err(|e| EngineError::Other(format!("{C}: {}: {e}: nothing was installed", crate::store::STORE_NOT_LOCKED)))?;
    // The grant the checks below count on, the approval included. The install checks it again,
    // with the plug-in installed under the id, before anything is stored: another session may
    // change either in between.
    let seen_grant = registry::granted(plugin.id());
    #[cfg(test)]
    if let Some(between) = AFTER_GRANT_READ.take() {
        between();
    }
    let installed_already = || bad(C, format!("a plug-in with id {:?} is already installed", plugin.id()));
    let taken_over = || {
        let name = permissions::display_text(&plugin.manifest().name, permissions::MAX_SHOWN_NAME);
        bad(
            C,
            format!(
                "“{name}” is another module than the plug-in with id {:?} and would get the settings and cache kept for it: install it with `replace: true` once the user agrees",
                plugin.id()
            ),
        )
    };
    if replace == Some(false) && registry::get(plugin.id()).is_some() {
        return Err(installed_already());
    }
    // Another module under the id gets the settings and cache kept for it: whoever installs it asks
    // the user first.
    if replace != Some(true) && takes_over(s, &plugin) {
        return Err(taken_over());
    }
    let (installed_already, taken_over) = (installed_already(), taken_over());
    // `grant` and `allowHeavy` say that a person agreed, and a request alone can't say that.
    let approval = approval.filter(|a| a.covers(&plugin));
    if !s.plugin_grants_from_requests && ((grant.is_some() && approval.is_none()) || (allow_heavy && !approval.is_some_and(|a| a.heavy))) {
        return Err(bad(
            C,
            "`grant` and `allowHeavy` take effect only in a session started with --allow-plugin-grants: approve the plug-in in the desktop app",
        ));
    }
    // A plug-in never calls a command no plug-in may call, whatever its manifest lists.
    let (unknown, refused) = super::plugin_call::check_allowlist(plugin.manifest());
    if let Some(id) = refused.first() {
        let (name, id) = (
            permissions::display_text(&plugin.manifest().name, permissions::MAX_SHOWN_NAME),
            permissions::display_text(id, permissions::MAX_SHOWN_FIELD),
        );
        return Err(bad(C, format!("“{name}” lists `{id}` in `commandAllowlist`, which a plug-in may not call")));
    }
    let unknown: Vec<String> = unknown.into_iter().map(str::to_string).collect();
    // A heavy plug-in is installed once a person agrees.
    if plugin.manifest().budget == Budget::Heavy && !allow_heavy {
        let (minutes, times) = vectorcraft_plugins::heavy_terms(plugin.manifest().kind);
        let name = permissions::display_text(&plugin.manifest().name, permissions::MAX_SHOWN_NAME);
        if plugin.manifest().kind == Kind::Exporter {
            return Err(bad(
                C,
                format!(
                    "“{name}” asks for a heavy budget (each export up to {minutes} minutes and up to {times} times an export's usual instructions): a person has to approve it in the desktop app, or pass `allowHeavy: true` in a session started with --allow-plugin-grants"
                ),
            ));
        }
        return Err(bad(
            C,
            format!(
                "“{name}” asks for a heavy budget (each run up to {minutes} minutes and {times} times the usual instructions): a person has to approve it in the desktop app, or pass `allowHeavy: true` in a session started with --allow-plugin-grants"
            ),
        ));
    }
    // A plug-in that lists permissions installs once they are granted, unless a grant recorded for
    // this very module already covers all of them.
    let m = plugin.manifest();
    let wanted = m.permissions();
    let needs_approval = || {
        let name = permissions::display_text(&m.name, permissions::MAX_SHOWN_NAME);
        let asked = permissions::names(&wanted).join(", ");
        bad(
            C,
            format!(
                "“{name}” asks for the permissions {asked}: a person has to approve them in the desktop app, or pass `grant` in a session started with --allow-plugin-grants"
            ),
        )
    };
    let granted_here = grant.as_ref().is_some_and(|g| wanted.iter().all(|w| g.contains(w)));
    // Without a plug-in store, the grant read above approves the module or doesn't.
    let approved = match s.plugin_dir {
        None => !m.asks_permissions() || seen_grant.as_ref().is_some_and(|g| g.covers(&m.id, plugin.hash(), &wanted)),
        Some(_) => s.plugin_approved(&plugin),
    };
    if !approved && !granted_here {
        return Err(needs_approval());
    }
    let needs_approval = needs_approval();
    let (id, hash, asks) = (m.id.clone(), plugin.hash().to_string(), m.asks_permissions());
    let g = Grant { id: id.clone(), hash: hash.clone(), permissions: wanted };
    let update = if asks { registry::GrantUpdate::Record(GrantToken::after_engine_approval(g.clone())) } else { registry::GrantUpdate::Revoke };
    // Another module installed under the id since the checks above takes the place they found free,
    // or held by these bytes. A grant that changed since no longer approves what they approved,
    // unless `grant` approves this module by itself or the new grant covers it.
    let check = |installed: Option<&Plugin>, held: Option<&Grant>| {
        if let Some(installed) = installed {
            match replace {
                Some(false) => return Err(installed_already),
                None if installed.hash() != hash => return Err(taken_over),
                _ => {}
            }
        }
        if asks && !granted_here && held != seen_grant.as_ref() && !held.is_some_and(|h| h.covers(&id, &hash, &g.permissions)) {
            return Err(needs_approval);
        }
        Ok(())
    };
    #[cfg(test)]
    if let Some(between) = BEFORE_INSTALL.take() {
        between();
    }
    // The plug-in gets the settings and cache kept for its id. A module without permissions takes
    // the id over, so nothing the user approved for the id applies any more.
    let installed = registry::install_checked(plugin, update, check, || s.attach_plugin_storage(&turn, &id), err)?;
    #[cfg(test)]
    if let Some(between) = BEFORE_STORE.take() {
        between();
    }
    let stored = keep_installed(s, &turn, &id, &bytes, asks.then_some(g));
    // Installing a disabled plug-in again (an updated version) turns it on for the next launch too,
    // also when it is disabled by its stored file alone (it stopped a launch while loading). When
    // the new version could not replace the stored file, the old one stays disabled.
    let file = s.stored_plugin_file(&id);
    let mut changed = false;
    if file.is_none() || stored {
        changed = safe_mode::set_enabled(&safe_mode::Item::of(&installed), true);
        if let Some(file) = file {
            changed |= safe_mode::set_enabled(&safe_mode::Item::file(file), true);
        }
    }
    if changed {
        s.store_disabled_plugins_in(&turn);
    }
    drop(turn);
    s.plugins_changed_for_events();
    end_plugin_tool(s, installed.id())?;
    let mut v = describe_installed(&installed);
    if !unknown.is_empty() {
        v["unknownCommands"] = json!(unknown);
    }
    Ok(v)
}

/// Keeps the plug-in `id` that `plugin.install` installed, its module `bytes`, in the plug-in store,
/// in `turn`, with `grant` when its module lists permissions (`None`: it lists none, and the grant
/// held for the id is removed) → whether the store now holds the new module (`false` without a
/// store).
///
/// Installed plug-ins stay installed after a restart (#2541). The module is written first and its
/// grant only once it is there; when the grant can't be written, the store gets the module it held
/// back. A failed write of that module is only logged: the store then holds the new module, which
/// the grant doesn't cover. A write that reports a failure may still have put the old module back,
/// so the store is read again to tell which module it holds. A stored module that can't be read back
/// isn't replaced by one that needs a grant.
pub(crate) fn keep_installed(s: &Session, turn: &StoreTurn, id: &str, bytes: &[u8], grant: Option<Grant>) -> bool {
    let asks = grant.is_some();
    let previous = s.stored_plugin_bytes(id);
    let mut stored = (previous.is_ok() || !asks) && s.store_plugin(turn, id, bytes);
    #[cfg(test)]
    if let Some(between) = BEFORE_GRANT_STORED.take() {
        between();
    }
    let holds_new = |s: &Session| s.stored_plugin_bytes(id).is_ok_and(|held| held.as_deref() == Some(bytes));
    match grant {
        Some(g) => {
            if stored && s.store_grant_in(turn, id, Some(g)).is_err() {
                stored = !s.put_back_plugin(turn, id, previous.ok().flatten().as_deref()) && holds_new(s);
            }
        }
        None => {
            // When the write failed, the old stored module stays in the folder and needs its grant
            // at the next launch. A grant that can't be removed still approves the old bytes, so the
            // store gets the module it held back. When that module can't be read or written back, or
            // there was none, no module goes with the grant, and the grant stops counting for every
            // session in the process attached to the folder. A grants file that is too large or
            // doesn't hold a list approves nothing, and the new module stays; one that can't be
            // opened or read may approve the old bytes once it reads again.
            let writes = s.grant_writes();
            if stored && s.store_grant_in(turn, id, None).is_err() && s.holds_plugin_grant(id) {
                let back = previous.as_ref().is_ok_and(|held| s.put_back_plugin(turn, id, held.as_deref()));
                stored = !back && holds_new(s);
                if !back || matches!(previous, Ok(None)) {
                    s.ignore_stored_grant(id, writes);
                }
            }
        }
    }
    stored
}

/// `plugin.inspect`: what installing the module would install, without installing it, whether that
/// needs the user to grant its permissions first (`needsApproval`) and whether it would take
/// another module's place (`needsReplace`).
fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    load_given(s, "plugin.inspect", p).map(|(plugin, _)| {
        let mut v = describe(&plugin);
        v["needsApproval"] = json!(!s.plugin_approved(&plugin));
        v["needsReplace"] = json!(takes_over(s, &plugin));
        let (unknown, refused) = super::plugin_call::check_allowlist(plugin.manifest());
        if !unknown.is_empty() {
            v["unknownCommands"] = json!(unknown);
        }
        if !refused.is_empty() {
            v["refusedCommands"] = json!(refused);
        }
        let translations = &plugin.manifest().translations;
        if !translations.is_empty() {
            v["translations"] = serde_json::to_value(translations).unwrap_or(Value::Null);
        }
        v
    })
}

/// The plug-in in the `.wasm` file `path`, or in the `.vcplugin` manifest `path` and the `.js` file
/// it names, and its module: for a JavaScript plug-in, the manifest with the script's text
/// ([`registry::read_js_package`]). Under automation read roots the script must be inside them too,
/// and each file is checked again once open, by its real path ([`opened_check`]).
#[cfg(not(target_arch = "wasm32"))]
fn load_path(path: &str) -> Result<(Plugin, Vec<u8>)> {
    crate::file_access::check_read(path).map_err(EngineError::Other)?;
    let limits = vectorcraft_plugins::Limits::default();
    let file = std::path::Path::new(path);
    let opened = opened_check(crate::file_access::ScopeHandle::capture());
    let bytes = if registry::is_js_package(file) {
        let allow = |script: &std::path::Path| match script.to_str() {
            Some(script) => crate::file_access::check_read(script),
            None => Err(format!("automation path rejected: {} isn't valid text", script.display())),
        };
        registry::read_js_package_bound(file, &allow, &opened).map_err(err)?
    } else {
        let bound = |f: &std::fs::File| registry::check_opened(&opened, f, file);
        crate::store::read_capped_checked(file, limits.max_module_bytes as u64, bound).map_err(EngineError::Other)?
    };
    Ok((Plugin::load(&bytes, limits).map_err(err)?.with_source(path), bytes))
}

#[cfg(target_arch = "wasm32")]
fn load_path(_: &str) -> Result<(Plugin, Vec<u8>)> {
    Err(EngineError::Other("installing from a path is not available on the web; pass the module as `dataBase64`".into()))
}

/// The `.zip` archive `path`, read whole: at most [`MAX_ARCHIVE_BYTES`], under automation read
/// roots only inside them, and checked again once open, by its real path ([`opened_check`]).
#[cfg(not(target_arch = "wasm32"))]
fn read_archive(path: &str) -> std::result::Result<Vec<u8>, String> {
    crate::file_access::check_read(path)?;
    let opened = opened_check(crate::file_access::ScopeHandle::capture());
    registry::read_regular_file(std::path::Path::new(path), MAX_ARCHIVE_BYTES, &opened).map_err(|e| e.to_string())
}

/// The error of a `.zip` archive with two entries of one name, as stored or as decoded.
#[cfg(not(target_arch = "wasm32"))]
const DUPLICATE_NAME: &str = "the .zip archive holds two entries with one name";

/// The entries of the `.zip` archive `bytes`, in the central directory's order, without those whose
/// stored names contain backslashes. The names, the file types and the bytes of an install all come
/// from this one listing, so an archive with several end records is checked and read through the
/// same central directory. An archive that declares more than [`MAX_ARCHIVE_ENTRIES`] entries, or
/// other than the number its directory holds, or that stores one name twice, is refused.
#[cfg(not(target_arch = "wasm32"))]
fn archive_entries(bytes: &[u8]) -> std::result::Result<Vec<craft_zip::lenient::ZipEntry>, String> {
    const DAMAGED: &str = "the .zip archive's list of entries is damaged";
    let show_error = |e: craft_zip::lenient::ZipError| permissions::display_text(&e.to_string(), 4 * permissions::MAX_SHOWN_FIELD);
    let max = MAX_ARCHIVE_ENTRIES as usize;
    let archive = craft_zip::lenient::parse(bytes, max).map_err(show_error)?;
    if archive.declared_entries > MAX_ARCHIVE_ENTRIES {
        return Err(format!("the .zip archive declares {} entries, more than {MAX_ARCHIVE_ENTRIES}", archive.declared_entries));
    }
    if archive.declared_entries != archive.entries.len() as u64 {
        return Err(DAMAGED.into());
    }
    // The names as stored: the listing decodes them and replaces their backslashes.
    let stored = craft_zip::lenient::file::directory_record_names(&mut std::io::Cursor::new(bytes), bytes.len() as u64, max).map_err(show_error)?;
    if stored.len() != archive.entries.len() || stored.last().is_some_and(|last| record_follows(bytes, last.offset)) {
        return Err(DAMAGED.into());
    }
    let mut seen = std::collections::HashSet::new();
    if !stored.iter().all(|record| seen.insert(record.name.as_slice())) {
        return Err(DUPLICATE_NAME.into());
    }
    Ok(archive.entries.into_iter().zip(&stored).filter(|(_, record)| !record.name.contains(&b'\\')).map(|(entry, _)| entry).collect())
}

/// Does another central directory record follow the one at `offset` of the `.zip` archive `bytes`?
#[cfg(not(target_arch = "wasm32"))]
fn record_follows(bytes: &[u8], offset: u64) -> bool {
    let Some(record) = usize::try_from(offset).ok().and_then(|at| bytes.get(at..)) else { return false };
    // The record's fixed part is 46 bytes, with the lengths of its name, extra field and comment.
    let length = |at: usize| record.get(at..).and_then(|b| b.first_chunk::<2>()).map_or(0, |b| usize::from(u16::from_le_bytes(*b)));
    record.get(46 + length(28) + length(30) + length(32)..).is_some_and(|next| next.starts_with(b"PK\x01\x02"))
}

/// The plug-ins among an archive's `entries` ([`archive_entries`]): the names of its `.wasm` and
/// `.vcplugin` file entries, in the archive's order. An archive with two entries of one decoded
/// name, or a plug-in entry that is not a regular file, is refused. Entries whose names climb out of
/// the archive (`..`, an absolute path, a drive) or hold AppleDouble metadata (a `__MACOSX`
/// component or a file name starting with `._`) are left out.
#[cfg(not(target_arch = "wasm32"))]
fn plugin_entries(entries: &[craft_zip::lenient::ZipEntry]) -> std::result::Result<Vec<String>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for entry in entries {
        let name = entry.name.as_str();
        if !seen.insert(name) {
            return Err(DUPLICATE_NAME.into());
        }
        let mut parts = name.rsplit('/');
        let file = parts.next().unwrap_or_default();
        let metadata = file.starts_with("._") || file == "__MACOSX" || parts.any(|part| part == "__MACOSX");
        if metadata || entry.is_dir || craft_zip::has_traversal_component(name) {
            continue;
        }
        if !file.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))) {
            continue;
        }
        if entry.special_kind().is_some() {
            let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
            return Err(format!("the .zip archive's entry {shown} is not a regular file"));
        }
        out.push(name.to_string());
    }
    Ok(out)
}

/// The plug-ins the `.zip` archive at `path` holds, as `plugin.install`'s `entry` names them: its
/// `.wasm` and `.vcplugin` file entries, in the archive's order ([`plugin_entries`]), and the
/// archive's SHA-256, which `archiveHash` takes. Install Plug-in… asks which one to install when
/// there are several. Desktop only.
#[cfg(not(target_arch = "wasm32"))]
pub fn archive_plugins(path: &str) -> std::result::Result<(Vec<String>, String), String> {
    let bytes = read_archive(path)?;
    Ok((plugin_entries(&archive_entries(&bytes)?)?, permissions::sha256_hex(&bytes)))
}

/// The names of the first eight of an archive's `plugins` for an error, and how many more there are.
#[cfg(not(target_arch = "wasm32"))]
fn shown_plugins(plugins: &[String]) -> (String, usize) {
    const MAX_NAMES: usize = 8;
    let names: Vec<_> = plugins.iter().take(MAX_NAMES).map(|name| permissions::display_text(name, permissions::MAX_SHOWN_FIELD)).collect();
    (names.join(", "), plugins.len().saturating_sub(MAX_NAMES))
}

/// The plug-in in the `.zip` archive `path` that `entry` names, for command `c`, and its module:
/// a `.wasm` entry's bytes, or a `.vcplugin` entry's manifest with the text of the `.js` entry
/// beside it that its `script` names ([`registry::js_package_bundle`]). The folder is taken from
/// the slash-separated entry name. Without `entry`, the archive must hold one plug-in
/// ([`plugin_entries`]). With `archive_hash`, an archive whose SHA-256 differs is refused. Each
/// entry is found by its name in one listing ([`archive_entries`]), checked to be a regular file,
/// and read up to its limit (the module limit, [`vectorcraft_plugins::manifest::MAX_MANIFEST_BYTES`],
/// [`vectorcraft_plugins::js::MAX_SCRIPT_BYTES`]). Its source is shown as the archive's path and
/// the entry's name.
#[cfg(not(target_arch = "wasm32"))]
fn load_archive(c: &str, path: &str, entry: Option<&str>, archive_hash: Option<&str>) -> Result<(Plugin, Vec<u8>)> {
    let fail = |e: String| bad(c, format!("{}: {e}", shown_file(path)));
    let bytes = read_archive(path).map_err(fail)?;
    if archive_hash.is_some_and(|h| h != permissions::sha256_hex(&bytes)) {
        return Err(fail("the archive doesn't have the SHA-256 `archiveHash` gives: nothing was read from it".into()));
    }
    let entries = archive_entries(&bytes).map_err(fail)?;
    let plugins = plugin_entries(&entries).map_err(fail)?;
    let name = match (entry, plugins.as_slice()) {
        (Some(e), _) if plugins.iter().any(|n| n == e) => e.to_string(),
        (Some(e), _) => {
            let shown = permissions::display_text(e, permissions::MAX_SHOWN_FIELD);
            return Err(fail(format!("the archive holds no .wasm or .vcplugin entry {shown}")));
        }
        (None, [only]) => only.clone(),
        (None, []) => return Err(fail("the archive holds no .wasm or .vcplugin plug-in".into())),
        (None, many) => {
            let total = many.len();
            return Err(match shown_plugins(many) {
                (names, 0) => fail(format!("the archive holds several plug-ins: give `entry` ({total} total): {names}")),
                (names, n) => fail(format!("the archive holds several plug-ins: give `entry` ({total} total): {names} and {n} more")),
            });
        }
    };
    let limits = vectorcraft_plugins::Limits::default();
    let read = |name: &str, max: usize| -> vectorcraft_plugins::Result<Vec<u8>> {
        let io = |e: String| vectorcraft_plugins::Error::Io(e);
        let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
        let entry = entries.iter().find(|e| e.name == name).ok_or_else(|| io(format!("the archive holds no entry {shown}")))?;
        if entry.is_dir || entry.special_kind().is_some() {
            return Err(io(format!("the archive's entry {shown} is not a regular file")));
        }
        craft_zip::lenient::read_entry(&bytes, entry, max as u64).map_err(|e| {
            let detail = permissions::display_text(&e.to_string(), 4 * permissions::MAX_SHOWN_FIELD);
            io(format!("{shown}: {detail}"))
        })
    };
    let is_js_package = name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(vectorcraft_plugins::js::PACKAGE_EXT));
    let module = if is_js_package {
        let manifest = read(&name, vectorcraft_plugins::manifest::MAX_MANIFEST_BYTES).map_err(err)?;
        let folder = name.rfind('/').map_or("", |i| &name[..=i]);
        let shown = permissions::display_text(&name, permissions::MAX_SHOWN_FIELD);
        registry::js_package_bundle(&manifest, &shown, |script| read(&format!("{folder}{script}"), vectorcraft_plugins::js::MAX_SCRIPT_BYTES))
            .map_err(err)?
    } else {
        read(&name, limits.max_module_bytes).map_err(err)?
    };
    let plugin = Plugin::load(&module, limits).map_err(err)?.with_source(format!("{path} › {name}"));
    Ok((plugin, module))
}

#[cfg(target_arch = "wasm32")]
fn load_archive(c: &str, _: &str, _: Option<&str>, _: Option<&str>) -> Result<(Plugin, Vec<u8>)> {
    Err(bad(c, "the web build does not read .zip archives"))
}

/// The plug-in folder last loaded, the plug-in store whose grants it was loaded with, what
/// happened, the load whose report it is ([`FOLDER_LOADS`]), and whether a file failed because no
/// loader thread was left to load it ([`vectorcraft_plugins::loader::NO_THREAD`]), so that the next
/// [`sync_prefs`] loads the folder again.
type FolderRecord = (String, Option<std::path::PathBuf>, Arc<Mutex<FolderReport>>, u64, bool);

/// A folder load's shared report, including updates to records covered by later loads.
/// Locked after [`FOLDER`] when both locks are held.
struct FolderReport {
    value: Value,
    /// Files cleared while the load is pending, with an id for successful retries.
    retries: BTreeMap<PathBuf, Option<Value>>,
}

impl FolderReport {
    /// Shares a folder report with no pending updates.
    fn shared(value: Value) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self { value, retries: BTreeMap::new() }))
    }

    /// Updates a finished report or saves a retry or clear for when the load ends.
    fn retried(&mut self, file: &Path, loaded: &[Value], failed: &[Value]) {
        if self.value["loading"] == true {
            if let Some(id) = loaded.first() {
                self.retries.insert(file.to_path_buf(), Some(id.clone()));
            } else if failed.is_empty() {
                self.retries.entry(file.to_path_buf()).or_insert(None);
            }
            return;
        }
        if let Some(rows) = self.value.get_mut("failed").and_then(Value::as_array_mut) {
            rows.retain(|row| row.get("file").and_then(Value::as_str).map(Path::new) != Some(file));
            let added = rows.len();
            rows.extend(failed.iter().cloned());
            sanitize_folder_failures(&mut rows[added..]);
        }
        if let Some(ids) = self.value.get_mut("loaded").and_then(Value::as_array_mut) {
            for id in loaded {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
    }
}

/// `report`, locked.
fn locked(report: &Arc<Mutex<FolderReport>>) -> std::sync::MutexGuard<'_, FolderReport> {
    report.lock().unwrap_or_else(|e| e.into_inner())
}

/// The number of the last load recorded here ([`FOLDER_LOADS`]) and its folder report, if the
/// record has one. Forgetting the folder or canceling its load clears the report.
type LastFolder = (u64, Option<FolderRecord>);

/// The [`LastFolder`] of the process.
static FOLDER: Mutex<ProcessSetting<LastFolder>> = Mutex::new(ProcessSetting::new((0, None)));

/// [`FOLDER`], locked.
fn last_folder() -> std::sync::MutexGuard<'static, ProcessSetting<LastFolder>> {
    FOLDER.lock().unwrap_or_else(|e| e.into_inner())
}

/// The records `last` keeps, the one in force last.
fn folder_records(last: &mut ProcessSetting<LastFolder>) -> impl Iterator<Item = &mut FolderRecord> {
    last.values_mut().filter_map(|(_, record)| record.as_mut())
}

/// Forgets the plug-in folder for `s` so applying the preference loads it again. Keeps the
/// number of the record it clears so later recorded loads still take precedence over older reloads.
fn forget_last_folder(last: &mut ProcessSetting<LastFolder>, s: &Session) {
    last.set((last.get().0, None), Some(s.setter));
}

/// Publishes the report with pending retries and clears, or removes the records of `token`.
fn folder_load_ended(last: &mut ProcessSetting<LastFolder>, token: u64, report: Option<(&Value, bool)>) {
    for (_, kept) in last.values_mut() {
        let Some((_, _, listing, t, retry_load)) = kept else { continue };
        if *t != token {
            continue;
        }
        let Some((value, retry)) = report else {
            *kept = None;
            continue;
        };
        let mut listing = locked(listing);
        listing.value = value.clone();
        for (file, id) in std::mem::take(&mut listing.retries) {
            listing.retried(&file, id.as_slice(), &[]);
        }
        *retry_load = retry;
    }
}

/// The number of the last folder load [`sync_prefs`] or `plugin.reload` started. [`sync_prefs`]
/// keeps it in [`FOLDER`] while its load runs, so only that load replaces or clears the record, and
/// a `plugin.reload` keeps its report unless a load started after it and was not taken back.
static FOLDER_LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Loads the Additional Plug-ins Folder preference (`*.wasm`) when it is set and it, or the
/// session's plug-in store, has changed since the last load. Runs whenever preferences are applied
/// (startup, `prefs.set`). With [`Session::load_plugins_in_background`] on, it returns while the
/// modules load, and `plugin.list` reports the folder as loading until they are installed. Off, it
/// returns once the folder's plug-ins are installed, also while another session is still loading
/// the same folder. Native only.
pub(crate) fn sync_prefs(s: &mut Session) {
    let folder = s.prefs.plugins_folder.trim().to_string();
    // In Safe Mode nothing loads, and the folder is loaded once it ends ([`load_prefs_folder`]).
    if folder.is_empty() || safe_mode::active() {
        return;
    }
    // This session's own load of the folder, still running, is waited for unless loads go on in the
    // background.
    if s.plugin_loads.iter().any(|l| matches!(l, PluginLoad::Folder(f) if f.loads(&folder, &s.plugin_dir))) {
        if !s.plugin_loads_in_background {
            s.finish_plugin_loads();
        }
        return;
    }
    let token = {
        let mut last = last_folder();
        // A folder another session is still loading is loaded here too: that load may end with its
        // session, and this one returns once its own plug-ins are installed.
        // A load in which a file found no thread to load it is tried again.
        if last
            .get()
            .1
            .as_ref()
            .is_some_and(|(f, store, r, _, retry)| *f == folder && *store == s.plugin_dir && locked(r).value["loading"] != true && !retry)
        {
            return;
        }
        let token = FOLDER_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let report = FolderReport::shared(json!({"folder": folder, "loading": true}));
        let record = (folder.clone(), s.plugin_dir.clone(), report, token, false);
        last.set((token, Some(record)), Some(s.setter));
        token
    };
    let load = start_folder(s, &folder, Some(token));
    s.queue_plugin_load(PluginLoad::Folder(load));
}

/// The Additional Plug-ins Folder preference of `s` is about to be cleared: when it is the folder last
/// loaded, that is forgotten, so setting the preference to it again loads it again.
pub(crate) fn forget_prefs_folder(s: &mut Session) {
    let mut last = last_folder();
    if last.get().1.as_ref().is_some_and(|(f, _, _, _, _)| f == s.prefs.plugins_folder.trim()) {
        forget_last_folder(&mut last, s);
    }
}

/// A time that the plug-in folder last loaded ([`FOLDER`]) can be taken back to.
pub(crate) struct SavedFolder {
    last: SavedSetting,
    /// The number of the last load started by then ([`FOLDER_LOADS`]).
    loads: u64,
}

impl SavedFolder {
    pub(crate) fn now(s: &Session) -> Self {
        let mut last = last_folder();
        Self { last: last.save(s.setter, |saved| last_folder().close(saved)), loads: FOLDER_LOADS.load(std::sync::atomic::Ordering::Relaxed) }
    }

    /// The Additional Plug-ins Folder preference of `s` is back as it was: so is the folder last loaded, without
    /// loading it again, which would install plug-ins removed since it loaded. The loads `s` started since end without
    /// installing more. A folder that another session or a `plugin.reload` loaded since stays the one last loaded when
    /// it was after those of `s`. One whose load ended since has its report ([`folder_load_ended`]).
    pub(crate) fn put_back(self, s: &mut Session) {
        let started_since = |l: &PluginLoad| matches!(l, PluginLoad::Folder(f) if f.record.is_some_and(|token| token > self.loads));
        let (since, before) = std::mem::take(&mut s.plugin_loads).into_iter().partition::<Vec<_>, _>(started_since);
        s.plugin_loads = before.into();
        for load in since {
            s.cancel_plugin_load(load);
        }
        last_folder().take_back(&self.last);
    }
}

/// Turns Safe Mode on for `--safe-mode`, before the plug-in folder is attached: no plug-in loads or
/// runs in this process from then on.
pub fn start_in_safe_mode() {
    safe_mode::set_active(Some(safe_mode::Source::Flag));
}

/// Loads the stored plug-ins and the Additional Plug-ins Folder preference: the app calls it when
/// the user leaves the choice after a launch that stopped with Disable or Start Normally, which
/// turns Safe Mode off first.
pub fn load_prefs_folder(s: &mut Session) {
    s.load_stored_plugins();
    forget_last_folder(&mut last_folder(), s);
    sync_prefs(s);
}

/// The modules of a folder loading ([`registry::FolderLoad`]); the web build has none.
#[cfg(not(target_arch = "wasm32"))]
type FolderModules = registry::FolderLoad;
#[cfg(target_arch = "wasm32")]
type FolderModules = std::convert::Infallible;

/// A load of the plug-ins in a folder ([`start_folder`]), which [`install_folder`] installs as the
/// modules load and [`end_folder`] ends.
pub(crate) struct FolderPending {
    folder: String,
    /// The plug-in store whose grants it loads with.
    store: Option<std::path::PathBuf>,
    /// The load's number in [`FOLDER`] when [`end_folder`] keeps its report as the folder last
    /// loaded ([`sync_prefs`]).
    record: Option<u64>,
    /// A `plugin.reload`'s load: [`end_folder`] keeps its report as the folder last loaded unless
    /// that is the one of a load started after it.
    reload: bool,
    /// The modules loading, or the report of a folder that can't be loaded; `None` once ended.
    load: Option<std::result::Result<FolderModules, Value>>,
    /// Whether the modules not installed yet were dropped ([`FolderPending::cancel`]).
    canceled: bool,
}

impl FolderPending {
    /// Whether every module has been installed or reported.
    pub(crate) fn done(&self) -> bool {
        match &self.load {
            #[cfg(not(target_arch = "wasm32"))]
            Some(Ok(load)) => load.done(),
            #[cfg(target_arch = "wasm32")]
            Some(Ok(never)) => match *never {},
            Some(Err(_)) | None => true,
        }
    }

    /// Starts the modules loading, unless they started already.
    pub(crate) fn start(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(Ok(load)) = &mut self.load {
            load.start();
        }
    }

    /// The installs and removals its modules are checked against (`None`: the folder couldn't be
    /// listed, or the load ended).
    pub(crate) fn changes(&self) -> Option<&registry::LoadChanges> {
        match &self.load {
            #[cfg(not(target_arch = "wasm32"))]
            Some(Ok(load)) => Some(load.changes()),
            #[cfg(target_arch = "wasm32")]
            Some(Ok(never)) => match *never {},
            Some(Err(_)) | None => None,
        }
    }

    /// [`FolderPending::changes`], to adopt an earlier load's.
    pub(crate) fn changes_mut(&mut self) -> Option<&mut registry::LoadChanges> {
        match &mut self.load {
            #[cfg(not(target_arch = "wasm32"))]
            Some(Ok(load)) => Some(load.changes_mut()),
            #[cfg(target_arch = "wasm32")]
            Some(Ok(never)) => match *never {},
            Some(Err(_)) | None => None,
        }
    }

    /// Whether something can be installed or reported now, without waiting.
    pub(crate) fn ready(&mut self) -> bool {
        match &mut self.load {
            #[cfg(not(target_arch = "wasm32"))]
            Some(Ok(load)) => load.ready(),
            #[cfg(target_arch = "wasm32")]
            Some(Ok(never)) => match *never {},
            Some(Err(_)) | None => true,
        }
    }

    /// Waits until the next module in file-name order has loaded or failed.
    pub(crate) fn wait(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(Ok(load)) = &mut self.load {
            load.wait();
        }
    }

    /// Drops the modules not installed yet, leaving it [`FolderPending::done`]; [`end_folder`]
    /// then keeps no report as the folder last loaded.
    pub(crate) fn cancel(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(Ok(load)) = &mut self.load {
            load.cancel();
        }
        self.canceled = true;
    }

    /// Whether it is a load of `folder` with the plug-in store `store`.
    pub(crate) fn loads(&self, folder: &str, store: &Option<std::path::PathBuf>) -> bool {
        self.folder == folder && self.store == *store
    }
}

impl Drop for FolderPending {
    /// A load dropped before it ended (its session closed) leaves no folder reported as loading, so
    /// the next session that applies the preference loads it.
    fn drop(&mut self) {
        if let Some(token) = self.record.filter(|_| self.load.is_some()) {
            folder_load_ended(&mut last_folder(), token, None);
        }
    }
}

/// Starts loading the plug-ins in `folder` on worker threads ([`registry::FolderLoad`]); `record`:
/// the load's number in [`FOLDER`], whose record [`end_folder`] replaces with the report.
fn start_folder(s: &Session, folder: &str, record: Option<u64>) -> FolderPending {
    start_folder_files(s, folder, None, record)
}

/// [`start_folder`] for the one file `only` of `folder` when it is given, without listing the
/// folder ([`registry::FolderLoad::list_file`]).
///
/// The Additional Plug-ins Folder, when a caller confined to automation roots chose it, loads only
/// the files inside it, whoever loads it and however `folder` names it: at startup, when the person
/// loads it again, and under roots that hold more than the folder. Under roots the saved folder is
/// looked up only inside them ([`crate::ConfinedFolder::roots_within`]).
#[cfg(not(target_arch = "wasm32"))]
fn start_folder_files(s: &Session, folder: &str, only: Option<&std::path::Path>, record: Option<u64>) -> FolderPending {
    let saved = s.prefs.plugins_folder_confined.as_ref();
    let roots = match crate::file_access::current() {
        None => saved.and_then(|c| c.roots_for(folder)),
        Some(here) => match here.check_resolved(folder, crate::file_access::Access::Read) {
            Ok(given) => saved.and_then(|c| c.roots_within(folder, &given, &here)).map(|chosen| chosen.intersect(&here)),
            // Roots that refuse the folder itself refuse it in their own words.
            Err(_) => return start_folder_files_here(s, folder, only, record),
        },
    };
    crate::file_access::confine(roots.as_ref(), || start_folder_files_here(s, folder, only, record))
}

/// [`start_folder_files`] in the scope in force on this thread.
#[cfg(not(target_arch = "wasm32"))]
fn start_folder_files_here(s: &Session, folder: &str, only: Option<&std::path::Path>, record: Option<u64>) -> FolderPending {
    let pending =
        |load| FolderPending { folder: folder.to_string(), store: s.plugin_dir.clone(), record, reload: false, load: Some(load), canceled: false };
    if let Err(e) = crate::file_access::check_read(folder) {
        return pending(Err(json!({"folder": folder, "error": mark_folder_denial(e)})));
    }
    // A file in it may be a link to one elsewhere. Each file is checked again on its worker
    // thread, in the scope in force here (the automation roots and the script gate), as the
    // folder itself was.
    let scope = crate::file_access::ScopeHandle::capture_now();
    let check_opened = opened_check(scope.clone());
    let opened = move |path: Option<&std::path::Path>| check_opened(path).map_err(mark_folder_denial);
    let allow = move |f: &std::path::Path| {
        scope
            .clone()
            .run(|| match f.to_str() {
                Some(f) => crate::file_access::check_read(f),
                // A lossy name would check another file than the one loaded, so such a file loads only
                // where no read is checked: without roots and outside a script's command.
                None if crate::file_access::current().is_some() => Err(format!("automation path rejected: {} isn't valid text", f.display())),
                None if crate::file_access::in_script_command() => Err(format!("Script file access denied: {} isn't valid text", f.display())),
                None => Ok(()),
            })
            .map_err(mark_folder_denial)
    };
    // The modules start loading once the loads queued before them are done.
    let listed = match only {
        Some(file) => registry::FolderLoad::list_file(file, allow, opened),
        None => registry::FolderLoad::list(std::path::Path::new(folder), allow, opened),
    };
    pending(listed.map_err(|e| json!({"folder": folder, "error": e.to_string()})))
}

/// The check, in `scope`, of a plug-in file opened for reading, given the real path the system
/// gives the open file ([`registry::OpenedCheck`]): a link put in place of a file after its path was
/// checked is checked where it leads ([`crate::file_access::check_read_opened`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn opened_check(
    scope: crate::file_access::ScopeHandle,
) -> impl Fn(Option<&std::path::Path>) -> std::result::Result<(), String> + Send + Sync + 'static {
    move |real: Option<&std::path::Path>| scope.clone().run(|| crate::file_access::check_read_opened(real))
}

#[cfg(target_arch = "wasm32")]
fn start_folder_files(s: &Session, folder: &str, _: Option<&std::path::Path>, record: Option<u64>) -> FolderPending {
    let load = Err(json!({"folder": folder, "error": "plug-in folders are not available on the web"}));
    FolderPending { folder: folder.to_string(), store: s.plugin_dir.clone(), record, reload: false, load: Some(load), canceled: false }
}

/// Installs what `load` has loaded so far, in file-name order up to the first module still
/// loading, without waiting: those that list permissions only when `s` has them granted
/// ([`Session::plugin_approved`], with the store's grants read once). Runs while
/// [`hold_plugin_changes`] and `turn` are held, so a `plugin.install` in another session or process
/// finishes writing the store first; when the store can't be locked, the folder still installs,
/// and the store isn't written.
pub(crate) fn install_folder(s: &mut Session, load: &mut FolderPending, turn: &StoreTurn) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(Ok(load)) = &mut load.load
        && !load.done()
    {
        for id in load.install_ready(s.plugin_folder_approver()) {
            s.attach_plugin_storage(turn, &id);
            // A `plugin.reload` of the plug-in store's own folder installed a stored file that
            // failed before.
            if let Some(p) = registry::get(&id)
                && let Some(source) = p.source()
            {
                crate::store::clear_stored_failure(std::path::Path::new(source));
            }
        }
        // A disabled plug-in's file matched by its id is saved in the same turn.
        if load.disabled_changed() && s.store_disabled_plugins_in(turn) {
            load.disabled_saved();
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (s, load, turn);
}

/// Ends `load` once [`FolderPending::done`], while [`hold_plugin_changes`] and `turn` are held, so
/// the grants of ids whose module lists no permissions are forgotten while no `plugin.install` can
/// record one for another module → its report; saves the disabled list when loading changed it.
pub(crate) fn end_folder(s: &mut Session, mut load: FolderPending, turn: &StoreTurn) -> Value {
    // Only native builds load modules, so only they save the disabled list.
    #[cfg(target_arch = "wasm32")]
    let _ = (&s, turn);
    let (mut report, retry) = match load.load.take() {
        #[cfg(not(target_arch = "wasm32"))]
        Some(Ok(modules)) => {
            let r = modules.finish();
            if r.disabled_changed {
                s.store_disabled_plugins_in(turn);
            }
            let failed = r.failed.iter().map(|(f, e)| json!({"file": f, "error": e})).collect::<Vec<_>>();
            (json!({"folder": load.folder, "loaded": r.loaded, "failed": failed, "leftOut": r.left_out}), r.no_thread)
        }
        #[cfg(target_arch = "wasm32")]
        Some(Ok(never)) => match never {},
        Some(Err(report)) => (report, false),
        None => (Value::Null, false),
    };
    if let Some(token) = load.record {
        // A canceled load leaves no folder reported, so the next session that applies the preference
        // loads it.
        let recorded = (!load.canceled).then(|| {
            let mut recorded = report.clone();
            sanitize_folder_failure(&mut recorded);
            if let Some(rows) = recorded.get_mut("failed").and_then(Value::as_array_mut) {
                sanitize_folder_failures(rows);
            }
            recorded
        });
        let mut last = last_folder();
        if !load.reload {
            folder_load_ended(&mut last, token, recorded.as_ref().map(|value| (value, retry)));
        } else if report.get("error").is_none() {
            // A `plugin.reload`'s report replaces the record unless the folder couldn't be loaded. What was set after a
            // load started later stays, and once a batch takes that back, this report is listed. Its plug-ins stay
            // when a batch is taken back, and so does its report: no setter can take it back.
            let record = recorded.map(|value| (load.folder.clone(), load.store.clone(), FolderReport::shared(value), token, retry));
            last.set_under((token, record), |(loads, _)| *loads > token);
        }
    }
    // A file retry sanitizes its rows before updating the shared report.
    if load.record.is_some() {
        unmark_folder_failure(&mut report);
        if let Some(rows) = report.get_mut("failed").and_then(Value::as_array_mut) {
            rows.iter_mut().for_each(unmark_folder_failure);
        }
    }
    report
}

/// A folder failure can be shown to another control session. Keep the denial without the
/// details of the automation or script scope that performed the load.
fn sanitize_folder_failures(rows: &mut [Value]) {
    for row in rows {
        sanitize_folder_failure(row);
    }
}

const FOLDER_DENIAL_MARK: &str = "\0craft-folder-access-denial:";

#[cfg(not(target_arch = "wasm32"))]
fn mark_folder_denial(reason: String) -> String {
    format!("{FOLDER_DENIAL_MARK}{reason}")
}

fn sanitize_folder_failure(row: &mut Value) {
    let Some(why) = row.get("error").and_then(Value::as_str).and_then(|why| why.strip_prefix(FOLDER_DENIAL_MARK)) else { return };
    row["error"] =
        if why.starts_with("Script file access denied:") { json!("Script file access denied.") } else { json!("Automation file access denied.") };
}

fn unmark_folder_failure(row: &mut Value) {
    if let Some(reason) = row.get("error").and_then(Value::as_str).and_then(|why| why.strip_prefix(FOLDER_DENIAL_MARK)) {
        row["error"] = json!(reason);
    }
}

/// Loads the plug-ins in `folder` and installs them, waiting for every module → the report, which is
/// kept as the folder last loaded unless that is the one of a load started after this one.
fn load_folder_now(s: &mut Session, folder: &str) -> Value {
    let token = FOLDER_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let mut load = start_folder(s, folder, Some(token));
    load.reload = true;
    #[cfg(test)]
    if let Some(between) = BEFORE_RELOAD_INSTALLS.take() {
        between();
    }
    s.finish_plugin_load(PluginLoad::Folder(load))
}

/// Tests: the next [`sync_prefs`] treats the folder last loaded as one in which a file found no
/// loader thread to load it.
#[cfg(test)]
pub(crate) fn folder_found_no_thread() {
    folder_records(&mut last_folder()).for_each(|record| record.4 = true);
}

fn reload(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.reload";
    let folder = match p.get("path") {
        Some(v) => v.as_str().map(str::trim).filter(|f| !f.is_empty()).ok_or_else(|| bad(C, "`path` must be a folder"))?.to_string(),
        None => s.prefs.plugins_folder.trim().to_string(),
    };
    if folder.is_empty() {
        return Err(bad(C, "no folder: pass `path` or set Preferences › Plug-ins & Scratch Disks › Additional Plug-ins Folder"));
    }
    // Loads started earlier install first, so this one's plug-ins replace theirs.
    s.finish_plugin_loads();
    let report = load_folder_now(s, &folder);
    if let Some(e) = report.get("error").and_then(Value::as_str) {
        return Err(EngineError::Other(e.to_string()));
    }
    Ok(report)
}

/// [`describe`] for an installed plug-in, with the bytes its cache holds (`cacheBytes`).
fn describe_installed(p: &Plugin) -> Value {
    let mut v = describe(p);
    v["cacheBytes"] = json!(registry::storage(p.id()).map_or(0, |st| st.cache_bytes()));
    v
}

/// The folder load `report` as a reply shows it: under automation read roots, a folder outside them
/// is `null` and a failed file outside them is named by its file name, in the errors too.
fn shown_report(mut report: Value) -> Value {
    let mut hidden: Vec<(String, String)> = vec![];
    if let Some(failed) = report.get_mut("failed").and_then(Value::as_array_mut) {
        for row in failed {
            let Some(file) = row.get("file").and_then(Value::as_str).map(str::to_string) else { continue };
            let shown = shown_file(&file);
            if shown != file {
                row["file"] = json!(shown);
                hidden.push((file, shown));
            }
        }
    }
    if let Some(folder) = report.get("folder").and_then(Value::as_str).map(str::to_string) {
        let shown = shown_file(&folder);
        if shown != folder {
            report["folder"] = Value::Null;
            hidden.push((folder, shown));
        }
    }
    // A failed file's path holds its folder's: the longer paths are put back first.
    hidden.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    let unnamed = |text: &str| hidden.iter().fold(text.to_string(), |t, (path, name)| t.replace(path.as_str(), name));
    if let Some(e) = report.get("error").and_then(Value::as_str).map(unnamed) {
        report["error"] = json!(e);
    }
    if let Some(failed) = report.get_mut("failed").and_then(Value::as_array_mut) {
        for row in failed {
            if let Some(e) = row.get("error").and_then(Value::as_str).map(unnamed) {
                row["error"] = json!(e);
            }
        }
    }
    report
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let folder = last_folder().get().1.as_ref().map(|(_, _, r, _, _)| shown_report(locked(r).value.clone()));
    let disabled: Vec<Value> = safe_mode::disabled().iter().map(shown_item).collect();
    let failed: Vec<Value> = failed_loads(s).iter().map(shown_failure).collect();
    Ok(json!({
        "plugins": registry::list().iter().map(|p| describe_installed(p)).collect::<Vec<_>>(),
        "folder": folder,
        "failed": failed,
        "safeMode": safe_mode::active(),
        "disabled": disabled,
    }))
}

/// Where a plug-in that didn't load was loaded from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LoadedFrom {
    /// The session's plug-in store.
    Store,
    /// The Additional Plug-ins Folder, or the folder `plugin.reload` loaded last.
    Folder,
}

impl LoadedFrom {
    fn name(self) -> &'static str {
        match self {
            LoadedFrom::Store => "store",
            LoadedFrom::Folder => "folder",
        }
    }
}

/// A plug-in file that didn't load in this process: the file, why, and where it was loaded from.
type FailedLoad = (String, String, LoadedFrom);

/// The plug-in files that didn't load in this process and that a retry may load: those of the
/// session's plug-in store ([`crate::store::failed_stored_plugins`]), then those of the folder last
/// loaded ([`FOLDER`]). A disabled plug-in (it is listed in `disabled`) and one that another install
/// or removal of its id replaced while it loaded are left out.
fn failed_loads(s: &Session) -> Vec<FailedLoad> {
    let mut failed: Vec<FailedLoad> = s
        .plugin_dir
        .as_deref()
        .map(crate::store::failed_stored_plugins)
        .unwrap_or_default()
        .into_iter()
        .map(|(path, why)| (path.display().to_string(), why, LoadedFrom::Store))
        .collect();
    let last = last_folder().get().1.clone();
    let rows = last.and_then(|(_, _, report, _, _)| locked(&report).value.get("failed").and_then(Value::as_array).cloned());
    for row in rows.iter().flatten() {
        let (Some(file), Some(why)) = (row.get("file").and_then(Value::as_str), row.get("error").and_then(Value::as_str)) else { continue };
        // A `plugin.reload` of the plug-in store's own folder lists its stored files once, as
        // stored files.
        let stored = failed.iter().any(|(f, _, from)| *from == LoadedFrom::Store && std::path::Path::new(f) == std::path::Path::new(file));
        if why != registry::DISABLED && why != registry::SUPERSEDED && !stored {
            failed.push((file.to_string(), why.to_string(), LoadedFrom::Folder));
        }
    }
    // A file turned off since it failed (`plugin.setEnabled`, listed in `disabled`) or skipped in this
    // launch, and a stored file whose plug-in id is, are left out.
    let off = safe_mode::disabled();
    let stems: std::collections::BTreeSet<String> =
        off.iter().filter_map(|i| i.id.clone()).chain(safe_mode::skipped_ids()).map(|id| crate::store::file_stem(&id)).collect();
    failed.retain(|(file, _, from)| {
        let item = safe_mode::Item::file(file.clone());
        let by_id =
            *from == LoadedFrom::Store && std::path::Path::new(file).file_stem().is_some_and(|s| stems.contains(s.to_string_lossy().as_ref()));
        !by_id && !safe_mode::skipped(&item) && !off.iter().any(|i| i.same(&item))
    });
    failed
}

/// How many plug-in files didn't load in this process and may load on a retry ([`failed_loads`]):
/// Object › Plug-ins › Plug-ins That Didn't Load… is enabled while there is one.
pub fn failed_load_count(s: &Session) -> usize {
    failed_loads(s).len()
}

/// A [`FailedLoad`] as a reply shows it: a file outside the automation read roots by its file name,
/// in its error too.
fn shown_failure((file, why, from): &FailedLoad) -> Value {
    json!({"file": shown_file(file), "error": shown_error(file, why), "from": from.name()})
}

/// The error `why` about the plug-in file `file` as a reply shows it: the file, and then its folder,
/// outside the automation read roots by their names, as [`shown_report`] shows a folder's errors.
fn shown_error(file: &str, why: &str) -> String {
    let folder = std::path::Path::new(file).parent().map(|f| f.display().to_string()).filter(|f| !f.is_empty());
    let why = why.replace(file, &shown_file(file));
    match folder {
        Some(folder) => why.replace(folder.as_str(), &shown_file(&folder)),
        None => why,
    }
}

/// `plugin.retry`: loads again the plug-in file `file` that didn't load (as `plugin.list`'s `failed`
/// names it), or every one of them without `file`, each as the load it failed in loads it: a stored
/// file as the plug-in store loads its files, and a folder file as `plugin.reload` loads the folder's
/// → `{retried: [{file, loaded, id?, error?}]}`.
fn retry(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.retry";
    let failed = failed_loads(s);
    let picked: Vec<FailedLoad> = match p.get("file") {
        None => failed,
        Some(v) => {
            let file =
                v.as_str().map(str::trim).filter(|f| !f.is_empty()).ok_or_else(|| bad(C, "`file` must be a file plugin.list's failed names"))?;
            // A file outside the automation read roots is named by its file name, when no other
            // failed file has it.
            let exact: Vec<&FailedLoad> = failed.iter().filter(|(f, _, _)| f == file).collect();
            let named: Vec<&FailedLoad> = failed.iter().filter(|(f, _, _)| shown_file(f) == file).collect();
            match (exact.as_slice(), named.as_slice()) {
                ([one], _) | ([], [one]) => vec![(*one).clone()],
                _ => return Err(bad(C, format!("{file} is not a plug-in that failed to load (see plugin.list's failed)"))),
            }
        }
    };
    safe_mode::check().map_err(err)?;
    // Loads started earlier install first, so a retry's module replaces theirs.
    s.finish_plugin_loads();
    let mut retried = Vec::with_capacity(picked.len());
    for (file, _, from) in &picked {
        let outcome = match from {
            LoadedFrom::Store => retry_stored(s, file),
            LoadedFrom::Folder => retry_folder_file(s, file),
        };
        let shown = shown_file(file);
        retried.push(match outcome {
            Ok(id) => json!({"file": shown, "loaded": true, "id": id}),
            Err(why) => json!({"file": shown, "loaded": false, "error": shown_error(file, &why)}),
        });
    }
    Ok(json!({ "retried": retried }))
}

/// Loads the stored plug-in `file` again → the id it installed with, or why it didn't.
fn retry_stored(s: &mut Session, file: &str) -> std::result::Result<String, String> {
    let path = std::path::Path::new(file);
    // Under automation read roots, a file outside them is not read again, as a folder file isn't:
    // its path is checked here, and the file is checked again once open, by its real path
    // ([`stored_file_check`], [`registry::opened_path`]).
    crate::file_access::check_read(file)?;
    // The reply gives the check's refusal of the open file as the check gave it; the store keeps
    // [`RETRY_READ_REFUSED`].
    let installed = s.retry_stored_plugin(path, stored_file_check())?;
    if let Some(why) = crate::store::stored_failure(path) {
        return Err(why);
    }
    match installed {
        Some(id) => {
            clear_folder_failure(path);
            Ok(id)
        }
        None if !path.is_file() => Err("the file is no longer in the plug-in store".into()),
        // Disabled, or replaced by another install of its id while it loaded.
        None => Err("it didn't install".into()),
    }
}

/// Why the plug-in store lists a stored file as failed when the read check of a `plugin.retry`
/// refused the file it opened ([`stored_file_check`]). It names no path and no read root.
#[cfg(not(target_arch = "wasm32"))]
const RETRY_READ_REFUSED: &str = "a retry's read check refused the file it opened";

/// [`opened_check`] in the scope in force now, as the check of a stored plug-in file that
/// `plugin.retry` loads on a worker thread ([`crate::store::StoredFileCheck`]), given the open file
/// and the path it was opened by ([`registry::check_opened`]). The store lists a refused file with
/// [`RETRY_READ_REFUSED`], and the reply gives the check's own reason.
#[cfg(not(target_arch = "wasm32"))]
fn stored_file_check() -> crate::store::StoredFileCheck {
    let opened = opened_check(crate::file_access::ScopeHandle::capture_now());
    Arc::new(move |f: &std::fs::File, path: &std::path::Path| {
        registry::check_opened(&opened, f, path).map_err(|why| (RETRY_READ_REFUSED.to_string(), why))
    })
}

/// The web build opens no stored plug-in files.
#[cfg(target_arch = "wasm32")]
fn stored_file_check() -> crate::store::StoredFileCheck {
    Arc::new(|_: &std::fs::File, _: &std::path::Path| Ok::<(), crate::store::StoredRefusal>(()))
}

/// Takes `path` out of the folder report's failed files: a stored module may also have failed in
/// a `plugin.reload` of the store's own folder. A report that a later one covers ([`SavedFolder`]) loses
/// it too.
pub(crate) fn clear_folder_failure(path: &Path) {
    let parent = path.parent();
    for (folder, _, report, _, _) in folder_records(&mut last_folder()) {
        if parent == Some(Path::new(folder)) {
            locked(report).retried(path, &[], &[]);
        }
    }
}

/// Loads the file `file` of the folder last loaded again, as `plugin.reload` loads each file, and
/// updates that folder's report: the file is listed as loaded or, with the new error, as failed →
/// the id it installed with, or why it didn't.
fn retry_folder_file(s: &mut Session, file: &str) -> std::result::Result<String, String> {
    let path = Path::new(file);
    let folder = path.parent().map(|f| f.display().to_string()).unwrap_or_default();
    let of_folder = |last: &str| Path::new(last) == Path::new(&folder);
    let before = last_folder().get().1.clone().filter(|(last, ..)| of_folder(last));
    let load = start_folder_files(s, &folder, Some(path), None);
    let report = s.finish_plugin_load(PluginLoad::Folder(load));
    #[cfg(test)]
    if let Some(between) = AFTER_FILE_RETRIED.take() {
        between();
    }
    let loaded: Vec<Value> = report.get("loaded").and_then(Value::as_array).cloned().unwrap_or_default();
    let failed: Vec<Value> = report.get("failed").and_then(Value::as_array).cloned().unwrap_or_default();
    // A retry that couldn't load the file (its folder can't be read) reports only an error and
    // leaves its row as it is.
    if report.get("failed").is_some() {
        // The folder's report can be another one by now, and earlier ones can be in force again
        // ([`SavedFolder`]). One of another load keeps the failure that load found, unless the file is
        // installed now.
        let same_load = |token: &u64| before.as_ref().is_some_and(|(_, _, _, t, _)| t == token);
        let listed = |(last, _, _, t, _): &&mut FolderRecord| of_folder(last) && (!loaded.is_empty() || same_load(t));
        let mut last = last_folder();
        for (_, _, listing, _, _) in folder_records(&mut last).filter(listed).map(|record| &*record).chain(before.iter()) {
            locked(listing).retried(path, &loaded, &failed);
        }
    }
    if let Some(id) = loaded.first().and_then(Value::as_str) {
        return Ok(id.to_string());
    }
    let why = failed.first().and_then(|row| row.get("error")).and_then(Value::as_str).or_else(|| report.get("error").and_then(Value::as_str));
    let reason = why.unwrap_or("it didn't install");
    Err(reason.strip_prefix(FOLDER_DENIAL_MARK).unwrap_or(reason).to_string())
}

/// `plugin.safeMode`: whether Safe Mode is on and why, the plug-ins disabled for the next launch,
/// and the plug-ins the last launch was loading when it stopped while the user hasn't chosen yet.
fn safe_mode_state(_: &mut Session, _: &Value) -> Result<Value> {
    let pending: Vec<Value> = safe_mode::previous().iter().map(shown_item).collect();
    Ok(json!({
        "active": safe_mode::active(),
        "source": safe_mode::source().map(safe_mode::Source::name),
        "disabled": safe_mode::disabled().iter().map(shown_item).collect::<Vec<_>>(),
        "pendingItem": pending.first(),
        "pendingItems": pending,
    }))
}

/// The file of a plug-in `plugin.safeMode` lists as `file`, or `plugin.list` as `source` or in `failed`: one they name
/// by its file name (outside the automation read roots) is found by that name, when no other listed
/// file has it.
fn listed_file(s: &Session, file: String) -> String {
    let mut listed: Vec<String> = safe_mode::disabled()
        .into_iter()
        .chain(safe_mode::previous())
        .filter_map(|i| i.file)
        .chain(registry::list().iter().filter_map(|p| p.source().map(str::to_string)))
        .chain(failed_loads(s).into_iter().map(|(f, _, _)| f))
        .collect();
    listed.sort();
    listed.dedup();
    if listed.contains(&file) {
        return file;
    }
    let mut named = listed.into_iter().filter(|f| shown_file(f) == file);
    match (named.next(), named.next()) {
        (Some(f), None) => f,
        _ => file,
    }
}

/// `plugin.setEnabled`: turns a plug-in on or off for the next launch, by `id` or by `file` (a
/// plug-in that stopped a launch while loading may be known by its file alone). It neither loads
/// nor unloads anything now, and uninstalls nothing.
fn set_enabled(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "plugin.setEnabled";
    let Some(enabled) = p.get("enabled").and_then(Value::as_bool) else {
        let key = "enabled";
        return Err(bad(C, format!("`{key}` must be true or false")));
    };
    let text = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(v.trim().to_string()).filter(|v| !v.is_empty())),
        Some(_) => Err(bad(C, format!("`{key}` must be a string"))),
    };
    // Turning on by id also matches the plug-in's stored file, which names it when it stopped a
    // launch while loading.
    let (item, stored) = match (text("id")?, text("file")?) {
        (Some(id), _) => {
            let stored = if enabled { s.stored_plugin_file(&id).map(safe_mode::Item::file) } else { None };
            (registry::get(&id).map(|p| safe_mode::Item::of(&p)).unwrap_or(safe_mode::Item { id: Some(id), ..Default::default() }), stored)
        }
        (None, Some(file)) => (safe_mode::Item::file(listed_file(s, file)), None),
        (None, None) => return Err(bad(C, "give `id` or `file` (see plugin.safeMode)")),
    };
    let items: Vec<&safe_mode::Item> = std::iter::once(&item).chain(stored.as_ref()).collect();
    // The list is changed and saved in one turn on the plug-in store, so that an install in another
    // process doesn't change the store in between.
    let turn = s.plugin_store_turn().ok();
    if enabled && !safe_mode::disabled().iter().any(|i| items.iter().any(|item| i.same(item))) {
        return Err(bad(C, "that plug-in isn't disabled (see plugin.safeMode)"));
    }
    let mut changed = false;
    for item in &items {
        changed |= safe_mode::set_enabled(item, enabled);
    }
    // Without a plug-in folder (a session confined to automation roots), or when the list there
    // can't take the change, the change stays in this process and goes with the next change that saves.
    // A list that already had the choice is saved again too, since an earlier save may have failed.
    // The saved list includes other windows' changes. A request is saved when the write succeeds
    // and the written list has no matching entries for an enable or matches every item for a disable.
    let saved = turn.as_ref().and_then(|turn| s.write_disabled_plugins_in(turn)).is_some_and(|merged| {
        let disabled = safe_mode::parse_disabled_file(&merged.bytes);
        let listed = |item: &&safe_mode::Item| disabled.iter().any(|i| i.same(item));
        if enabled { !items.iter().any(listed) } else { items.iter().all(listed) }
    });
    Ok(json!({"changed": changed, "saved": saved, "disabled": safe_mode::disabled().iter().map(shown_item).collect::<Vec<_>>()}))
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    let plugin = plugin_by_id("plugin.info", p)?;
    let mut v = describe_installed(&plugin);
    v["manifest"] = serde_json::to_value(plugin.manifest()).unwrap_or(Value::Null);
    v["defaults"] = Value::Object(plugin.manifest().defaults());
    v["lastError"] = json!(effect::last_error(plugin.id()));
    if !plugin.manifest().events.is_empty() {
        let (off, last) = s.plugin_event_status(&plugin);
        v["eventsOff"] = json!(off);
        v["lastEventError"] = json!(last);
    }
    Ok(v)
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let id = str_param(p, "id").ok_or_else(|| bad("plugin.remove", "missing `id`"))?;
    // An install in another session or process finishes its store writes first. When the store
    // can't be locked, nothing is removed.
    let _held = hold_plugin_changes();
    let turn = s
        .plugin_store_turn()
        .map_err(|e| EngineError::Other(format!("plugin.remove: {}: {e}: nothing was removed", crate::store::STORE_NOT_LOCKED)))?;
    let installed = registry::get(id).is_some();
    // Settings and cache the store keeps for an id that isn't installed are deleted too.
    let stored = !installed && vectorcraft_plugins::manifest::valid_id(id) && s.has_plugin_storage(id);
    // A module stored for an id that isn't installed (one no grant covers is skipped at startup)
    // counts as removed once its file is gone.
    let module = !installed && vectorcraft_plugins::manifest::valid_id(id) && s.holds_stored_plugin(id);
    // An installed plug-in's stored module is deleted with its grant too, so that one that can't be
    // deleted leaves the plug-in installed. Without a plug-in folder it has none.
    let unstore = module || (installed && s.plugin_dir.is_some());
    // The grant the store keeps for an installed plug-in, which may differ from the one the session
    // holds (an update whose module couldn't be stored): written back when its module can't be
    // deleted, so that the stored module still loads at the next launch.
    let kept_grant = if installed { s.stored_plugin_grant(id) } else { None };
    let module_left = std::cell::Cell::new(false);
    let cant_delete = || format!("plugin.remove: can't delete {}", s.stored_plugin_file(id).unwrap_or_default());
    // Installed again, it asks again. A grant that can't be removed may still approve the module, and
    // so may a grants file that can't be opened or read, or a signed copy of the file put back when
    // the generation couldn't be raised (the key store can't be reached, and the error then says
    // so). Without a plug-in folder nothing keeps a grant. The stored module is deleted next, while
    // its settings and cache can still be moved back.
    let key_store = std::cell::RefCell::new(None);
    let forget = || {
        if s.plugin_dir.is_some()
            && let Err(e) = s.store_grant_in(&turn, id, None)
        {
            if let crate::store::GrantNotStored::KeyStore(why) = e {
                key_store.replace(Some(why));
            }
            return false;
        }
        let deleted = !unstore || s.unstore_plugin(&turn, id);
        if !deleted
            && let Some(grant) = kept_grant.clone()
            && s.store_grant_in(&turn, id, Some(grant)).is_err()
        {
            log::warn!("plugin.remove: can't keep the grant of {id}, whose module stays: it asks again at the next launch");
        }
        module_left.set(!deleted);
        deleted
    };
    // Its settings and cache are moved aside, its grant removed and its stored module deleted before
    // anything else is deleted: when one of them can't be done, the settings and cache are moved back,
    // the plug-in stays installed, as it was, and a second `plugin.remove` tries again. An invalid id
    // names no grant and no module.
    let failed = if installed || stored {
        s.remove_plugin_storage(&turn, id, forget).err().map(|e| e.to_string())
    } else if vectorcraft_plugins::manifest::valid_id(id) {
        (!forget()).then(|| crate::store::GRANT_NOT_REMOVED.to_string())
    } else {
        None
    };
    let failed = failed.map(|e| if module_left.get() && e == crate::store::GRANT_NOT_REMOVED { cant_delete() } else { e });
    let failed = failed.map(|e| match key_store.take() {
        Some(why) => format!("{e}: {why}. {}", crate::store::START_KEY_STORE),
        None => e,
    });
    if let Some(e) = failed {
        if installed {
            s.attach_plugin_storage(&turn, id);
        }
        return Err(EngineError::Other(e));
    }
    registry::revoke(id);
    if !s.unstore_plugin(&turn, id) && module {
        return Err(EngineError::Other(cant_delete()));
    }
    if !stored && !module && (!installed || !registry::remove(id)) {
        return Err(err(vectorcraft_plugins::Error::NotFound(id.into())));
    }
    s.plugins_changed_for_events();
    s.panel_states.remove(id);
    end_plugin_tool(s, id)?;
    Ok(json!({"removed": id}))
}

/// Ends what the tool of plug-in `id` was doing when it is the active tool, or the one behind a
/// selection tool that Cmd lends, after the plug-in was removed or installed again. Its gesture keeps
/// nothing, and the Selection tool is chosen when the plug-in adds no tool now.
fn end_plugin_tool(s: &mut Session, id: &str) -> Result<()> {
    let tool = s.lender.as_deref().map_or_else(|| s.tool_id(), |lender| lender.id());
    if vectorcraft_tools::plugin_tool::plugin_id(tool) != Some(id) {
        return Ok(());
    }
    if vectorcraft_tools::tool_info(tool).is_none() {
        s.switch_tool("selection", s.last_view)?;
    } else if s.plugin_tool_gesture() {
        s.drop_plugin_tool_gesture();
    }
    Ok(())
}

/// `plugin.clearCache`: empties the cache of plug-in `id`, else of every installed plug-in →
/// `{cleared: [id], bytesFreed}`. Settings stay.
fn clear_cache(_: &mut Session, p: &Value) -> Result<Value> {
    let plugins = match p.get("id").filter(|v| !v.is_null()) {
        Some(_) => vec![plugin_by_id("plugin.clearCache", p)?],
        None => registry::list(),
    };
    let (mut cleared, mut freed) = (Vec::new(), 0_u64);
    for plugin in plugins {
        if let Some(st) = registry::storage(plugin.id()) {
            freed += st.clear_cache().map_err(|e| EngineError::Other(e.to_string()))?;
        }
        cleared.push(plugin.id().to_string());
    }
    Ok(json!({"cleared": cleared, "bytesFreed": freed}))
}

/// The static contract this host accepts, independent of installed modules or grants.
fn capabilities(_: &mut Session, params: &Value) -> Result<Value> {
    const C: &str = "plugin.capabilities";
    if !params.is_null() && !params.as_object().is_some_and(Map::is_empty) {
        return Err(bad(C, "expected no parameters"));
    }
    use vectorcraft_plugins::{ABI_VERSION, Event, host, permissions};
    let imports: Vec<_> = host::IMPORTS
        .iter()
        .map(|entry| json!({"name": entry.name, "signature": entry.signature, "permission": entry.permission.name(), "minApi": entry.api}))
        .collect();
    Ok(json!({
        "apiLevels": {"min": 1, "max": permissions::API_LEVEL},
        "wasmAbiVersion": ABI_VERSION,
        "kinds": Kind::ALL.map(Kind::name),
        "permissions": permissions::ALL.map(permissions::Permission::name),
        "events": {"minApi": vectorcraft_plugins::events::EVENTS_API, "names": Event::ALL.map(Event::name)},
        "wasmHostImports": {"minApi": permissions::PROGRESS_API, "module": host::MODULE, "functions": imports},
    }))
}

/// This module's commands: `plugin.capabilities`, `plugin.list`, `.info`, `.run`, `.panel.event`, `.install`, `.inspect`,
/// `.remove`, `.reload`, `.retry`, `.clearCache`, `.safeMode` and `.setEnabled`.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "plugin.capabilities",
            "Plug-in Host Capabilities",
            [],
            None,
            "{} → {apiLevels: {min, max}, wasmAbiVersion, kinds, permissions, events: {minApi, names}, wasmHostImports: {minApi, module, functions: [{name, signature, permission, minApi}]}} (a function's minApi: the lowest API level whose modules may import it). Reports the host contract before installation, even with no open document. Permissions and imports remain subject to the module's kind, manifest and grants",
            always,
            capabilities
        ),
        cmd!(
            query "plugin.list",
            "List Plug-ins",
            [],
            None,
            "{} → {plugins: [{id, name, version, kind: \"filter\"|\"effect\"|\"exporter\"|\"importer\"|\"generator\"|\"panel\"|\"tool\" (a generator draws art from its parameters, see plugin.generate; a panel has a panel of its own, see plugin.panelEvent; a tool adds a tool for the canvas), author, description, params (doc), paramsSchema, effect? (the effect id of a live effect: plugin.<id>), format? and extensions? (an exporter's or importer's format id, plugin.<id>, for document.export or document.open's importer, and its file extensions), place?: true (an importer whose files file.place also reads, see file.place's importer), readsParts?: true (an importer at API level 10 that reads ranges of its file instead of being handed all of it, see docs/plugins.md), outputKinds?: [\"type\"|\"image\"|\"layer\"|\"artboard\"] (what an importer at API level 4 returns besides paths, see docs/plugins.md), tool?, toolGroup?, icon?, ownIcon? and cursor? (a tool's id, plugin.<id>, for tool.select and tool.setOption, the first tool of the toolbar group it joins, its toolbar icon, whether the plug-in draws that icon itself, icon then being the tool's id, and its pointer over the canvas), budget?: \"heavy\" (a filter or an exporter that may compute for longer, see plugin.install's allowHeavy), inputs?: [\"type\"|\"image\"|\"symbolInstance\"] (the objects besides paths a filter reads, see plugin.run), writes?: [\"type\"|\"image\"|\"symbolInstance\"] (the kinds among inputs a filter may change, see plugin.run), deleteInputs?: [\"type\"|\"image\"|\"symbolInstance\"] (typed input kinds a filter may explicitly delete), context?: [\"settings\"|\"artboards\"|\"layers\"|\"swatches\"] (the parts of the active document a filter's runs and its or a live effect's commands are given in _context.document, with or without a selection, see docs/plugins.md), size, source, permissions: [name] (what it may do: the ones its manifest lists, else the ones its kind implies; progress: it may report its progress, see Cancel and write log lines; settings: it may keep settings of its own; cache: it may keep a cache of its own; commands: a filter may run the commands its commandAllowlist names, see docs/plugins.md; events: it reacts to the events it names, see events; files.read: a run a person starts in its dialog may read the files they chose there), commandAllowlist?: [command id] (the commands a filter with the commands permission may run while it runs, with vc_call), hash (the module's SHA-256), api (the plug-in API level it was built for, 1 to 10), runtime?: \"js\" and script?: its .js file name (a JavaScript filter, see docs/plugins.md), paintOutput?: true (a live effect whose pieces have paints of their own, see docs/plugins.md), appearanceOutput?: true (a live effect whose pieces, fills and strokes may also have opacity, a blending mode and effects), events?: [\"selection.changed\"|\"document.opened\"|\"document.saved\"|\"layer.changed\"|\"document.changed\"|\"document.activated\"|\"document.closed\"] (the events its vc_event handler is given after each change of that kind, see docs/plugins.md), cacheBytes (the bytes its cache holds; see plugin.clearCache), commands?: [{id, command (its command id, plugin.<id>.<command id>, which runs it), label, params (doc), paramsSchema, menu?: {path?: [menu label], after?: item label (escaped), placed?: false (it stays in its plug-in's submenu: its label reads like a built-in item or submenu of that menu or another plug-in command placed there), context?: [{menu: \"canvas\"|\"layers\", when?: \"selection\"|\"oneObject\"|\"typeObject\"|\"layerRow\"}] (the context menus that also list it)} (the menu its manifest places it in, see docs/plugins.md)}] (the menu commands a filter or live effect adds)}], folder: the Additional Plug-ins Folder load report {folder, loaded, failed: [{file, error}], leftOut} | null (under automation read roots, a folder outside them is null, and a failed file and a plug-in's source outside them are named by their file name), failed: [{file, error, from: \"store\"|\"folder\"}] (the plug-in files that didn't load in this process and that plugin.retry loads again: those of the plug-in store that didn't install, until they install or the store is loaded again, then those of the folder report's failed, without the disabled ones and ones skipped because another install or removal of their id came first), safeMode: bool (no plug-in loads or runs, see plugin.safeMode), disabled: [{id, file, name, label}] (turned off for the next launch, see plugin.setEnabled)}",
            always,
            list
        ),
        cmd!(
            query "plugin.info",
            "Plug-in Info",
            [],
            None,
            "{id} → plugin.list's entry plus {manifest, defaults, lastError (a live effect's last failure, null; for a live effect with paintOutput, its name and the refused field, such as objects[1].strokes[0].width), eventsOff? (with events: true once 3 handlers in a row failed, until the app starts again or a module is installed with its id again, the same module included), lastEventError? (with events: its handler's last failure, null)}",
            always,
            info
        ),
        cmd!(
            "plugin.run",
            "Run Plug-in",
            [],
            None,
            "{id, params?: {…} (the plug-in's parameters; or give them as top-level keys; missing ones take their defaults, see plugin.info; one of type file takes only []: a person chooses its files in the plug-in's dialog, so a run started here reads none), ids?: [object id] (left out: the command or manifest inputScope, which defaults to selection; activeLayer and document can include unselected objects), useSelection?: bool (true limits a run with params and without ids to the current selection), …the plug-in's parameters as top-level keys} run an object filter on paths and compound paths in the resolved scope (inside selected groups and layers too; hidden or locked objects, and guide and clipping paths, compound paths that clip a clip group and paths inside a group that clips one are left out; artwork on locked artboards is also excluded, except that selection runs, including explicit IDs, can include newly drawn artwork while it remains selected): it may change, delete or add objects, as one undo step (an output that changes no object and no kept data records none and leaves the document unmodified); the result is selected, except the objects it locked or made guides. A filter whose manifest lists inputs (type, image, symbolInstance; it lists doc.read in permissions, so plugin.install needs grant) is also given the in-scope objects of those kinds to read, in paint order from the bottom, with at most 16 MiB of pixels and 16 MiB of type runs per run (an object that doesn't fit what the objects before it left comes with pixelsOmitted or truncated; an image that reaches the decoder counts toward the pixels even when decoding fails); every object counts toward the input's half of the plug-in's memory cap, ids, bounds, transforms and names included, and an object whose fields besides its pixels and runs don't fit fails the run with a memory-budget error naming it and its size (a path or compound path fails it with a memory-budget error for the resolved selection, layer, or document), and more than 100,000 of these objects fail it with an object-budget error: its output returns each as {id} or exactly as given (an image may leave out opacity), or the run is refused and nothing changes. A filter at api 3 whose manifest lists some of those kinds in writes (with doc.write) may return an object of such a kind with only the fields it changes: name and transform (6 numbers within ±4,000,000 that don't flatten it), type's text.runs ({text, style, inline?} with the native character attributes; inline graphics stay as they were; at most 4,096 runs, 4,096 paragraphs and 256 KiB of text; every number of every run's style in the range charStyle.new takes, fills and strokes with only the keys their type reads, and a style of its own needs a font family) and text.paragraphs (one style per paragraph, also when given as they were next to changed runs, each number in the range paraStyle.new takes, a custom Kinsoku set only one of the document's by name), an image's opacity (0 to 1), an instance's symbolId (a symbol in the document); any other field changed, or a value out of range, refuses the run naming the object and the field, and nothing changes. An API-9 filter with doc.write may explicitly delete a typed input whose kind appears in its deleteInputs manifest list by returning {id, delete: true} with no other fields. Leaving out a typed input still refuses the output. A filter using selection gets no objects if the selection is empty. Generators add objects to the current layer. A filter with a commandAllowlist runs the commands it names while it runs (vc_call, see docs/plugins.md): its calls and its output are one undo step, and a run that fails or makes a call that fails changes nothing → {plugin, ids, notice?, pluginName?} (notice: the text the output reports in its notice key once applied, escaped and cut at 200 characters; pluginName: the plug-in's name, with it)",
            has_doc,
            run
        ),
        cmd!(
            query "plugin.panelEvent",
            "Plug-in Panel Event",
            [],
            None,
            "{id: a panel plug-in (kind \"panel\"), event: {type: \"open\"|\"click\"|\"change\"|\"file\"|\"selection\"|\"document\"|\"theme\" (theme takes a boolean dark; automatic events only to a panel whose manifest asks for it in `panelEvents`, and its answer runs no commands), target?: the field's id (click, change, file), value?: its new value (change), name?: the picked file's name, without its folder, and dataBase64?: its bytes, at most 4 MiB (file)}, values?: {field id: value} (the panel's fields as they are), artboard?: index (the active artboard; the app passes it, and the answer's command.batch gets it as its artboard)} run the panel's answer to the event: it is given the event, what it kept at its last event and the values, with the permission doc.read the selected paths and compound paths, and with state the data it keeps with the document, and returns what its panel shows, what it keeps and commands to run, which run as one command.batch (one undo step; one that fails rolls them all back, and the panel then keeps what it kept) with fileAccess false, so neither the answer nor a replay of its journal entry reads or writes a file. A panel runs only the commands its manifest's commandAllowlist names, each a command a plug-in may call, with params that name no file and no plug-in: one other refuses them all. A panel event runs on its own, not as a step of a command.batch or an action, and an answer with commands is refused while a filter's run holds the documents. Numeric panel items may request widget: slider at API level 6, with finite increasing min and max; the host validates these controls before it accepts commands or state. A slider sends a change only when its edit commits → {plugin, panel: what it shows, results: the batch's results}",
            always,
            panel_event
        ),
        cmd!(
            query "plugin.install",
            "Install Plug-in",
            [],
            None,
            "{path: a .wasm file or a JavaScript plug-in's .vcplugin manifest (read with the .js file its script names) or a .zip archive holding one (desktop with pluginZipArchives enabled, at most 64 MiB and 4096 entries. The entry and archiveHash options require a .zip path and are refused with dataBase64) | dataBase64: the module or a JavaScript plug-in as one JSON object (its manifest, with the script's text in source), entry?: the .wasm or .vcplugin entry name in the .zip archive (required when it contains several plug-ins. A .vcplugin entry's script is read from the same folder in the archive), archiveHash?: the lowercase hexadecimal SHA-256 of the .zip archive path names (an archive with other bytes is refused), replace?: bool (true once the user agreed: a module with other bytes than the plug-in installed with its id, or with none installed, one whose id has settings or a cache in the plug-in store, installs only with it, takes that plug-in's place and gets its settings and cache; false: one whose id is installed is refused; left out, the same module installs again), name?: file name (with dataBase64), allowHeavy?: bool (a filter or an exporter whose manifest asks for a heavy budget, budget \"heavy\" in plugin.inspect, installs only with it), grant?: [permission] (a plug-in whose manifest lists permissions, needsApproval in plugin.inspect, installs only when grant holds every one of them; the grant is recorded with the module's hash and covers only that module, so a module with other bytes needs a new grant even when it lists the same permissions; installing a module that lists no permissions forgets the grant held for its id; a refused install keeps the grant, a failed write of the module to the plug-in store leaves the grant in the store, and a stored module that is disabled or not read in Safe Mode keeps the grant for its id; with a plug-in store attached, only the grants kept there count, and a grants.json without VectorCraft's MAC for that folder grants nothing; when the system key store can't be reached, the grant lasts for this session only; a request's allowHeavy and grant are refused unless the session was started with vectorcraft-cli --allow-plugin-grants: in the desktop app a person approves the install, see ui.installPlugin, and a module whose hash is already recorded, by a person's approval or by a grant accepted under that flag, needs no grant), hash?: string (the module's SHA-256 as plugin.inspect gave it: a module with other bytes is refused)} validate and install a plug-in for this session (with a plug-in store, the install waits while another window or process changes the store and writes the module and its grant before that window or process changes it again; when the store's disabled.lock can't be locked, nothing is installed) (a module whose commandAllowlist names a command no plug-in may call, such as one that reads or writes files, is refused) → its plugin.list entry, plus unknownCommands?: [id] (commandAllowlist ids no command has; a call of one fails)",
            always,
            install
        ),
        cmd!(
            query "plugin.inspect",
            "Inspect Plug-in",
            [],
            None,
            "{path: a .wasm file or a .vcplugin manifest or a .zip archive holding one (desktop with pluginZipArchives enabled) | dataBase64: the module or a JavaScript plug-in's JSON, name?: the file name shown as its source (with dataBase64), entry?: the plug-in entry in the .zip archive (as plugin.install), archiveHash?: the lowercase hexadecimal SHA-256 of the .zip archive path names (as plugin.install)} validate a plug-in without installing it, running none of its code → the plugin.list entry it would have, plus needsApproval: bool (true when it lists permissions no person has granted this very module, its bytes included: it then needs a person's approval, see plugin.install) and needsReplace: bool (true when it would take the place of another module with its id: plugin.install then needs replace: true), unknownCommands?: [id] (commandAllowlist ids no command has), refusedCommands?: [id] (commandAllowlist ids no plug-in may call: plugin.install refuses the module) and translations?: {language: {name?, params?, groups?, commands?}} (the manifest's translations as declared, when it gives any)",
            always,
            inspect
        ),
        cmd!(
            query "plugin.remove",
            "Remove Plug-in",
            [],
            None,
            "{id} uninstall a plug-in (its live effects then leave the geometry as it is) and delete the settings and cache it kept (when their folder can't be moved aside, or its grant can't be removed from the plug-in store, or its stored module can't be deleted, the command fails and the plug-in stays installed, as it does when the system key store can't be reached to make sure no earlier copy of grants.json grants it again (the error then says why the key store can't be used and what to do); when the settings can't be moved back either, the error names the folder they stay in, and the next load, install or removal of the plug-in moves them back); for an id that isn't installed, deletes the settings and cache the plug-in store still keeps for it and the module stored for it that didn't load, and reports it removed, or fails for the same reasons; it waits while another window or process changes the plug-in store, and when the store's disabled.lock can't be locked, the command fails and nothing is removed → {removed}",
            always,
            remove
        ),
        cmd!(
            query "plugin.clearCache",
            "Clear Plug-in Cache",
            [],
            None,
            "{id?} delete every entry in the cache of plug-in id (default: of every installed plug-in); its settings stay → {cleared: [id], bytesFreed}",
            always,
            clear_cache
        ),
        cmd!(
            query "plugin.reload",
            "Reload Plug-ins",
            ["Object", "Plug-ins"],
            None,
            "{path?: a folder (default: the Additional Plug-ins Folder preference)} install every *.wasm and *.vcplugin in it, the first 1,000 by file name (desktop; a bad module, one that isn't a regular file, and one disabled with plugin.setEnabled, is reported and skipped, and so are a heavy filter or exporter and a plug-in that lists permissions the user hasn't granted this very module, its bytes included; an error in Safe Mode) → {folder, loaded: [id], failed: [{file, error}], leftOut: the count of *.wasm and *.vcplugin files past the first 1,000, not tried}",
            always,
            reload
        ),
        cmd!(
            query "plugin.retry",
            "Retry Plug-in",
            [],
            None,
            "{file?: a file plugin.list's failed names (under automation read roots, a file outside them by the file name shown, when no other failed file has it)} load again the plug-in file that didn't load, or every file plugin.list's failed names when file is left out (desktop; a stored file loads as the plug-in store loads its files, and a folder file as plugin.reload loads the folder's, with the same checks; under automation read roots, a file outside them, by its path or by its real path once open, is not read and reports why, and plugin.list lists a stored file refused once open with a reason that names no path; a folder file's row in plugin.list's folder report changes to loaded or to its new error; an error in Safe Mode, or when file isn't one that failed) → {retried: [{file, loaded: bool, id? (the plug-in it installed), error? (why it didn't load again)}]}",
            always,
            retry
        ),
        cmd!(
            query "plugin.safeMode",
            "Safe Mode",
            [],
            None,
            "{} → {active: bool (no plug-in loads or runs: plugin.install, .run, .reload and exporters fail, live effects draw their object's geometry unchanged and the objects keep their effects), source: \"flag\" (started with --safe-mode) | \"startup\" (the user chose Safe Mode, or hasn't chosen yet, after a launch that stopped while a plug-in was loading) | null, disabled: [{id, file, name, label}] (turned off for the next launch; id is null for one known only by its file; under automation read roots, a file outside them is named by its file name here and in pendingItem, and plugin.setEnabled takes that name), pendingItem: {id, file, name, label} | null (the first of pendingItems), pendingItems: [{id, file, name, label}] (the plug-ins the last launch was loading when it stopped, oldest first, until the user chooses; any of them, or none, may be what stopped it)}. Safe Mode is chosen at launch, never by a command",
            always,
            safe_mode_state
        ),
        cmd!(
            query "plugin.setEnabled",
            "Enable on Re-launch",
            [],
            None,
            "{id | file: a plug-in as plugin.safeMode's disabled lists it or as plugin.list's source or failed names it (under automation read roots, a file outside them by the file name shown, when no other listed file has it), enabled: bool} turn a plug-in on or off for the next launch (Help › Safe Mode's Enable on Re-launch); nothing loads, unloads or is uninstalled now. Turning on by id also turns on the file the plug-in is stored in. Turning on one that isn't disabled is an error. plugin.install of a disabled plug-in turns it on → {changed, saved: false when the change isn't in the plug-in folder for the next launch (a session without one, or the list there can't be read or written or is full; it is saved with the next change that saves), disabled}",
            always,
            set_enabled
        ),
    ]
}

#[cfg(test)]
mod texture_budget_tests {
    use super::*;
    use craft_geom::{Anchor, PathData, Point, SubPath};
    use vectorcraft_render::effects::pixel::LoadedTexture;

    fn object(width: u32, height: u32, color: [u8; 4]) -> objects::OutObject {
        let rgba = color.repeat((width * height) as usize);
        let texture = LoadedTexture::from_rgba(width, height, &rgba).unwrap().to_stored().unwrap();
        let path = PathData::new(vec![SubPath::new(
            [(0., 0.), (10., 0.), (10., 10.), (0., 10.)].into_iter().map(|(x, y)| Anchor::corner(Point::new(x, y))).collect(),
            true,
        )]);
        let mut object = objects::OutObject::default();
        object.path = Some(path);
        object.effects =
            Some(vec![Effect { id: "texture.texturizer".into(), params: json!({"texture": "loaded", "textureImage": texture}), visible: true }]);
        object
    }

    fn apply(objects: Vec<objects::OutObject>, budget: &TextureBudget) -> Result<Vec<NodeId>> {
        let mut doc = Document::new(20., 20.);
        let parent = doc.layers.first().map(|l| l.id);
        let art = MappedArt::default();
        let admit = |d: &Document, fx: &[Effect], n: &Node| admit_effects("plugin.run", &art, d, fx, n, budget);
        objects::apply_output(&mut doc, &[], objects, parent, &admit).map_err(|e| budget.admission_error(e, err))
    }

    #[test]
    fn texture_admission_limits_the_combined_objects_not_each_decode() {
        let a = object(11, 17, [187, 187, 187, 255]);
        let b = object(19, 13, [93, 93, 93, 255]);
        let limit = 250;
        let budget = TextureBudget::with_pixels(limit);
        let error = apply(vec![a.clone(), b.clone()], &budget).unwrap_err();
        assert!(error.to_string().contains("texture decoding limit of 250 pixels"), "{error}");
        assert_eq!(budget.pixels.get(), limit - 11 * 17);
        assert_eq!(apply(vec![a], &TextureBudget::with_pixels(limit)).unwrap().len(), 1);
        assert_eq!(apply(vec![b], &TextureBudget::with_pixels(limit)).unwrap().len(), 1);
    }

    #[test]
    fn texture_admission_distinguishes_cancelled_and_invalid_output() {
        let mut object = object(5, 7, [43, 43, 43, 255]);
        object.effects.as_mut().unwrap()[0].params["textureImage"] = json!("bad");
        let error = apply(vec![object.clone()], &TextureBudget::new()).unwrap_err();
        assert!(error.to_string().contains("must be a texture"), "{error}");
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        let result = vectorcraft_doc::cancel::scope(&token, None, || apply(vec![object], &TextureBudget::new()));
        assert!(matches!(result, Err(EngineError::Cancelled)));
    }
}
