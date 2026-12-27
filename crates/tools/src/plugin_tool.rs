//! The tools plug-ins add ([`vectorcraft_plugins::tool`]). One host tool, [`PluginTool`], stands for
//! each installed plug-in of kind `tool`: it runs the plug-in for the events of a gesture on the
//! canvas and turns what it returns into the actions every drawing tool uses, so a drag is previewed
//! from the document as it was at the press and kept as one undo step.
//!
//! The plug-in runs here and nowhere else: the previewed command ([`COMMAND`]) holds the objects it
//! returned and runs no plug-in code, so applying a preview again, or repeating the kept step,
//! doesn't run it. It runs once for each event and never to draw a frame.
//!
//! A run that fails ends the gesture: what was previewed is taken back and the error is shown. After
//! [`MAX_FAILURES`] failed gestures in a row the plug-in isn't run again until its tool is chosen
//! again. A gesture also ends, with nothing kept, when the plug-in is removed or replaced, when
//! another document becomes active and when the document is edited from outside during it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use craft_geom::{BezPath, Point, Rect};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, NodeId, Selection};
use vectorcraft_plugins::permissions::Permission;
use vectorcraft_plugins::safe_mode::display_name;
use vectorcraft_plugins::tool::{self as plugin, Answer, EventKind, Gesture, Given, MAX_FAILURES};
use vectorcraft_plugins::{Kind, Plugin, registry};

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolInfo, ToolKey, in_isolation};

/// What the id of a plug-in's tool starts with; the plug-in's id follows.
pub const PREFIX: &str = "plugin.";

/// The command that applies the objects a tool returned.
pub const COMMAND: &str = "plugin.toolEdit";

/// What [`Tool::notify`] is told when the host can't apply the objects the plug-in returned: the
/// host has taken the gesture back and shown why.
pub const REFUSED: &str = "pluginToolRefused";

/// The tool's one option: its parameters, an object keyed as the manifest keys them.
pub const PARAMS: &str = "params";

/// How many times the selection tolerance an object's box may be from the press or the pointer and
/// still be given to the tool.
const REACH: f64 = 8.0;

/// The id of the tool plug-in `id` adds.
pub fn tool_id(id: &str) -> &'static str {
    registry::intern(&format!("{PREFIX}{id}"))
}

/// The plug-in id in tool id `id`, when it is a plug-in's tool.
pub fn plugin_id(id: &str) -> Option<&str> {
    id.strip_prefix(PREFIX).filter(|p| !p.is_empty())
}

/// The tools the installed plug-ins add, by plug-in id.
pub fn installed() -> Vec<&'static ToolInfo> {
    registry::list().iter().filter_map(|p| info(p)).collect()
}

/// The catalog entry of tool `id` while its plug-in is installed.
pub fn tool_info(id: &str) -> Option<&'static ToolInfo> {
    info(&*registry::get(plugin_id(id)?)?)
}

/// The first tool of the toolbar group tool `id` joins, while its plug-in is installed.
pub fn joins(id: &str) -> Option<&'static str> {
    let p = registry::get(plugin_id(id)?)?;
    let group = p.manifest().tool_group.as_deref().filter(|_| p.manifest().kind == Kind::Tool)?;
    plugin::GROUPS.iter().copied().find(|g| *g == group)
}

/// The installed plug-ins' tools, each after the first tool of the toolbar group it joins.
pub fn joining() -> Vec<(&'static str, &'static str)> {
    installed().into_iter().filter_map(|t| Some((joins(t.id)?, t.id))).collect()
}

/// Whether a saved toolbar keeps tool id `id`: a tool there is now, or one a plug-in that isn't
/// installed now adds when it is.
pub fn kept_in_toolbars(id: &str) -> bool {
    crate::tool_info(id).is_some() || plugin_id(id).is_some_and(vectorcraft_plugins::manifest::valid_id)
}

/// The English marker used in catalog labels and accepted by scripts.
pub const SUFFIX: &str = " (Plug-in)";

/// Whether a built-in tool has the id or the English name `name`, in any case and with or without
/// "Tool" at its end.
fn named_as_built_in(name: &str) -> bool {
    static NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| crate::catalog::all_tools().flat_map(|t| [bare(t.label), bare(t.id)]).collect());
    fn bare(s: &str) -> String {
        let s = s.trim().to_lowercase();
        s.strip_suffix(" tool").map(|s| s.trim_end().to_string()).unwrap_or(s)
    }
    NAMES.contains(&bare(name))
}

/// Whether `c` leaves a mark or a letter in a label: not a space, a control character or one of the
/// characters that Unicode lists as ignored when they are shown (`Default_Ignorable_Code_Point`).
fn shows(c: char) -> bool {
    let ignored = matches!(c,
        '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}'..='\u{1160}' | '\u{17B4}'..='\u{17B5}' | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E0FFF}');
    !ignored && !c.is_whitespace() && !c.is_control()
}

/// The tool of the installed plug-in whose name is `name` without the "(Plug-in)" at its end,
/// whether or not the tool's label has it: every plug-in's tool was once listed that way, and
/// scripts choose tools by name.
pub fn named_with_suffix(name: &str) -> Option<&'static ToolInfo> {
    let plain = name.strip_suffix(SUFFIX)?;
    registry::list().iter().filter(|p| display_name(&p.manifest().name) == plain).find_map(|p| info(p))
}

/// Plug-in `p`'s entry in the tool catalog: `None` for a plug-in of another kind. Its label is the
/// plug-in's name, or its id when nothing of the name can be shown. "(Plug-in)" follows a name that a
/// built-in tool has, that has the form of a plug-in tool's id, or that ends that way itself, which
/// [`named_with_suffix`] gives to another plug-in. Equal entries are one allocation, so the memory
/// they take is bounded by the plug-ins ever installed.
pub fn info(p: &Plugin) -> Option<&'static ToolInfo> {
    static ENTRIES: Mutex<Option<HashMap<[&'static str; 3], &'static ToolInfo>>> = Mutex::new(None);
    let m = p.manifest();
    if m.kind != Kind::Tool {
        return None;
    }
    let icon = m.icon.as_deref().and_then(|i| plugin::ICONS.iter().copied().find(|k| *k == i)).or_else(|| plugin::ICONS.first().copied())?;
    let id = tool_id(&m.id);
    let name = display_name(&m.name);
    let label = if !name.chars().any(shows) {
        id
    } else if named_as_built_in(&name) || name.starts_with(PREFIX) || name.ends_with(SUFFIX) {
        registry::intern(&format!("{name}{SUFFIX}"))
    } else {
        registry::intern(&name)
    };
    let mut entries = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    Some(
        entries
            .get_or_insert_with(HashMap::new)
            .entry([id, label, icon])
            .or_insert_with(|| Box::leak(Box::new(ToolInfo { id, label, shortcut: None, icon }))),
    )
}

/// The gesture in progress.
struct Drag {
    /// [`ToolContext::revision`]'s document.
    uid: u64,
    /// The plug-in as it was installed at the press ([`Plugin::serial`]).
    serial: u64,
    /// The last event the plug-in was given.
    last: Gesture,
    /// The document at the press, with the boxes of the objects a tool may change, in paint order;
    /// `None` for a tool without `doc.read`.
    art: Option<(Document, Vec<(NodeId, Rect)>)>,
    /// The selection at the press; `None` for a tool without `doc.read`.
    selection: Option<Selection>,
    /// The objects the plug-in was given since the press: the ones it may change.
    given: HashSet<NodeId>,
    /// What the plug-in kept before the press, which a canceled gesture goes back to.
    before: Value,
    /// Whether the tool began an interaction: from the first event that returned objects.
    begun: bool,
    /// The document was edited from outside, or left, since the press.
    moved_on: bool,
}

/// The tool of one plug-in.
pub struct PluginTool {
    id: &'static str,
    params: Map<String, Value>,
    /// The plug-in as it was installed at the last press ([`Plugin::serial`]): `state` and `failures`
    /// are its own, and another one starts without them.
    serial: u64,
    /// What the plug-in kept at its last event, for the document with id `.0`.
    state: (u64, Value),
    drag: Option<Drag>,
    guides: Vec<plugin::Guide>,
    /// Failed gestures in a row.
    failures: u32,
    /// [`PluginTool::failures`] before the last release, which the host may still refuse
    /// ([`REFUSED`]).
    failures_before: u32,
}

/// [`PluginTool`] for tool `id`, `None` for an id that isn't a plug-in's tool. The plug-in needn't be
/// installed: a press with its tool then says that it isn't.
pub(crate) fn create(id: &str) -> Option<Box<dyn Tool>> {
    let plugin = plugin_id(id)?;
    let params = plugin::named(plugin).and_then(|p| plugin::resolve(&p, &Map::new(), &json!({}))).unwrap_or_default();
    Some(Box::new(PluginTool::new(plugin, params)))
}

/// `params`, which may have been set for the module before `p`, as `p`'s manifest has them: the ones
/// it still declares, brought into range, and its defaults for the rest and for a value of another
/// type.
fn fitted(p: &Plugin, params: &Map<String, Value>) -> Map<String, Value> {
    let none = json!({});
    plugin::resolve(p, params, &none).unwrap_or_else(|_| allowed(p, plugin::resolve(p, &Map::new(), &none).unwrap_or_default(), Some(params)))
}

/// `params` with each of `values` that `p`'s manifest declares, brought into range, except one of
/// another type.
fn allowed(p: &Plugin, params: Map<String, Value>, values: Option<&Map<String, Value>>) -> Map<String, Value> {
    values.into_iter().flatten().fold(params, |kept, (k, v)| {
        let mut more = kept.clone();
        more.insert(k.clone(), v.clone());
        plugin::resolve(p, &more, &json!({})).unwrap_or(kept)
    })
}

impl PluginTool {
    fn new(plugin: &str, params: Map<String, Value>) -> Self {
        Self { id: tool_id(plugin), params, serial: 0, state: (0, Value::Null), drag: None, guides: vec![], failures: 0, failures_before: 0 }
    }

    fn plugin(&self) -> Result<Arc<Plugin>, String> {
        plugin::named(plugin_id(self.id).unwrap_or_default()).map_err(|e| e.to_string())
    }

    /// Ends the gesture with nothing kept and, when it failed, `why` in the status bar.
    fn stop(&mut self, why: Option<String>) -> Vec<Action> {
        self.guides.clear();
        let Some(drag) = self.drag.take() else { return why.map(Action::Status).into_iter().collect() };
        self.state = (drag.uid, drag.before);
        let cancel = drag.begun.then_some(Action::Cancel);
        cancel.into_iter().chain(why.map(Action::Status)).collect()
    }

    /// [`PluginTool::stop`] after the plug-in failed: it forgets what the plug-in kept.
    fn fail(&mut self, name: &str, why: &str) -> Vec<Action> {
        self.failures = self.failures.saturating_add(1);
        let mut text = format!("{name}: {why}");
        if self.failures >= MAX_FAILURES {
            text.push_str(" The tool stopped. Choose it again to use it.");
        }
        let acts = self.stop(Some(text));
        self.state = (0, Value::Null);
        acts
    }

    /// The press: what the gesture acts on from here to its release.
    fn press(&mut self, cx: &ToolContext, kind: EventKind, ev: &PointerEvent) -> Vec<Action> {
        let mut acts = self.stop(None);
        self.failures_before = 0;
        let p = match self.plugin() {
            Ok(p) => p,
            Err(e) => {
                acts.push(Action::Status(e));
                return acts;
            }
        };
        if self.serial != p.serial() {
            (self.serial, self.state, self.failures) = (p.serial(), (0, Value::Null), 0);
        }
        if self.failures >= MAX_FAILURES {
            acts.push(Action::Status("The tool stopped after it failed several times. Choose it again to use it.".into()));
            return acts;
        }
        // The plug-in may have been replaced since they were set.
        self.params = fitted(&p, &self.params);
        let uid = cx.revision.0;
        if self.state.0 != uid {
            self.state = (uid, Value::Null);
        }
        let reads = p.manifest().permissions().contains(&Permission::DocRead);
        let gesture = Gesture {
            kind,
            press: ev.pos,
            pos: ev.pos,
            shift: ev.mods.shift,
            alt: ev.mods.alt,
            cmd: ev.mods.cmd,
            pressure: f64::from(ev.pressure),
            steps: [0, 0],
            tolerance: cx.pick_tol(),
            moved: false,
        };
        self.drag = Some(Drag {
            uid,
            serial: p.serial(),
            last: gesture,
            art: reads.then(|| (cx.doc.clone(), reachable(cx))),
            selection: reads.then(|| cx.selection.clone()),
            given: HashSet::new(),
            before: self.state.1.clone(),
            begun: false,
            moved_on: false,
        });
        acts.extend(self.event(cx, gesture));
        acts
    }

    /// Runs the plug-in for `gesture` and returns what its answer does.
    fn event(&mut self, cx: &ToolContext, gesture: Gesture) -> Vec<Action> {
        let Some(drag) = &mut self.drag else { return vec![] };
        if drag.moved_on || drag.uid != cx.revision.0 {
            return self.stop(None);
        }
        let p = match plugin::named(plugin_id(self.id).unwrap_or_default()) {
            Ok(p) if p.serial() == drag.serial => p,
            Ok(p) => {
                let why = format!("{} was replaced during the drag.", display_name(&p.manifest().name));
                return self.stop(Some(why));
            }
            Err(e) => return self.stop(Some(e.to_string())),
        };
        drag.last = gesture;
        let near: Vec<NodeId> = drag.art.iter().flat_map(|(_, boxes)| near(boxes, &gesture)).collect();
        let given = Given {
            gesture,
            state: &self.state.1,
            params: &self.params,
            objects: drag.art.as_ref().map(|(doc, _)| (doc, near.as_slice())),
            selection: drag.selection.as_ref(),
        };
        let name = display_name(&p.manifest().name);
        let answer = match plugin::run(&p, &given) {
            Ok(a) => a,
            // What the plug-in itself says is shown as it is.
            Err(vectorcraft_plugins::Error::Failed(why)) => return self.fail(&name, &why),
            Err(e) => return self.fail(&name, &e.to_string()),
        };
        // Not all of `near`: the input leaves out the ones past its limits.
        drag.given.extend(answer.handed.iter().copied());
        if let Some(id) = answer.ids.iter().find(|id| !drag.given.contains(id)) {
            let why = format!("it changed object {}, which it was not given.", id.0);
            return self.fail(&name, &why);
        }
        self.answered(&name, gesture.kind, answer)
    }

    /// What the plug-in's `answer` to an event of kind `kind` does.
    fn answered(&mut self, name: &str, kind: EventKind, answer: Answer) -> Vec<Action> {
        let Answer { objects, guides, state, .. } = answer;
        if let Some(s) = state {
            self.state.1 = s;
        }
        let ends = matches!(kind, EventKind::Up | EventKind::DoubleClick);
        let Some(drag) = &mut self.drag else { return vec![] };
        let mut acts = vec![];
        if !objects.is_empty() && !drag.begun {
            drag.begun = true;
            acts.push(Action::Begin(name.to_string()));
        }
        // An event without objects takes back what the ones before it previewed.
        if drag.begun && !(ends && objects.is_empty()) {
            acts.push(Action::Preview(COMMAND.into(), json!({"id": plugin_id(self.id), "objects": objects})));
        }
        if !ends {
            self.guides = guides;
            return acts;
        }
        if drag.begun {
            acts.push(if objects.is_empty() { Action::Cancel } else { Action::Commit });
        }
        self.failures_before = std::mem::take(&mut self.failures);
        self.guides.clear();
        self.drag = None;
        acts
    }

    /// The event after the last one with the pointer and the modifier keys as `ev` has them; `None`
    /// without a gesture.
    fn next(&self, cx: &ToolContext, kind: EventKind, ev: &PointerEvent) -> Option<Gesture> {
        let last = self.drag.as_ref()?.last;
        let tolerance = cx.pick_tol();
        Some(Gesture {
            kind,
            pos: ev.pos,
            shift: ev.mods.shift,
            alt: ev.mods.alt,
            cmd: ev.mods.cmd,
            pressure: f64::from(ev.pressure),
            tolerance,
            moved: last.moved || last.press.distance(ev.pos) > tolerance,
            ..last
        })
    }
}

/// The paths and compound paths in `doc` that a tool may change, in paint order: what a filter is
/// given of a selection of everything ([`vectorcraft_plugins::objects::filter_targets`], which leaves
/// out locked and hidden objects, guides and clipping paths), in isolation mode (`isolation`) inside
/// the isolated object only, and nothing on a locked artboard.
pub fn editable_paths(doc: &Document, isolation: Option<NodeId>) -> Vec<NodeId> {
    let layers: Vec<NodeId> = doc.layers.iter().map(|l| l.id).collect();
    let locks = doc.locked_artboards();
    let mut ids = vectorcraft_plugins::objects::filter_targets(doc, &layers);
    ids.retain(|id| in_isolation(doc, isolation, *id) && !locks.holds_id(*id));
    ids
}

/// The [`editable_paths`] of `cx`'s document with their boxes.
fn reachable(cx: &ToolContext) -> Vec<(NodeId, Rect)> {
    editable_paths(cx.doc, cx.isolation).into_iter().filter_map(|id| Some((id, cx.doc.node(id)?.geometric_bounds()?))).collect()
}

/// The objects of `boxes` within [`REACH`] of the press or the pointer.
fn near<'a>(boxes: &'a [(NodeId, Rect)], g: &Gesture) -> impl Iterator<Item = NodeId> + use<'a> {
    let reach = g.tolerance * REACH;
    let (press, pos) = (g.press, g.pos);
    let within = move |r: &Rect, p: Point| p.x >= r.x0 - reach && p.x <= r.x1 + reach && p.y >= r.y0 - reach && p.y <= r.y1 + reach;
    boxes.iter().filter(move |(_, r)| within(r, press) || within(r, pos)).map(|(id, _)| *id)
}

impl Tool for PluginTool {
    fn id(&self) -> &'static str {
        self.id
    }

    /// Each event the plug-in is told carries the pressure.
    fn reads_pen(&self) -> bool {
        true
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down => self.press(cx, EventKind::Down, ev),
            // With Cmd held its presses went to a selection tool.
            PointerKind::DoubleClick if ev.mods.cmd => vec![],
            PointerKind::DoubleClick => self.press(cx, EventKind::DoubleClick, ev),
            PointerKind::Drag => {
                let Some(next) = self.next(cx, EventKind::Drag, ev) else { return vec![] };
                // Nothing the plug-in is told has changed since its last event, and it is still the one pressed with.
                let same = |d: &Drag| !d.moved_on && Gesture { kind: EventKind::Drag, ..d.last } == next;
                if self.drag.as_ref().is_some_and(|d| same(d) && self.plugin().is_ok_and(|p| p.serial() == d.serial)) {
                    return vec![];
                }
                self.event(cx, next)
            }
            PointerKind::Up => self.next(cx, EventKind::Up, ev).map_or_else(Vec::new, |next| self.event(cx, next)),
            PointerKind::Move | PointerKind::TripleClick => vec![],
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        let Some(last) = self.drag.as_ref().map(|d| d.last) else { return vec![] };
        let [right, up] = last.steps;
        let steps = match key {
            ToolKey::Escape => return self.stop(None),
            ToolKey::Right => [right.saturating_add(1), up],
            ToolKey::Left => [right.saturating_sub(1), up],
            ToolKey::Up => [right, up.saturating_add(1)],
            ToolKey::Down => [right, up.saturating_sub(1)],
            _ => return vec![],
        };
        self.event(cx, Gesture { kind: EventKind::Key, steps, shift: mods.shift, alt: mods.alt, cmd: mods.cmd, ..last })
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        self.drag.is_some() && matches!(key, ToolKey::Escape | ToolKey::Right | ToolKey::Left | ToolKey::Up | ToolKey::Down)
    }

    fn overlays(&self, _cx: &ToolContext) -> Vec<Overlay> {
        self.guides
            .iter()
            .filter_map(|g| {
                let (first, rest) = g.points.split_first()?;
                let mut path = BezPath::new();
                path.move_to(*first);
                rest.iter().for_each(|p| path.line_to(*p));
                if g.closed {
                    path.close_path();
                }
                Some(Overlay::Path { path, color: crate::draw2::FEEDBACK, width: 1.0, dashed: g.dashed })
            })
            .collect()
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        let named = self.plugin().ok().and_then(|p| p.manifest().cursor.clone());
        match named.as_deref() {
            Some("arrow") => Cursor::Arrow,
            Some("pen") => Cursor::Pen,
            Some("move") => Cursor::Move,
            _ => Cursor::Crosshair,
        }
    }

    fn options(&self) -> Value {
        match self.plugin() {
            Ok(p) => json!({PARAMS: fitted(&p, &self.params)}),
            Err(_) => json!({PARAMS: self.params}),
        }
    }

    /// Sets the parameters `value` holds and keeps the others. Of a `value` saved before the plug-in
    /// was replaced, the ones its manifest no longer declares, or declares as another type, are left
    /// out and the others are brought into range.
    fn set_option(&mut self, key: &str, value: &Value) {
        let (PARAMS, Ok(p)) = (key, self.plugin()) else { return };
        let before = fitted(&p, &self.params);
        self.params = plugin::resolve(&p, &before, value).unwrap_or_else(|_| allowed(&p, before, value.as_object()));
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        if key != PARAMS {
            return Err(crate::option_check::unknown(key));
        }
        let p = self.plugin()?;
        plugin::resolve(&p, &fitted(&p, &self.params), value).map(drop).map_err(|e| e.to_string())
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        let acts = self.stop(None);
        self.state = (0, Value::Null);
        acts
    }

    fn notify(&mut self, _cx: &ToolContext, what: &str) {
        if what == REFUSED {
            self.failures = self.failures.max(self.failures_before).saturating_add(1);
            self.failures_before = 0;
            self.drag = None;
            self.guides.clear();
            self.state = (0, Value::Null);
        }
    }

    fn chosen_again(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.failures = 0;
        vec![]
    }

    /// What the plug-in kept was about a document that has changed since: it starts afresh, and a
    /// gesture in progress ends at its next event.
    fn history_moved(&mut self) {
        self.state = (0, Value::Null);
        self.guides.clear();
        if let Some(d) = &mut self.drag {
            d.moved_on = true;
            d.before = Value::Null;
        }
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{Appearance, Node};
    use vectorcraft_plugins::permissions::{Grant, GrantToken};
    use vectorcraft_plugins::{Limits, wat as module};

    use super::*;
    use crate::testutil::cx;

    const SQUARE: &str = r#"{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[10,0]},{"p":[10,10]}]}]}}"#;

    fn manifest(id: &str, more: Value) -> String {
        let mut m = json!({
            "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool", "toolGroup": "rectangle",
            "permissions": ["doc.read", "doc.write", "ui.tool"],
        });
        for (k, v) in more.as_object().unwrap() {
            m[k] = v.clone();
        }
        m.to_string()
    }

    /// Installs the plug-in in WebAssembly text `text` as if the user had approved it.
    fn install(text: &str) -> Arc<Plugin> {
        let p = Plugin::load(&wat::parse_str(text).unwrap(), Limits::default()).unwrap();
        let grant = Grant { id: p.id().into(), hash: p.hash().into(), permissions: p.manifest().permissions() };
        registry::grant(GrantToken::after_engine_approval(grant));
        registry::install(p).unwrap()
    }

    /// The tool of a plug-in that answers each event named in `answers` with its output.
    fn answering(id: &str, more: Value, answers: &[(&str, &str)]) -> Box<dyn Tool> {
        install(&module::tool(&manifest(id, more), answers));
        crate::create(&format!("{PREFIX}{id}"))
    }

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    /// What `acts` do, by name.
    fn names(acts: &[Action]) -> Vec<&str> {
        acts.iter()
            .map(|a| match a {
                Action::Begin(_) => "begin",
                Action::Preview(c, _) if c == COMMAND => "preview",
                Action::Commit => "commit",
                Action::Cancel => "cancel",
                Action::Status(_) => "status",
                _ => "other",
            })
            .collect()
    }

    fn status(acts: &[Action]) -> String {
        acts.iter().find_map(|a| if let Action::Status(s) = a { Some(s.clone()) } else { None }).unwrap_or_default()
    }

    #[test]
    fn every_group_a_plugin_may_join_is_a_toolbar_group() {
        for g in plugin::GROUPS {
            assert!(crate::TOOL_GROUPS.iter().any(|group| group.first().is_some_and(|t| t.id == *g)), "{g} starts a toolbar group");
        }
    }

    /// A name of characters that leave no mark gives the id; one that also has letters stays.
    #[test]
    fn a_tool_whose_name_does_not_show_is_labeled_with_its_id() {
        for (id, name, label) in [
            ("tools.zerowidth", "\u{200B}\u{FEFF}", None),
            ("tools.filler", "\u{3164} \u{2060}", None),
            ("tools.joined", "Ko\u{200C}rbe", Some("Ko\u{200C}rbe")),
        ] {
            let p = install(&module::tool(&manifest(id, json!({"name": name})), &[]));
            let tool = info(&p).unwrap();
            assert_eq!(tool.label, label.unwrap_or(tool.id), "{id}");
        }
    }

    #[test]
    fn a_gesture_previews_and_keeps_what_the_plugin_returns() {
        let drawn = format!(r#"{{"objects":[{SQUARE}],"guides":[{{"points":[[0,0],[5,5],[9,0]],"closed":true}}]}}"#);
        let mut t = answering("tools.keeps", json!({}), &[("down", "{}"), ("drag", &drawn), ("up", &drawn)]);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)).is_empty() && t.busy());
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Drag, 20.0, 20.0))), ["begin", "preview"]);
        assert!(matches!(t.overlays(&cx).as_slice(), [Overlay::Path { dashed: false, path, .. }] if path.elements().len() == 4), "the guide shows");
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Drag, 30.0, 20.0))), ["preview"]);
        let up = t.pointer(&cx, &ev(PointerKind::Up, 30.0, 20.0));
        assert_eq!(names(&up), ["preview", "commit"]);
        assert!(matches!(&up[0], Action::Preview(_, v) if v["id"] == "tools.keeps" && v["objects"].as_array().unwrap().len() == 1));
        assert!(!t.busy() && t.overlays(&cx).is_empty(), "the guides end with the gesture");
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 40.0, 40.0)).is_empty(), "hovering doesn't run it");
    }

    /// An event that returns nothing takes back the preview, and a release that returns nothing
    /// keeps nothing.
    #[test]
    fn an_answer_without_objects_takes_back_the_preview() {
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let mut t = answering("tools.back", json!({}), &[("down", &drawn), ("drag", "{}"), ("up", "{}")]);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["begin", "preview"]);
        let drag = t.pointer(&cx, &ev(PointerKind::Drag, 20.0, 20.0));
        assert!(matches!(drag.as_slice(), [Action::Preview(_, v)] if v["objects"] == json!([])));
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Up, 20.0, 20.0))), ["cancel"]);
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 20.0, 20.0)).is_empty(), "a release without a press");
    }

    /// The events a plug-in gets: one for each change, the arrow keys counted, and what it keeps
    /// handed back.
    #[test]
    fn an_event_is_sent_for_each_change_and_the_state_comes_back() {
        install(&module::tool_keeping_input(&manifest("tools.events", json!({}))));
        let mut t = PluginTool::new("tools.events", Map::new());
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        t.pointer(&cx, &ev(PointerKind::Down, 5.0, 5.0));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["state"]), (&json!("down"), &Value::Null));
        t.pointer(&cx, &ev(PointerKind::Drag, 5.0, 6.0));
        assert_eq!(t.state.1["event"]["moved"], json!(false), "within the tolerance");
        t.pointer(&cx, &ev(PointerKind::Drag, 5.0, 30.0));
        let before = t.state.1.clone();
        assert_eq!(before["event"]["moved"], json!(true));
        t.pointer(&cx, &ev(PointerKind::Drag, 5.0, 30.0));
        assert_eq!(t.state.1, before, "the same event isn't sent twice");
        let shift = PointerEvent { mods: Mods { shift: true, ..Mods::default() }, ..ev(PointerKind::Drag, 5.0, 30.0) };
        t.pointer(&cx, &shift);
        assert_eq!((&t.state.1["event"]["modifiers"]["shift"], &t.state.1["state"]), (&json!(true), &before));
        assert!(t.claims_key(&cx, ToolKey::Up) && t.claims_key(&cx, ToolKey::Escape) && !t.claims_key(&cx, ToolKey::Tab));
        t.key(&cx, ToolKey::Up, Mods::default());
        t.key(&cx, ToolKey::Left, Mods::default());
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["event"]["steps"]), (&json!("key"), &json!([-1, 1])));
        t.pointer(&cx, &ev(PointerKind::Up, 5.0, 30.0));
        assert_eq!(t.state.1["event"]["steps"], json!([-1, 1]), "the steps count from the press");
        assert!(!t.claims_key(&cx, ToolKey::Up), "the arrows nudge again");
        t.pointer(&cx, &ev(PointerKind::DoubleClick, 5.0, 30.0));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["event"]["steps"]), (&json!("doubleClick"), &json!([0, 0])));
        assert!(!t.busy());
        let kept = t.state.1.clone();
        let cmd = PointerEvent { mods: Mods { cmd: true, ..Mods::default() }, ..ev(PointerKind::DoubleClick, 9.0, 9.0) };
        t.pointer(&cx, &cmd);
        assert_eq!(t.state.1, kept, "a double-click with Cmd is a selection tool's");
        t.pointer(&cx, &ev(PointerKind::Down, 5.0, 5.0));
        t.key(&cx, ToolKey::Escape, Mods::default());
        assert_eq!(t.state.1, kept, "a canceled gesture is forgotten");
        t.history_moved();
        assert_eq!(t.state.1, Value::Null);
    }

    /// The objects come with the anchors picked on them at the press, through the whole gesture, and
    /// a tool may hand them back.
    #[test]
    fn a_tool_is_given_the_anchors_picked_at_the_press() {
        let mut d = Document::new(100.0, 100.0);
        let square = craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)], true);
        let node = Node::path(d.alloc_id(), craft_geom::PathData::single(square), Appearance::default());
        let id = d.insert(d.default_layer(), 0, node).unwrap();
        let mut s = Selection::default();
        s.set([id]);
        s.anchors.insert(id, [(0, 2)].into());
        install(&module::tool_keeping_input(&manifest("tools.picks", json!({}))));
        let mut t = PluginTool::new("tools.picks", Map::new());
        let (p, whole) = (Default::default(), Selection { anchors: Default::default(), ..s.clone() });
        let picked = json!({"anchors": [[0, 2]], "segments": []});
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(t.state.1["objects"][0]["selected"], picked);
        // The selection the preview leaves is not the one the gesture began with.
        t.pointer(&cx(&d, &whole, &p), &ev(PointerKind::Drag, 9.0, 9.0));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["objects"][0]["selected"]), (&json!("drag"), &picked));
        let back = json!({"objects": [t.state.1["objects"][0]]}).to_string();
        assert_eq!(plugin::decode(back.as_bytes()).unwrap().ids, [id]);
    }

    #[test]
    fn escape_a_tool_switch_and_an_outside_edit_cancel_the_gesture() {
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let mut t = answering("tools.cancel", json!({}), &[("down", &drawn), ("drag", &drawn), ("up", &drawn)]);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), [Action::Cancel]);
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, 9.0, 9.0)).is_empty() && t.pointer(&cx, &ev(PointerKind::Up, 9.0, 9.0)).is_empty());
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(t.deactivate(&cx), [Action::Cancel]);
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        t.history_moved();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 9.0, 9.0)), [Action::Cancel]);
        // Another document.
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        let mut other = cx;
        other.revision = (7, 0);
        assert_eq!(t.pointer(&other, &ev(PointerKind::Up, 9.0, 9.0)), [Action::Cancel]);
        assert!(!t.busy());
    }

    /// A plug-in that stops, declines or returns what it may not ends the gesture with its error,
    /// and isn't run again after three in a row until the tool is chosen again.
    #[test]
    fn a_failure_cancels_the_gesture_and_shows_why() {
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let mut t = answering("tools.fails", json!({}), &[("down", &drawn), ("drag", ""), ("up", &drawn)]);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        for n in 1..=MAX_FAILURES {
            t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
            let failed = t.pointer(&cx, &ev(PointerKind::Drag, 9.0, 9.0));
            assert_eq!(names(&failed), ["cancel", "status"]);
            assert!(status(&failed).starts_with("Ray: "), "{}", status(&failed));
            assert_eq!(status(&failed).contains("Choose it again"), n == MAX_FAILURES);
            assert!(t.pointer(&cx, &ev(PointerKind::Up, 9.0, 9.0)).is_empty(), "the rest of the gesture does nothing");
        }
        let stopped = t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(names(&stopped), ["status"], "it isn't run again");
        assert!(!t.busy());
        t.chosen_again(&cx);
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["begin", "preview"]);
        t.key(&cx, ToolKey::Escape, Mods::default());
        // So does an answer the host can't apply, also the release's.
        for n in 1..=MAX_FAILURES {
            assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["begin", "preview"], "gesture {n}");
            t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0));
            t.notify(&cx, REFUSED);
        }
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["status"]);
        // On the release too.
        let mut t = answering("tools.declines", json!({}), &[("down", &drawn), ("up", r#"{"error":"Drag farther."}"#)]);
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        let declined = t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0));
        assert_eq!(names(&declined), ["cancel", "status"]);
        assert_eq!(status(&declined), "Ray: Drag farther.");
    }

    /// A plug-in installed over one that stopped is run at the next press, without what the old one
    /// kept.
    #[test]
    fn a_replacement_starts_without_the_failures_and_state_of_the_old_one() {
        let mut t = answering("tools.replaced", json!({}), &[("down", r#"{"state":{"old":1}}"#), ("up", "{}"), ("doubleClick", "")]);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        for _ in 0..MAX_FAILURES {
            assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::DoubleClick, 1.0, 1.0))), ["status"]);
        }
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["status"], "it isn't run again");
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        answering("tools.replaced", json!({}), &[("down", &drawn)]);
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["begin", "preview"]);

        let mut t = PluginTool::new("tools.replaced", Map::new());
        answering("tools.replaced", json!({}), &[("down", r#"{"state":{"old":1}}"#), ("up", "{}")]);
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0));
        assert_eq!(t.state.1, json!({"old": 1}));
        install(&module::tool_keeping_input(&manifest("tools.replaced", json!({}))));
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(t.state.1["state"], Value::Null, "{}", t.state.1);
    }

    /// Objects need `doc.write`, and only what the plug-in was given may change.
    #[test]
    fn a_plugin_changes_only_what_it_may() {
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        let mut ids = vec![];
        for (i, at) in [10.0, 80.0].into_iter().enumerate() {
            let id = d.alloc_id();
            let path = craft_geom::shapes::rectangle(Rect::new(at, at, at + 5.0, at + 5.0));
            ids.push(d.insert(layer, i, Node::path(id, path, Appearance::default_art())).unwrap());
        }
        let (s, p) = (Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        let mut reader = answering("tools.reader", json!({"permissions": ["doc.read", "ui.tool"]}), &[("down", &drawn)]);
        let refused = reader.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert!(status(&refused).contains("doc.write"), "{refused:?}");
        let change = |id: NodeId| format!(r#"{{"objects":[{{"id":{},"opacity":0.5}}]}}"#, id.0);
        let mut t = answering("tools.near", json!({}), &[("down", &change(ids[0])), ("drag", &change(ids[1]))]);
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 12.0, 12.0))), ["begin", "preview"], "the one under the press");
        let refused = t.pointer(&cx, &ev(PointerKind::Drag, 30.0, 12.0));
        assert!(names(&refused) == ["cancel", "status"] && status(&refused).contains("was not given"), "{refused:?}");
        // A plug-in without `doc.read` is given none.
        let mut blind = answering("tools.blind", json!({"permissions": ["doc.write", "ui.tool"]}), &[("down", &change(ids[0]))]);
        assert!(status(&blind.pointer(&cx, &ev(PointerKind::Down, 12.0, 12.0))).contains("was not given"));
        // Locked and hidden objects, and in isolation mode the ones outside the isolated object, are
        // not given either.
        assert_eq!(reachable(&cx).len(), 2);
        let mut iso = crate::testutil::cx(&d, &s, &p);
        iso.isolation = Some(ids[1]);
        assert_eq!(reachable(&iso).iter().map(|(id, _)| *id).collect::<Vec<_>>(), [ids[1]]);
        let mut locked = d.clone();
        locked.node_mut(ids[0]).unwrap().locked = true;
        locked.node_mut(ids[1]).unwrap().visible = false;
        assert!(reachable(&crate::testutil::cx(&locked, &s, &p)).is_empty());
    }

    /// An object under the pointer that the input had no room for isn't the plug-in's to change.
    #[test]
    fn an_object_past_the_input_limit_was_not_given() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        let ids: Vec<NodeId> = (0..=plugin::MAX_INPUT_OBJECTS)
            .map(|i| {
                let id = d.alloc_id();
                let path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
                d.insert(layer, i, Node::path(id, path, Appearance::default_art())).unwrap()
            })
            .collect();
        let (s, p) = (Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        let change = |id: NodeId| format!(r#"{{"objects":[{{"id":{},"opacity":0.5}}]}}"#, id.0);
        let mut t = answering("tools.full", json!({}), &[("down", &change(ids[1])), ("drag", &change(ids[0]))]);
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 15.0, 15.0))), ["begin", "preview"], "the lowest one that fits");
        let refused = t.pointer(&cx, &ev(PointerKind::Drag, 16.0, 16.0));
        assert!(status(&refused).contains("was not given"), "{refused:?}");
    }

    #[test]
    fn a_plugin_removed_or_replaced_during_the_gesture_ends_it() {
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let answers = [("down", drawn.as_str()), ("drag", drawn.as_str()), ("up", drawn.as_str())];
        let mut t = answering("tools.gone", json!({}), &answers);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        answering("tools.gone", json!({}), &answers);
        let replaced = t.pointer(&cx, &ev(PointerKind::Drag, 9.0, 9.0));
        assert!(names(&replaced) == ["cancel", "status"] && status(&replaced).contains("was replaced"), "{replaced:?}");
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        answering("tools.gone", json!({}), &answers);
        let still = t.pointer(&cx, &ev(PointerKind::Drag, 1.0, 1.0));
        assert!(names(&still) == ["cancel", "status"] && status(&still).contains("was replaced"), "the pointer didn't move: {still:?}");
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        registry::remove("tools.gone");
        let gone = t.pointer(&cx, &ev(PointerKind::Up, 9.0, 9.0));
        assert_eq!(names(&gone), ["cancel", "status"]);
        assert!(status(&gone).contains("tools.gone"));
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["status"]);
        assert!(crate::tool_info("plugin.tools.gone").is_none());
    }

    #[test]
    fn the_catalog_lists_a_tool_while_its_plugin_is_installed() {
        assert!(crate::tool_info("plugin.tools.listed").is_none());
        answering("tools.listed", json!({"icon": "star", "cursor": "pen"}), &[("down", "{}")]);
        let info = crate::tool_info("plugin.tools.listed").unwrap();
        assert_eq!((info.label, info.icon, info.shortcut), ("Ray", "star", None));
        assert!(std::ptr::eq(info, crate::tool_info("plugin.tools.listed").unwrap()), "one entry");
        for (name, label, old) in [
            ("star tool", "star tool (Plug-in)", "star tool (Plug-in)"),
            ("Star", "Star (Plug-in)", "Star (Plug-in)"),
            ("Star Trail", "Star Trail", "Star Trail (Plug-in)"),
            ("Adobe Pen Tool", "Adobe Pen Tool", "Adobe Pen Tool (Plug-in)"),
            ("Trail (Plug-in)", "Trail (Plug-in) (Plug-in)", "Trail (Plug-in) (Plug-in)"),
            ("\u{200E}\u{200F}", "plugin.tools.listed", " (Plug-in)"),
        ] {
            answering("tools.listed", json!({"name": name}), &[("down", "{}")]);
            assert_eq!(crate::tool_info("plugin.tools.listed").unwrap().label, label);
            assert_eq!(named_with_suffix(old).map(|t| t.id), Some("plugin.tools.listed"), "{old}");
            assert!(named_with_suffix(name).is_none(), "{name}");
        }
        answering("tools.labeling", json!({"name": "plugin.tools.listed"}), &[("down", "{}")]);
        assert_eq!(crate::tool_info("plugin.tools.labeling").unwrap().label, "plugin.tools.listed (Plug-in)");
        registry::remove("tools.labeling");
        answering("tools.listed", json!({"icon": "star", "cursor": "pen"}), &[("down", "{}")]);
        assert!(installed().iter().any(|t| t.id == "plugin.tools.listed"));
        let rectangles = crate::catalog::group_of("rectangle");
        assert!(rectangles.is_some() && crate::catalog::group_of("plugin.tools.listed") == rectangles);
        assert!(crate::catalog::all_tools().all(|t| !t.id.starts_with(PREFIX)), "the built-in tools stay as they are");
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        assert_eq!(crate::create("plugin.tools.listed").cursor(&cx(&d, &s, &p), Point::ZERO, Mods::default()), Cursor::Pen);
    }

    #[test]
    fn the_parameters_are_the_tools_options() {
        let params = json!({"count": {"type": "int", "default": 3, "min": 1, "max": 9}, "on": {"type": "bool", "default": false}});
        let mut t = answering("tools.params", json!({"params": params}), &[("down", "{}")]);
        assert_eq!(t.options(), json!({"params": {"count": 3, "on": false}}));
        t.set_option(PARAMS, &json!({"count": 5}));
        t.set_option(PARAMS, &json!({"on": true}));
        assert_eq!(t.options(), json!({"params": {"count": 5, "on": true}}), "the others stay");
        for (bad, says) in [
            (json!({"count": 10}), "count"),
            (json!({"count": null}), "`count` must have a value"),
            (json!({"size": 1}), "size"),
            (json!({"on": 1}), "on"),
            (json!(3), "object"),
        ] {
            assert!(t.check_option(PARAMS, &bad).unwrap_err().contains(says), "{bad}");
        }
        assert!(t.check_option("count", &json!(3)).is_err() && t.check_option(PARAMS, &json!({"count": 2})).is_ok());
        t.set_option(PARAMS, &json!({"count": 99, "gone": 1, "on": false}));
        assert_eq!(t.options(), json!({"params": {"count": 9, "on": false}}), "saved values are brought into range or left out");
        let (store, keys) = crate::settings::stores("plugin.tools.params").next().unwrap();
        assert_eq!((store, keys), ("plugin.tools.params", &[PARAMS][..]));
    }

    /// A tool still chosen when its plug-in is replaced gets the parameters the new manifest has.
    #[test]
    fn a_replaced_plugin_gets_its_own_parameters() {
        let replace = |params: Value| install(&module::tool_keeping_input(&manifest("tools.refit", json!({"params": params}))));
        replace(json!({
            "count": {"type": "int", "default": 3, "min": 1, "max": 9}, "on": {"type": "bool", "default": false},
            "gone": {"type": "int", "default": 1, "min": 1, "max": 9},
        }));
        let mut t = PluginTool::new("tools.refit", Map::new());
        t.set_option(PARAMS, &json!({"count": 8, "on": true}));
        replace(json!({
            "count": {"type": "int", "default": 2, "min": 1, "max": 5}, "on": {"type": "int", "default": 4, "min": 1, "max": 9},
            "new": {"type": "bool", "default": true},
        }));
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 5.0, 5.0));
        let fits = json!({"count": 5, "on": 4, "new": true});
        assert_eq!(Value::Object(t.params.clone()), fits, "what a run is given");
        assert_eq!(t.options(), json!({"params": fits}));
    }
}
