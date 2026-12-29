//! The tools plug-ins add ([`vectorcraft_plugins::tool`]). One host tool, [`PluginTool`], stands for
//! each installed plug-in of kind `tool`: it runs the plug-in for the events of a gesture on the
//! canvas and turns what it returns into the actions every drawing tool uses, so a drag is previewed
//! from the document as it was at the press and kept as one undo step.
//!
//! The plug-in runs here and nowhere else: the previewed command ([`COMMAND`]) holds the objects it
//! returned and runs no plug-in code, so applying a preview again, or repeating the kept step,
//! doesn't run it. It runs once for each event and never to draw a frame. A transform of the
//! selection is previewed and kept as [`TRANSFORM`] with the parameters the built-in transform tools
//! send, so it moves what they move and Transform Again repeats it.
//!
//! A run that fails ends the gesture: what was previewed is taken back and the error is shown. After
//! [`MAX_FAILURES`] failed gestures in a row the plug-in isn't run again until its tool is chosen
//! again. A gesture also ends, with nothing kept, when the plug-in is removed or replaced, when
//! another document becomes active and when the document is edited from outside during it.
//!
//! A tool with the permission `ui.hover` is also run when the pointer moves with no button held, and
//! once more when it leaves the canvas. Those events set guides and state only. One that fails clears
//! the guides and counts toward the stop, and its error is shown only when the tool stops.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use craft_geom::{BezPath, Point, Rect};
use serde_json::{Map, Value, json};
use vectorcraft_doc::hit::outermost;
use vectorcraft_doc::{Document, NodeId, Selection};
use vectorcraft_effects::preview::{Measure, drawn_anchor_bounds_with};
use vectorcraft_plugins::permissions::{Permission, TRANSFORM_API};
use vectorcraft_plugins::safe_mode::display_name;
use vectorcraft_plugins::tool::{self as plugin, Answer, EventKind, Gesture, Given, MAX_FAILURES, REACH, SelectedArt, Transform};
use vectorcraft_plugins::{Kind, Plugin, registry};

use crate::drawn::{selection_on_canvas, shown_selection};
use crate::select::matrix_json;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolInfo, ToolKey, in_isolation};

/// What the id of a plug-in's tool starts with; the plug-in's id follows.
pub const PREFIX: &str = "plugin.";

/// The command that applies the objects a tool returned.
pub const COMMAND: &str = "plugin.toolEdit";

/// The command that applies the transform of the selection a tool returned.
pub const TRANSFORM: &str = "object.transform";

/// What [`Tool::notify`] is told when the host can't apply what the plug-in returned: the
/// host has taken the gesture back and shown why.
pub const REFUSED: &str = "pluginToolRefused";

/// The status for a stopped tool when no failure detail is shown.
const STOPPED: &str = "The tool stopped after it failed several times. Choose it again to use it.";

/// The status suffix when the failure itself is shown.
const STOPPED_SUFFIX: &str = " The tool stopped. Choose it again to use it.";

/// The tool's one option: its parameters, an object keyed as the manifest keys them.
pub const PARAMS: &str = "params";

/// The most anchors of the selection a gesture looks through for the ones near the pointer.
const MOST_ANCHORS: usize = 200_000;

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
    // The icon a tool draws itself goes by the tool's id.
    let icon = if m.icon_svg.is_some() { id } else { icon };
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
    /// The selection at the press, which a transform is for.
    selection: Selection,
    /// What the plug-in is told of that selection ([`told_of_selection`]).
    selected: Option<SelectedArt>,
    /// The selection was checked for a transform ([`PluginTool::transform_refusal`]).
    transforms: bool,
    /// The objects the plug-in was given since the press: the ones it may change.
    given: HashSet<NodeId>,
    /// What the plug-in kept before the press, which a canceled gesture goes back to.
    before: Value,
    /// Whether the tool began an interaction: from the first event that returned objects.
    begun: bool,
    /// The document was edited from outside, or left, since the press.
    moved_on: bool,
}

/// What a hover event told the plug-in, and what it was read from: another event with the same is
/// not sent.
#[derive(Clone, Copy, PartialEq)]
struct Hovered {
    gesture: Gesture,
    view: Shown,
    /// The tool's parameters changed since, or the tool was chosen again.
    outdated: bool,
}

/// The document, the selection and what of them the canvas shows, for telling whether what a hover
/// event read of them still holds.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    /// [`ToolContext::revision`].
    revision: (u64, u64),
    isolation: Option<NodeId>,
    outline: bool,
    hide_templates: bool,
    guides_visible: bool,
}

impl Shown {
    fn of(cx: &ToolContext) -> Self {
        Self {
            revision: cx.revision,
            isolation: cx.isolation,
            outline: cx.outline,
            hide_templates: cx.hide_templates,
            guides_visible: cx.guides_visible,
        }
    }
}

/// What a hover event reads of a document.
struct HoverArt {
    from: Shown,
    /// What [`reachable`] found.
    boxes: Vec<(NodeId, Rect)>,
    /// What the plug-in is told of the selection ([`told_of_selection`]).
    selected: Option<SelectedArt>,
}

/// The tool of one plug-in.
pub struct PluginTool {
    id: &'static str,
    params: Map<String, Value>,
    /// The plug-in as it was installed at the last press or hover ([`Plugin::serial`]): `state`,
    /// `guides` and the failures are its own, and another one starts without them.
    serial: u64,
    /// What the plug-in kept at its last event, for the document with id `.0`.
    state: (u64, Value),
    drag: Option<Drag>,
    guides: Vec<plugin::Guide>,
    /// The last hover event since the last press, until the pointer leaves the canvas.
    hovered: Option<Hovered>,
    /// The objects a hover event is given come from this.
    hover_art: Option<HoverArt>,
    /// Failed gestures in a row.
    failures: u32,
    /// Failed hover events in a row since the last gesture that succeeded.
    hover_failures: u32,
    /// The status deferred by `hoverEnd` or a refused release until the next move or press.
    unsaid: Option<Action>,
    /// The failures before the last release, which the host may still refuse ([`REFUSED`]).
    failures_before: (u32, u32),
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
        Self {
            id: tool_id(plugin),
            params,
            serial: 0,
            state: (0, Value::Null),
            drag: None,
            guides: vec![],
            hovered: None,
            hover_art: None,
            failures: 0,
            hover_failures: 0,
            unsaid: None,
            failures_before: (0, 0),
        }
    }

    fn plugin(&self) -> Result<Arc<Plugin>, String> {
        plugin::named(plugin_id(self.id).unwrap_or_default()).map_err(|e| e.to_string())
    }

    /// Ends the gesture with nothing kept and, when it failed, `why` in the status bar.
    fn stop(&mut self, why: Option<String>) -> Vec<Action> {
        self.guides.clear();
        self.hovered = None;
        let Some(drag) = self.drag.take() else { return why.map(Action::Status).into_iter().collect() };
        self.state = (drag.uid, drag.before);
        let cancel = drag.begun.then_some(Action::Cancel);
        cancel.into_iter().chain(why.map(Action::Status)).collect()
    }

    /// [`PluginTool::stop`] after the plug-in failed: it forgets what the plug-in kept.
    fn fail(&mut self, name: &str, why: &str) -> Vec<Action> {
        self.failures = self.failures.saturating_add(1);
        let text = self.failure(name, why);
        let acts = self.stop(Some(text));
        self.state = (0, Value::Null);
        acts
    }

    /// The message for the failure `why`, just counted.
    fn failure(&self, name: &str, why: &str) -> String {
        let mut text = format!("{name}: {why}");
        if self.stopped() {
            text.push_str(STOPPED_SUFFIX);
        }
        text
    }

    /// Whether the plug-in failed too often to be run again.
    fn stopped(&self) -> bool {
        self.failures.saturating_add(self.hover_failures) >= MAX_FAILURES
    }

    /// Before an event of `p`: when it isn't the plug-in of the last one, what that one left is
    /// forgotten.
    fn meet(&mut self, p: &Plugin) {
        if self.serial != p.serial() {
            self.serial = p.serial();
            self.state = (0, Value::Null);
            (self.failures, self.hover_failures, self.unsaid) = (0, 0, None);
            self.guides.clear();
            self.hovered = None;
            self.hover_art = None;
        }
    }

    /// Brings the parameters and the state up to date for an event of `p` in document `uid`.
    fn settle(&mut self, p: &Plugin, uid: u64) {
        // The plug-in may have been replaced since they were set.
        self.params = fitted(p, &self.params);
        if self.state.0 != uid {
            self.state = (uid, Value::Null);
        }
    }

    /// The pointer moved to `ev` with no button held: tells a plug-in with `ui.hover`, unless the
    /// last event already did.
    fn hover(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if self.drag.is_some() {
            return vec![];
        }
        let Ok(p) = self.plugin() else { return vec![] };
        self.meet(&p);
        if !p.manifest().permissions().contains(&Permission::UiHover) || self.stopped() {
            return self.unsaid.take().into_iter().collect();
        }
        // The plug-in isn't given the pressure, so a pen that changes only that has not moved.
        let gesture = Gesture { kind: EventKind::Hover, pressure: 0.0, ..first_event(cx, ev) };
        let now = Hovered { gesture, view: Shown::of(cx), outdated: false };
        if self.hovered == Some(now) {
            return vec![];
        }
        self.hovered = Some(now);
        self.settle(&p, cx.revision.0);
        self.hover_event(cx, &p, gesture)
    }

    /// Runs `p` for the hover event `gesture` and shows the guides it answers with. A failure is
    /// shown only when the tool stops.
    fn hover_event(&mut self, cx: &ToolContext, p: &Plugin, gesture: Gesture) -> Vec<Action> {
        let near = p.manifest().permissions().contains(&Permission::DocRead).then(|| self.near_hover(cx, p, &gesture));
        let given = Given {
            gesture,
            state: &self.state.1,
            params: &self.params,
            objects: near.as_ref().map(|ids| (cx.doc, ids.as_slice())),
            selection: near.is_some().then_some(cx.selection),
            selected: self.hover_art.as_ref().and_then(|a| a.selected.as_ref()).filter(|_| near.is_some()),
        };
        let why = match plugin::run(p, &given) {
            Ok(Answer { guides, state, .. }) => {
                self.hover_failures = 0;
                self.guides = guides;
                if let Some(s) = state {
                    self.state.1 = s;
                }
                return vec![];
            }
            // What the plug-in itself says is shown as it is.
            Err(vectorcraft_plugins::Error::Failed(why)) => why,
            Err(e) => e.to_string(),
        };
        self.hover_failures = self.hover_failures.saturating_add(1);
        self.guides.clear();
        if !self.stopped() {
            return vec![];
        }
        self.state = (0, Value::Null);
        vec![Action::Status(self.failure(&display_name(&p.manifest().name), &why))]
    }

    /// The objects near the pointer of hover event `gesture` in `cx`'s document. Their boxes and the
    /// selection are measured once for each of its revisions and views ([`Shown`]).
    fn near_hover(&mut self, cx: &ToolContext, p: &Plugin, gesture: &Gesture) -> Vec<NodeId> {
        let from = Shown::of(cx);
        if self.hover_art.as_ref().is_none_or(|a| a.from != from) {
            self.hover_art = Some(HoverArt { from, boxes: reachable(cx), selected: told_of_selection(cx, p) });
        }
        self.hover_art.iter().flat_map(|a| near(&a.boxes, gesture)).collect()
    }

    /// The press: what the gesture acts on from here to its release.
    fn press(&mut self, cx: &ToolContext, kind: EventKind, ev: &PointerEvent) -> Vec<Action> {
        let mut acts = self.stop(None);
        self.failures_before = (0, 0);
        let p = match self.plugin() {
            Ok(p) => p,
            Err(e) => {
                acts.push(Action::Status(e));
                return acts;
            }
        };
        self.meet(&p);
        if self.stopped() {
            acts.push(self.unsaid.take().unwrap_or_else(|| Action::Status(STOPPED.into())));
            return acts;
        }
        let uid = cx.revision.0;
        self.settle(&p, uid);
        let reads = p.manifest().permissions().contains(&Permission::DocRead);
        let gesture = Gesture { kind, ..first_event(cx, ev) };
        self.drag = Some(Drag {
            uid,
            serial: p.serial(),
            last: gesture,
            art: reads.then(|| (cx.doc.clone(), reachable(cx))),
            selection: cx.selection.clone(),
            selected: told_of_selection(cx, &p),
            transforms: false,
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
            selection: drag.art.is_some().then_some(&drag.selection),
            selected: drag.selected.as_ref(),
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
        if answer.transform.is_some()
            && let Some(why) = self.transform_refusal(cx, &name)
        {
            return self.stop(Some(why));
        }
        self.answered(cx, &name, gesture.kind, answer)
    }

    /// Why the selection can't be transformed, checked at the first transform of a gesture: `None`
    /// when it can. It is about the selection, so it counts as no failure of the plug-in.
    fn transform_refusal(&mut self, cx: &ToolContext, name: &str) -> Option<String> {
        let drag = self.drag.as_mut().filter(|d| !d.transforms)?;
        let selection = cx.interaction_base.map_or(cx.selection, |(s, _)| s);
        if *selection != drag.selection {
            return Some("The selection changed during the drag.".into());
        }
        if !selection.has_objects_or_guides() {
            return Some("Select the objects to transform first.".into());
        }
        let doc = cx.interaction_doc.unwrap_or(cx.doc);
        let editable = doc.editable();
        if !outermost(doc, &selection.objects).iter().all(|id| editable(*id) && in_isolation(doc, cx.isolation, *id)) {
            return Some(format!("The selection holds an object that can't be edited (it may be locked or hidden), so {name} can't transform it."));
        }
        drag.transforms = true;
        None
    }

    /// The preview of an answer's `objects` or `transform`; with neither, of the document as it was
    /// at the press.
    fn preview(&self, cx: &ToolContext, objects: Vec<Value>, transform: Option<Transform>) -> Action {
        let (Some(t), Some(drag)) = (transform, &self.drag) else {
            return Action::Preview(COMMAND.into(), json!({"id": plugin_id(self.id), "objects": objects}));
        };
        let mut params = json!({"matrix": matrix_json(t.matrix), "copy": t.copy, "anchors": true});
        if t.shears() {
            params["keepBoxAngle"] = json!(true);
        }
        // A preview of a copy selects the copies, so this goes by the selection at the press.
        Action::Preview(TRANSFORM.into(), selection_on_canvas(cx.interaction_doc.unwrap_or(cx.doc), &drag.selection, params))
    }

    /// What the plug-in's `answer` to an event of kind `kind` does.
    fn answered(&mut self, cx: &ToolContext, name: &str, kind: EventKind, answer: Answer) -> Vec<Action> {
        let Answer { objects, transform, guides, state, .. } = answer;
        if let Some(s) = state {
            self.state.1 = s;
        }
        let ends = matches!(kind, EventKind::Up | EventKind::DoubleClick);
        let edits = !objects.is_empty() || transform.is_some();
        let Some(drag) = &mut self.drag else { return vec![] };
        let mut acts = vec![];
        if edits && !drag.begun {
            drag.begun = true;
            acts.push(Action::Begin(name.to_string()));
        }
        let begun = drag.begun;
        // An event without an edit takes back what the ones before it previewed.
        if begun && (edits || !ends) {
            acts.push(self.preview(cx, objects, transform));
        }
        if !ends {
            self.guides = guides;
            return acts;
        }
        if begun {
            acts.push(if edits { Action::Commit } else { Action::Cancel });
        }
        self.failures_before = (std::mem::take(&mut self.failures), std::mem::take(&mut self.hover_failures));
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

/// The press at `ev`, which a hover event at `ev` is read as too.
fn first_event(cx: &ToolContext, ev: &PointerEvent) -> Gesture {
    Gesture {
        kind: EventKind::Down,
        press: ev.pos,
        pos: ev.pos,
        shift: ev.mods.shift,
        alt: ev.mods.alt,
        cmd: ev.mods.cmd,
        pressure: f64::from(ev.pressure),
        steps: [0, 0],
        tolerance: cx.pick_tol(),
        moved: false,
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

/// The selection of `cx` as `p` is told of it, where the canvas draws it: `None` without `doc.read`
/// or below API level [`TRANSFORM_API`].
fn told_of_selection(cx: &ToolContext, p: &Plugin) -> Option<SelectedArt> {
    let m = p.manifest();
    if m.api < TRANSFORM_API || !m.permissions().contains(&Permission::DocRead) {
        return None;
    }
    let shown = shown_selection(cx.doc, cx.selection);
    let roots = outermost(&shown, &cx.selection.in_paint_order(cx.doc));
    let picked = drawn_anchor_bounds_with(cx.selection, cx.doc, Measure::default());
    let (anchors, more) = crate::guides::selected_anchors(cx, MOST_ANCHORS);
    let hidden = |n: &vectorcraft_doc::Node| n.hidden_by_view(cx.hide_templates, !cx.guides_visible);
    Some(SelectedArt::new(&shown, &roots, hidden, picked).with_guides(cx.selection.guides.len()).with_anchors(anchors, more))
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

    /// Each event of a gesture carries the pressure.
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
            PointerKind::Move => self.hover(cx, ev),
            PointerKind::TripleClick => vec![],
        }
    }

    /// Tells a plug-in that was told of the pointer that it left, so that it can clear its guides.
    fn hover_ended(&mut self, cx: &ToolContext) {
        let Some(last) = self.hovered.take() else { return };
        let Ok(p) = self.plugin() else { return self.guides.clear() };
        let replaced = self.serial != p.serial();
        self.meet(&p);
        if replaced || self.stopped() || last.view.revision.0 != cx.revision.0 || !p.manifest().permissions().contains(&Permission::UiHover) {
            return self.guides.clear();
        }
        // A tool that stopped and was chosen again has no document for its state yet.
        self.settle(&p, cx.revision.0);
        self.unsaid = self.hover_event(cx, &p, Gesture { kind: EventKind::HoverEnd, ..last.gesture }).pop();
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

    /// Another tool took the press: the hover ends.
    fn press_elsewhere(&mut self) {
        if self.drag.is_none() {
            self.hovered = None;
            self.guides.clear();
        }
    }

    fn overlays(&self, _cx: &ToolContext) -> Vec<Overlay> {
        // The guides of a plug-in that was replaced or removed since go with it.
        if self.guides.is_empty() || !self.plugin().is_ok_and(|p| p.serial() == self.serial) {
            return vec![];
        }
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
        if let Some(h) = &mut self.hovered {
            h.outdated = true;
        }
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
        self.hover_art = None;
        acts
    }

    fn notify(&mut self, _cx: &ToolContext, what: &str) {
        if what == REFUSED {
            let (failures, hover_failures) = std::mem::take(&mut self.failures_before);
            self.failures = self.failures.max(failures).saturating_add(1);
            self.hover_failures = self.hover_failures.max(hover_failures);
            if self.stopped() {
                self.unsaid = Some(Action::Status(STOPPED.into()));
            }
            self.drag = None;
            self.guides.clear();
            self.state = (0, Value::Null);
        }
    }

    fn chosen_again(&mut self, _cx: &ToolContext) -> Vec<Action> {
        (self.failures, self.hover_failures, self.unsaid) = (0, 0, None);
        if let Some(h) = &mut self.hovered {
            h.outdated = true;
        }
        vec![]
    }

    /// What the plug-in kept was about a document that has changed since: it starts afresh, and a
    /// gesture in progress ends at its next event.
    fn history_moved(&mut self) {
        self.state = (0, Value::Null);
        self.guides.clear();
        self.hovered = None;
        if let Some(d) = &mut self.drag {
            d.moved_on = true;
            d.before = Value::Null;
        }
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{Appearance, Guide, Node, NodeKind};
    use vectorcraft_plugins::permissions::{Grant, GrantToken};
    use vectorcraft_plugins::{Limits, wat as module};

    use super::*;
    use crate::testutil::{add_turned_blend_key, cx};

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
                Action::Preview(c, _) if c == TRANSFORM => "transform",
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

    /// Fails with the error the tool shows when `acts` are those of a failed event.
    #[track_caller]
    fn works(acts: &[Action]) {
        assert_eq!(status(acts), "");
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

    /// A manifest's keys for a tool that may transform the selection.
    fn transforming() -> Value {
        json!({"api": TRANSFORM_API})
    }

    /// A transform previews and keeps the command of the built-in transform tools with what they
    /// send, and an answer without one takes the preview back.
    #[test]
    fn a_transform_of_the_selection_goes_through_the_transform_tools_command() {
        let shear = r#"{"transform":{"matrix":[1,0,0.5,1,0,0]}}"#;
        let copy = r#"{"transform":{"matrix":[1,0,0,1,30,0],"copy":true}}"#;
        let mut t = answering("tools.turns", transforming(), &[("down", "{}"), ("drag", shear), ("key", "{}"), ("up", copy)]);
        let (d, id) = crate::testutil::doc_with_rect();
        let (mut s, p) = (Selection::default(), Default::default());
        s.add(id);
        let cx = cx(&d, &s, &p);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)).is_empty());
        let drag = t.pointer(&cx, &ev(PointerKind::Drag, 20.0, 20.0));
        assert_eq!(names(&drag), ["begin", "transform"]);
        let sent = |a: &Action| if let Action::Preview(_, v) = a { v.clone() } else { Value::Null };
        assert_eq!(sent(&drag[1]), json!({"matrix": [1.0, 0.0, 0.5, 1.0, 0.0, 0.0], "copy": false, "anchors": true, "keepBoxAngle": true}));
        let key = t.key(&cx, ToolKey::Up, Mods::default());
        assert_eq!((names(&key), &sent(&key[0])["objects"]), (vec!["preview"], &json!([])), "nothing is transformed");
        let up = t.pointer(&cx, &ev(PointerKind::Up, 20.0, 20.0));
        assert_eq!(names(&up), ["transform", "commit"]);
        assert_eq!(sent(&up[0]), json!({"matrix": [1.0, 0.0, 0.0, 1.0, 30.0, 0.0], "copy": true, "anchors": true}));
        assert!(!t.busy());
    }

    /// A selection that can't be transformed ends the gesture with the reason, however often, and
    /// doesn't stop the tool.
    #[test]
    fn a_selection_that_cannot_be_transformed_is_no_failure_of_the_plugin() {
        let turn = r#"{"transform":{"matrix":[1,0,0,1,5,0]}}"#;
        let mut t = answering("tools.refuses", transforming(), &[("down", "{}"), ("drag", turn), ("up", turn)]);
        let (d, id) = crate::testutil::doc_with_rect();
        let (none, mut s, p) = (Selection::default(), Selection::default(), Default::default());
        s.add(id);
        let mut locked = d.clone();
        locked.node_mut(id).unwrap().locked = true;
        let mut isolated = cx(&d, &s, &p);
        isolated.isolation = Some(NodeId(9999));
        let gesture = |t: &mut dyn Tool, press: &ToolContext, drag: &ToolContext| {
            t.pointer(press, &ev(PointerKind::Down, 1.0, 1.0));
            t.pointer(drag, &ev(PointerKind::Drag, 20.0, 20.0))
        };
        let (empty, held, plain) = (cx(&d, &none, &p), cx(&locked, &s, &p), cx(&d, &s, &p));
        for _ in 0..MAX_FAILURES {
            for (press, drag, says) in [
                (&empty, &empty, "Select the objects"),
                (&held, &held, "locked or hidden"),
                (&isolated, &isolated, "can't be edited"),
                (&plain, &empty, "The selection changed"),
            ] {
                let refused = gesture(t.as_mut(), press, drag);
                assert_eq!(names(&refused), ["status"], "{says}");
                assert!(status(&refused).contains(says), "{}", status(&refused));
                assert!(!t.busy());
            }
        }
        assert_eq!(names(&gesture(t.as_mut(), &plain, &plain)), ["begin", "transform"]);
    }

    /// With `doc.read` a gesture and a hover are told of the selection, the anchors of a path inside
    /// a selected group included, and a tool written for an earlier API level is not.
    #[test]
    fn a_tool_is_told_of_the_selection() {
        let mut d = Document::new(200.0, 200.0);
        let path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
        let child = Node::path(d.alloc_id(), path, Appearance::default());
        let (inside, group) = (child.id, d.alloc_id());
        d.insert(d.default_layer(), 0, Node::group(group, vec![Arc::new(child)])).unwrap();
        let ruler = d.add_ruler_guide(&Guide::new(true, 100.0));
        let (mut s, none, p) = (Selection::default(), Selection::default(), Default::default());
        let mut ruler_only = Selection::default();
        ruler_only.guides.push(ruler);
        s.add(group);
        let of = |v: &Value| (v["selection"]["count"].clone(), v["selection"]["anchors"].clone());
        let corner = (json!(1), json!([{"id": inside.0, "p": [10.0, 10.0]}]));
        install(&module::tool_keeping_input(&manifest("tools.told", hovering(&[]))));
        let mut t = PluginTool::new("tools.told", Map::new());
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Move, 12.0, 12.0));
        assert_eq!(of(&t.state.1), corner);
        let mut deselected = cx(&d, &none, &p);
        deselected.revision.1 += 1;
        t.pointer(&deselected, &ev(PointerKind::Move, 12.0, 12.0));
        assert_eq!(of(&t.state.1), (json!(0), json!([])), "read again after the selection changed");
        assert_eq!(t.state.1["selection"]["guides"], json!(0));
        let mut ruler_selected = cx(&d, &ruler_only, &p);
        ruler_selected.revision.1 = deselected.revision.1 + 1;
        t.pointer(&ruler_selected, &ev(PointerKind::Move, 12.0, 12.0));
        assert_eq!(
            t.state.1["selection"],
            json!({"count": 0, "guides": 1, "bounds": null, "objects": [], "objectsOmitted": false, "anchors": [], "anchorsOmitted": false})
        );
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 12.0, 12.0));
        assert_eq!(of(&t.state.1), corner);

        // Hiding the guides changes no revision, and the pointer stays where it is.
        let mut guides = d.clone();
        if let NodeKind::Path { guide, .. } = &mut guides.node_mut(inside).unwrap().kind {
            *guide = true;
        }
        let mut t = PluginTool::new("tools.told", Map::new());
        let mut view = cx(&guides, &s, &p);
        for (visible, told) in [(true, corner), (false, (json!(1), json!([])))] {
            view.guides_visible = visible;
            t.pointer(&view, &ev(PointerKind::Move, 12.0, 12.0));
            assert_eq!(of(&t.state.1), told, "guides visible: {visible}");
            let selection = &t.state.1["selection"];
            let objects = selection["objects"].as_array().unwrap();
            assert_eq!(objects.len(), 1 + usize::from(visible));
            if visible {
                assert_eq!(objects[1]["id"], json!(inside.0));
            }
            assert_eq!(selection["bounds"], json!([10.0, 10.0, 90.0, 90.0]));
        }

        install(&module::tool_keeping_input(&manifest("tools.told.not", json!({}))));
        let mut t = PluginTool::new("tools.told.not", Map::new());
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 12.0, 12.0));
        assert_eq!((t.state.1.get("selection"), t.state.1["objects"].as_array().map(Vec::len)), (None, Some(1)));
    }

    #[test]
    fn a_picked_anchor_on_a_selected_blends_key_is_measured_where_drawn() {
        let mut d = Document::new(400.0, 400.0);
        let key = d.alloc_id();
        let stored = Point::new(130.0, 100.0);
        let line = craft_geom::SubPath::polyline(&[Point::new(70.0, 100.0), stored], false);
        let turn = add_turned_blend_key(&mut d, Node::path(key, craft_geom::PathData::single(line), Appearance::default_art()));
        let mut s = Selection::default();
        s.add(d.parent_of(key).unwrap());
        s.add(key);
        s.anchors.insert(key, [(0, 1)].into());

        let id = "tools.told.blend.anchor";
        install(&module::tool_keeping_input(&manifest(id, transforming())));
        let mut t = PluginTool::new(id, Map::new());
        let at = turn * stored;
        t.pointer(&cx(&d, &s, &Default::default()), &ev(PointerKind::Down, at.x, at.y));
        let selection = &t.state.1["selection"];
        let anchors = selection["anchors"].as_array().unwrap();
        assert_eq!((anchors.len(), &anchors[0]["id"]), (1, &json!(key.0)));
        let told = Point::new(anchors[0]["p"][0].as_f64().unwrap(), anchors[0]["p"][1].as_f64().unwrap());
        assert!(told.distance(at) < 1e-6, "{told:?}");
        let right = selection["bounds"][2].as_f64().unwrap();
        let bottom = selection["bounds"][3].as_f64().unwrap();
        assert!(right < stored.x, "the stored anchor is outside the drawn box");
        assert!(bottom >= at.y - 1e-6, "the drawn anchor is inside the box");
    }

    /// A manifest's keys for a tool with `doc.read`, `ui.hover` and `more` permissions.
    fn hovering(more: &[&str]) -> Value {
        let permissions = [&["doc.read", "ui.tool", "ui.hover"][..], more].concat();
        json!({"api": vectorcraft_plugins::permissions::HOVER_API, "permissions": permissions})
    }

    /// With `ui.hover` the tool is told once of each place the pointer hovers over and once that it
    /// left, with what it kept, also from the click before, and the objects near the pointer.
    #[test]
    fn a_tool_follows_the_pointer_between_clicks() {
        let mut d = Document::new(200.0, 200.0);
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
        let node = Node::path(d.alloc_id(), square, Appearance::default());
        let id = d.insert(d.default_layer(), 0, node).unwrap();
        install(&module::tool_keeping_input(&manifest("tools.hovers", hovering(&[]))));
        let mut t = PluginTool::new("tools.hovers", Map::new());
        let (s, p) = (Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 12.0, 12.0)).is_empty() && !t.busy());
        let first = t.state.1.clone();
        let none = json!({"shift": false, "alt": false, "cmd": false});
        assert_eq!(first["event"], json!({"type": "hover", "pos": [12.0, 12.0], "modifiers": none, "tolerance": cx.pick_tol()}));
        assert_eq!((&first["state"], &first["objects"][0]["id"]), (&Value::Null, &json!(id.0)));
        t.pointer(&cx, &ev(PointerKind::Move, 12.0, 12.0));
        t.pointer(&cx, &PointerEvent { pressure: 0.3, ..ev(PointerKind::Move, 12.0, 12.0) });
        assert_eq!(t.state.1, first, "the same place isn't told twice, nor a pen's new pressure there");
        let shift = PointerEvent { mods: Mods { shift: true, ..Mods::default() }, ..ev(PointerKind::Move, 190.0, 190.0) };
        t.pointer(&cx, &shift);
        assert_eq!((&t.state.1["event"]["modifiers"]["shift"], &t.state.1["objects"]), (&json!(true), &json!([])), "far from the square");
        assert_eq!(t.state.1["state"], first);

        // During a gesture a move tells it nothing, and after it the first one does.
        t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
        t.pointer(&cx, &ev(PointerKind::Move, 60.0, 60.0));
        assert_eq!(t.state.1["event"]["type"], "down");
        t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0));
        t.pointer(&cx, &ev(PointerKind::Move, 50.0, 50.0));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["state"]["event"]["type"]), (&json!("hover"), &json!("up")));

        t.hover_ended(&cx);
        let left = t.state.1.clone();
        assert_eq!((&left["event"]["type"], &left["event"]["pos"]), (&json!("hoverEnd"), &json!([50.0, 50.0])));
        t.hover_ended(&cx);
        assert_eq!(t.state.1, left, "told once");
        t.pointer(&cx, &ev(PointerKind::Move, 50.0, 50.0));
        assert_eq!(t.state.1["event"]["type"], "hover", "back at the same place");
        t.set_option(PARAMS, &json!({}));
        t.pointer(&cx, &ev(PointerKind::Move, 50.0, 50.0));
        assert_eq!(t.state.1["state"]["event"]["type"], "hover", "its parameters may have changed");
    }

    /// The boxes of the objects are read again after the document changed, and a hover sees it as
    /// it is.
    #[test]
    fn a_hover_reads_the_document_as_it_is() {
        let mut d = Document::new(200.0, 200.0);
        install(&module::tool_keeping_input(&manifest("tools.hover.reads", hovering(&[]))));
        let mut t = PluginTool::new("tools.hover.reads", Map::new());
        let (s, p) = (Selection::default(), Default::default());
        t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Move, 12.0, 12.0));
        assert_eq!(t.state.1["objects"], json!([]));
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
        let node = Node::path(d.alloc_id(), square, Appearance::default());
        let id = d.insert(d.default_layer(), 0, node).unwrap();
        let mut changed = cx(&d, &s, &p);
        changed.revision.1 += 1;
        t.pointer(&changed, &ev(PointerKind::Move, 12.0, 12.0));
        assert_eq!(t.state.1["objects"][0]["id"], json!(id.0), "at the same place");
    }

    /// A hover at the same position and revision sees only the isolated group's paths after entering isolation.
    #[test]
    fn a_hover_reads_the_isolated_group() {
        let mut d = Document::new(100.0, 100.0);
        let path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
        let (inside, outside, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let child = Node::path(inside, path.clone(), Appearance::default());
        let layer = d.default_layer();
        d.insert(layer, 0, Node::group(group, vec![Arc::new(child)])).unwrap();
        d.insert(layer, 1, Node::path(outside, path, Appearance::default())).unwrap();
        let id = "tools.hover.isolation";
        install(&module::tool_keeping_input(&manifest(id, hovering(&[]))));
        let mut t = PluginTool::new(id, Map::new());
        let (s, p) = (Selection::default(), Default::default());
        let mut cx = cx(&d, &s, &p);
        let at = ev(PointerKind::Move, 12.0, 12.0);
        t.pointer(&cx, &at);
        assert_eq!(t.state.1["objects"].as_array().unwrap().len(), 2);
        cx.isolation = Some(group);
        t.pointer(&cx, &at);
        let objects = t.state.1["objects"].as_array().unwrap();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0]["id"], json!(inside.0));
    }

    /// A hover shows guides until the next answer. The last one, as the pointer leaves, clears them
    /// for a tool that returns none. A tool without `ui.hover` is told of neither.
    #[test]
    fn a_hover_shows_guides_only() {
        let guide = r#"{"guides":[{"points":[[0,0],[5,5]],"dashed":true}]}"#;
        let answers = [("down", "{}"), ("up", "{}"), ("hover", guide), ("hoverEnd", "{}")];
        let mut t = answering("tools.hover.guides", hovering(&[]), &answers);
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 40.0, 40.0)).is_empty());
        assert!(matches!(t.overlays(&cx).as_slice(), [Overlay::Path { dashed: true, .. }]));
        t.pointer(&cx, &ev(PointerKind::Down, 40.0, 40.0));
        assert!(t.overlays(&cx).is_empty(), "the press answered without guides");
        t.pointer(&cx, &ev(PointerKind::Up, 40.0, 40.0));
        t.pointer(&cx, &ev(PointerKind::Move, 40.0, 40.0));
        assert_eq!(t.overlays(&cx).len(), 1);
        t.hover_ended(&cx);
        assert!(t.overlays(&cx).is_empty());

        let mut deaf = answering("tools.hover.deaf", json!({}), &answers);
        deaf.pointer(&cx, &ev(PointerKind::Move, 40.0, 40.0));
        assert!(deaf.overlays(&cx).is_empty());
    }

    /// Hover events that fail say nothing until the third in a row stops the tool, count together
    /// with failed gestures, and keep what the tool kept until then.
    #[test]
    fn failed_hovers_stop_the_tool_with_one_message() {
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let answers = [("down", r#"{"state":{"pivot":1}}"#), ("up", "{}"), ("hover", drawn.as_str()), ("hoverEnd", "")];
        install(&module::tool(&manifest("tools.hover.fails", hovering(&["doc.write"])), &answers));
        let mut t = PluginTool::new("tools.hover.fails", Map::new());
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0));
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 2.0, 2.0)).is_empty(), "objects are refused, silently");
        assert_eq!(t.state.1, json!({"pivot": 1}));
        t.hover_ended(&cx);
        let third = t.pointer(&cx, &ev(PointerKind::Move, 3.0, 3.0));
        assert_eq!(names(&third), ["status"]);
        let said = status(&third);
        assert!(said.starts_with("Ray: ") && said.contains("with no button held") && said.ends_with(STOPPED_SUFFIX), "{said}");
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 4.0, 4.0)).is_empty(), "it isn't run again");
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 4.0, 4.0))), ["status"]);
        t.chosen_again(&cx);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 4.0, 4.0)).is_empty() && t.busy());

        // Two failed gestures and a failed hover, with a hover that works between them.
        let answers = [("down", ""), ("hover", "{}"), ("hoverEnd", "")];
        let mut t = answering("tools.hover.mixed", hovering(&[]), &answers);
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), ["status"]);
            assert!(t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0)).is_empty());
        }
        t.hover_ended(&cx);
        let back = t.pointer(&cx, &ev(PointerKind::Move, 2.0, 2.0));
        assert!(status(&back).starts_with("Ray: "), "why it stopped shows when the pointer is back: {}", status(&back));
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 3.0, 3.0)).is_empty(), "once");
        assert_eq!(status(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), STOPPED);
        t.chosen_again(&cx);
        for _ in 0..MAX_FAILURES - 1 {
            t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        }
        t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0));
        t.hover_ended(&cx);
        let pressed = t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert!(status(&pressed).starts_with("Ray: ") && !t.busy(), "a press shows it too: {}", status(&pressed));
        assert_eq!(status(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0))), STOPPED, "once");
    }

    /// A hover event or a gesture that succeeds takes back the hover events that failed before it.
    #[test]
    fn a_success_takes_back_the_failed_hovers() {
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        let guide = r#"{"guides":[{"points":[[0,0],[5,5]]}]}"#;
        let mut t = answering("tools.hover.recovers", hovering(&[]), &[("hover", guide), ("hoverEnd", "")]);
        for _ in 0..=MAX_FAILURES {
            assert!(t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0)).is_empty());
            assert_eq!(t.overlays(&cx).len(), 1, "it still runs");
            t.hover_ended(&cx);
        }
        let mut t = answering("tools.hover.clicks", hovering(&[]), &[("down", "{}"), ("up", "{}"), ("hover", "")]);
        let fail = |t: &mut Box<dyn Tool>, x: u32| t.pointer(&cx, &ev(PointerKind::Move, f64::from(x), 1.0));
        assert!((1..MAX_FAILURES).all(|x| fail(&mut t, x).is_empty()));
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0));
        assert!((1..MAX_FAILURES).all(|x| fail(&mut t, x).is_empty()), "the click started the count again");
        assert_eq!(names(&fail(&mut t, MAX_FAILURES)), ["status"]);
    }

    /// What a hover end leaves after the stopped tool is chosen again belongs to the document, so the next press gets it.
    #[test]
    fn a_hover_end_of_a_restarted_tool_keeps_its_state_for_the_press() {
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let mut cx = cx(&d, &s, &p);
        cx.revision.0 = 7;
        let id = "tools.hover.restarted";
        let left = json!({"left": true});
        install(&module::tool(&manifest(id, hovering(&[])), &[("hover", ""), ("hoverEnd", r#"{"state":{"left":true}}"#), ("down", "{}")]));
        let mut t = PluginTool::new(id, Map::new());
        for x in 1..=MAX_FAILURES {
            t.pointer(&cx, &ev(PointerKind::Move, f64::from(x), 1.0));
        }
        assert!(t.stopped());
        t.chosen_again(&cx);
        t.hover_ended(&cx);
        assert_eq!(t.state, (7, left.clone()));
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(t.state, (7, left), "the press keeps it");
    }

    /// A refused release restores prior hover failures and defers the stop message.
    #[test]
    fn a_refused_release_keeps_hover_failures_separate() {
        use vectorcraft_plugins::steady::{EVENT_WALL_TIME_MS, with_time_passed};

        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        let guide = r#"{"guides":[{"points":[[0,0],[5,5]]}]}"#;
        let drawn = format!(r#"{{"objects":[{SQUARE}]}}"#);
        let answers = [("hover", guide), ("down", "{}"), ("up", drawn.as_str())];
        let id = "tools.hover.refused";
        install(&module::tool(&manifest(id, hovering(&["doc.write"])), &answers));
        let mut t = PluginTool::new(id, Map::new());
        let fail = |t: &mut PluginTool, x| with_time_passed(EVENT_WALL_TIME_MS, || t.pointer(&cx, &ev(PointerKind::Move, x, 1.0)));
        assert!(fail(&mut t, 1.0).is_empty());
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0))), ["begin", "preview", "commit"]);
        t.notify(&cx, REFUSED);
        assert_eq!((t.failures, t.hover_failures), (1, 1));
        t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0));
        assert_eq!(t.overlays(&cx).len(), 1, "the hover succeeded");
        assert!(fail(&mut t, 2.0).is_empty());
        assert!(status(&fail(&mut t, 3.0)).ends_with(STOPPED_SUFFIX));

        t.chosen_again(&cx);
        for x in 1..MAX_FAILURES {
            assert!(fail(&mut t, f64::from(x)).is_empty());
        }
        t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0));
        assert_eq!(names(&t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0))), ["begin", "preview", "commit"]);
        t.notify(&cx, REFUSED);
        assert_eq!(status(&t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0))), STOPPED);
        assert!(t.pointer(&cx, &ev(PointerKind::Move, 2.0, 1.0)).is_empty());
    }

    /// A hover end clears guides after a change of document or the plug-in's removal or replacement.
    #[test]
    fn a_hover_end_skips_a_removed_or_replaced_plugin_or_another_document() {
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let at = ev(PointerKind::Move, 1.0, 1.0);
        let guide = r#"{"guides":[{"points":[[0,0],[5,5]]}]}"#;
        let end = r#"{"guides":[{"points":[[0,0],[9,9]]}],"state":"hoverEnd ran"}"#;
        let id = "tools.hover.changed";
        let m = manifest(id, hovering(&[]));
        let fixture = module::tool(&m, &[("hover", guide), ("hoverEnd", end)]);
        install(&fixture);
        let mut t = PluginTool::new(id, Map::new());
        let original = cx(&d, &s, &p);
        t.pointer(&original, &at);
        assert_eq!(t.guides.len(), 1);

        let other_doc = Document::new(100.0, 100.0);
        let mut other = cx(&other_doc, &s, &p);
        other.revision.0 += 1;
        t.hover_ended(&other);
        assert!(t.guides.is_empty() && t.state.1.is_null(), "the document changed");

        t.pointer(&original, &at);
        assert_eq!(t.guides.len(), 1);
        install(&module::tool(&m, &[("hoverEnd", end)]));
        t.hover_ended(&original);
        assert!(t.guides.is_empty() && t.state.1.is_null(), "the plug-in was replaced");

        install(&fixture);
        t.pointer(&original, &at);
        assert_eq!(t.guides.len(), 1);
        assert!(registry::remove(id));
        t.hover_ended(&original);
        assert!(t.guides.is_empty(), "the plug-in was removed");
    }

    /// A press that goes to another tool and a plug-in that was replaced leave no hover guide.
    #[test]
    fn a_hover_guide_goes_with_the_press_elsewhere_and_the_plugin() {
        let (d, s, p) = (Document::new(100.0, 100.0), Selection::default(), Default::default());
        let cx = cx(&d, &s, &p);
        let answers = [("hover", r#"{"guides":[{"points":[[0,0],[5,5]]}]}"#)];
        let mut t = answering("tools.hover.goes", hovering(&[]), &answers);
        t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0));
        assert_eq!(t.overlays(&cx).len(), 1);
        t.press_elsewhere();
        assert!(t.overlays(&cx).is_empty());
        t.pointer(&cx, &ev(PointerKind::Move, 1.0, 1.0));
        assert_eq!(t.overlays(&cx).len(), 1, "the same place is told again");
        install(&module::tool(&manifest("tools.hover.goes", json!({})), &answers));
        assert!(t.overlays(&cx).is_empty());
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
        works(&t.pointer(&cx, &ev(PointerKind::Down, 5.0, 5.0)));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["state"]), (&json!("down"), &Value::Null));
        works(&t.pointer(&cx, &ev(PointerKind::Drag, 5.0, 6.0)));
        assert_eq!(t.state.1["event"]["moved"], json!(false), "within the tolerance");
        works(&t.pointer(&cx, &ev(PointerKind::Drag, 5.0, 30.0)));
        let before = t.state.1.clone();
        assert_eq!(before["event"]["moved"], json!(true));
        works(&t.pointer(&cx, &ev(PointerKind::Drag, 5.0, 30.0)));
        assert_eq!(t.state.1, before, "the same event isn't sent twice");
        let shift = PointerEvent { mods: Mods { shift: true, ..Mods::default() }, ..ev(PointerKind::Drag, 5.0, 30.0) };
        works(&t.pointer(&cx, &shift));
        assert_eq!((&t.state.1["event"]["modifiers"]["shift"], &t.state.1["state"]), (&json!(true), &before));
        assert!(t.claims_key(&cx, ToolKey::Up) && t.claims_key(&cx, ToolKey::Escape) && !t.claims_key(&cx, ToolKey::Tab));
        works(&t.key(&cx, ToolKey::Up, Mods::default()));
        works(&t.key(&cx, ToolKey::Left, Mods::default()));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["event"]["steps"]), (&json!("key"), &json!([-1, 1])));
        works(&t.pointer(&cx, &ev(PointerKind::Up, 5.0, 30.0)));
        assert_eq!(t.state.1["event"]["steps"], json!([-1, 1]), "the steps count from the press");
        assert!(!t.claims_key(&cx, ToolKey::Up), "the arrows nudge again");
        works(&t.pointer(&cx, &ev(PointerKind::DoubleClick, 5.0, 30.0)));
        assert_eq!((&t.state.1["event"]["type"], &t.state.1["event"]["steps"]), (&json!("doubleClick"), &json!([0, 0])));
        assert!(!t.busy());
        let kept = t.state.1.clone();
        let cmd = PointerEvent { mods: Mods { cmd: true, ..Mods::default() }, ..ev(PointerKind::DoubleClick, 9.0, 9.0) };
        t.pointer(&cx, &cmd);
        assert_eq!(t.state.1, kept, "a double-click with Cmd is a selection tool's");
        works(&t.pointer(&cx, &ev(PointerKind::Down, 5.0, 5.0)));
        works(&t.key(&cx, ToolKey::Escape, Mods::default()));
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
        works(&t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 1.0, 1.0)));
        assert_eq!(t.state.1["objects"][0]["selected"], picked);
        // The selection the preview leaves is not the one the gesture began with.
        works(&t.pointer(&cx(&d, &whole, &p), &ev(PointerKind::Drag, 9.0, 9.0)));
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
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), [Action::Cancel]);
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, 9.0, 9.0)).is_empty() && t.pointer(&cx, &ev(PointerKind::Up, 9.0, 9.0)).is_empty());
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
        assert_eq!(t.deactivate(&cx), [Action::Cancel]);
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
        t.history_moved();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 9.0, 9.0)), [Action::Cancel]);
        // Another document.
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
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
            assert_eq!(status(&failed).ends_with(STOPPED_SUFFIX), n == MAX_FAILURES);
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
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
        works(&t.pointer(&cx, &ev(PointerKind::Up, 1.0, 1.0)));
        assert_eq!(t.state.1, json!({"old": 1}));
        install(&module::tool_keeping_input(&manifest("tools.replaced", json!({}))));
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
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
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
        answering("tools.gone", json!({}), &answers);
        let replaced = t.pointer(&cx, &ev(PointerKind::Drag, 9.0, 9.0));
        assert!(names(&replaced) == ["cancel", "status"] && status(&replaced).contains("was replaced"), "{replaced:?}");
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
        answering("tools.gone", json!({}), &answers);
        let still = t.pointer(&cx, &ev(PointerKind::Drag, 1.0, 1.0));
        assert!(names(&still) == ["cancel", "status"] && status(&still).contains("was replaced"), "the pointer didn't move: {still:?}");
        works(&t.pointer(&cx, &ev(PointerKind::Down, 1.0, 1.0)));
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

    /// A tool that draws its own icon has its id as the icon's name, and the named icon again once
    /// a version without the drawing takes its place.
    #[test]
    fn a_tool_with_its_own_icon_names_it_after_itself() {
        let svg = r#"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="teal"/></svg>"#;
        let icon = || crate::tool_info("plugin.tools.drawn").unwrap().icon;
        answering("tools.drawn", json!({"icon": "star", "iconSvg": svg}), &[("down", "{}")]);
        assert_eq!(icon(), "plugin.tools.drawn");
        answering("tools.drawn", json!({"icon": "star"}), &[("down", "{}")]);
        assert_eq!(icon(), "star");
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
