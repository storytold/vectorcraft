//! Action Studio panel: the commands the active document records as they run
//! ([`vectorcraft_doc::ActionStudio`]), as a list of entries and groups that can be renamed,
//! rearranged, locked and played back. Everything the list holds lives with the session;
//! the panel runs the `actionStudio.*` commands for its changes and reads the list back from
//! the document's state. Playback Options are the Actions panel's, shared: the settings
//! menu opens that same dialog, and stepped playback follows it.

use std::borrow::Cow;

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, EditEvent, IconId, ItemSource, Selection};
use craft::keymap::CommandRef;
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Props as _, ReorderRule, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, ToggleColumn,
    request_rename,
};
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::Label;
use craft::ui::sections::{FooterAction, FooterBar};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{ActionStudio, LiveNode, Lock};

use crate::VectorcraftApp;
use crate::panels::actions::PlaybackSpeed;

/// The panel's id in the dock and the Window menu.
pub const ID: &str = "actionStudio";

const PAUSE: ColumnKey = ColumnKey::new("pause");
const NAME: ColumnKey = ColumnKey::new("name");

/// The Action Studio panel's session state, which is not saved.
#[derive(Clone, Debug, Default)]
pub struct ActionStudioUi {
    /// The document version `(uid, reverts)` the selection and playback belong to: entry
    /// ids restart at 1 in each document and reverting resets the list, so both are dropped
    /// when another document comes to the front or the active document reverts.
    pub doc: Option<(u64, u64)>,
    /// The selected entry or group.
    pub selection: Selection<u64>,
    /// A group playback stepping through its entries, one at a time.
    pub playing: Option<LivePlaying>,
}

/// A stepped playback in progress: the document version `(uid, reverts)` it plays in, the
/// entries still to play and when the next one runs (seconds on the egui clock).
/// `pause_pending` marks that a step just ran: the pause before the next step starts in
/// the following frame, as ordinary Actions start theirs, so a slow step does not shorten it.
#[derive(Clone, Debug)]
pub struct LivePlaying {
    pub document: (u64, u64),
    pub entries: Vec<u64>,
    pub next: usize,
    pub due: f64,
    pub pause_pending: bool,
}

/// One shown row of the list: an entry, or a group with its children under it.
#[derive(Clone, Debug)]
struct Row {
    key: u64,
    depth: usize,
    group: bool,
    open: bool,
    name: String,
    detail: String,
    lock: Lock,
    pause: bool,
}

impl Row {
    fn entry(&self) -> bool {
        !self.group
    }
}

/// The shown rows as the list's source: groups report their children and open state, the
/// pause column reports an entry's ticked field.
struct Rows<'a> {
    rows: &'a [Row],
}

impl DisplayOrder<u64> for Rows<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, at: usize) -> u64 {
        self.rows[at].key
    }
    fn depth(&self, at: usize) -> usize {
        self.rows[at].depth
    }
    fn has_children(&self, at: usize) -> bool {
        self.rows[at].group
    }
    fn open(&self, at: usize) -> bool {
        self.rows[at].open
    }
    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        Some(self.rows[at].name.as_str().into())
    }
}

impl ItemSource<u64> for Rows<'_> {
    fn toggled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == PAUSE && self.rows[at].pause
    }
    fn toggle_enabled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == PAUSE && self.rows[at].entry()
    }
}

/// The rows the list shows for `live`: each group, then its children unless it is collapsed.
fn flatten(live: &ActionStudio) -> Vec<Row> {
    let mut rows = Vec::new();
    for node in &live.nodes {
        match node {
            LiveNode::Entry(e) => rows.push(Row {
                key: e.id,
                depth: 0,
                group: false,
                open: false,
                name: e.name.clone(),
                detail: entry_detail(&e.command, &e.params, &e.hotkey, e.lock),
                lock: e.lock,
                pause: e.pause_type,
            }),
            LiveNode::Group(g) => {
                rows.push(Row {
                    key: g.id,
                    depth: 0,
                    group: true,
                    open: !g.collapsed,
                    name: g.name.clone(),
                    detail: group_detail(g.children.len(), &g.hotkey, g.lock),
                    lock: g.lock,
                    pause: false,
                });
                if !g.collapsed {
                    for e in &g.children {
                        rows.push(Row {
                            key: e.id,
                            depth: 1,
                            group: false,
                            open: false,
                            name: e.name.clone(),
                            detail: entry_detail(&e.command, &e.params, &e.hotkey, e.lock),
                            lock: e.lock,
                            pause: e.pause_type,
                        });
                    }
                }
            }
        }
    }
    rows
}

fn child_count(n: &usize) -> String {
    crate::i18n::fmt(tl!("{n} entries"), &[("n", &n.to_string())])
}

fn lock_detail(lock: Lock) -> Option<&'static str> {
    match lock {
        Lock::None => None,
        Lock::History => Some(tl!("history lock")),
        Lock::Full => Some(tl!("lock")),
    }
}

/// The bracketed extras a row shows after its name on the same line: a fill or stroke
/// colour as a six-character hex code, or the kind of a matrix transform, then the
/// hotkey and the lock. Empty when the entry has none of those.
fn entry_detail(command: &str, params: &serde_json::Value, hotkey: &Option<String>, lock: Lock) -> String {
    let mut parts = Vec::new();
    if let Some(hex) = color_detail(command, params).or_else(|| transform_kind(command, params)) {
        parts.push(hex);
    }
    if let Some(key) = hotkey.as_deref() {
        parts.push(key.to_string());
    }
    if let Some(lock_text) = lock_detail(lock) {
        parts.push(lock_text.to_string());
    }
    if parts.is_empty() { String::new() } else { format!("[{}]", parts.join(" · ")) }
}

/// A fill or stroke colour as `#rrggbb`, from a hex string or an RGB triple (either
/// range the commands take). Other colour models have no six-character hex to show.
fn color_detail(command: &str, params: &serde_json::Value) -> Option<String> {
    if !matches!(command, "paint.setFill" | "paint.setStroke") {
        return None;
    }
    match params.get("color")? {
        serde_json::Value::String(s) if s.len() == 7 && s.starts_with('#') => Some(s.clone()),
        serde_json::Value::Array(items) if items.len() == 3 => {
            let mut rgb = [0u8; 3];
            for (i, item) in items.iter().enumerate() {
                let v = item.as_f64()?;
                rgb[i] = if v <= 1.0 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 } else { v.clamp(0.0, 255.0) as u8 };
            }
            Some(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]))
        }
        _ => None,
    }
}

/// The kind of an `object.transform` matrix: moves, rotations, scales and reflections
/// name themselves; anything else stays a plain transform.
fn transform_kind(command: &str, params: &serde_json::Value) -> Option<String> {
    if command != "object.transform" {
        return None;
    }
    let matrix: Vec<f64> = params.get("matrix")?.as_array()?.iter().filter_map(serde_json::Value::as_f64).collect();
    let [a, b, c, d, _, _] = matrix[..] else { return None };
    let close = |x: f64, y: f64| (x - y).abs() < 1e-9;
    if close(b, 0.0) && close(c, 0.0) {
        return Some(if close(a, 1.0) && close(d, 1.0) { tl!("Move") } else { tl!("Scale") }.to_string());
    }
    if close(a, d) && close(b, -c) && close(a * a + b * b, 1.0) {
        return Some(tl!("Rotate").to_string());
    }
    if a * d - b * c < 0.0 {
        return Some(tl!("Reflect").to_string());
    }
    None
}

fn group_detail(count: usize, hotkey: &Option<String>, lock: Lock) -> String {
    let mut parts = vec![child_count(&count)];
    if let Some(key) = hotkey.as_deref() {
        parts.push(key.to_string());
    }
    if let Some(lock_text) = lock_detail(lock) {
        parts.push(lock_text.to_string());
    }
    format!("[{}]", parts.join(" · "))
}

/// What a row's menu or the footer asked for, run after the list's pass.
enum Act {
    Play(u64),
    Delete(u64),
    Lock(u64, Lock),
    Hotkey(u64, Option<String>),
    Save(u64),
}

/// Draws the panel and runs what the user did in it.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(doc_key) = app.session.active().map(|st| (st.uid, st.reverts)) else {
        super::empty_state(ui, ID, tl!("No document"), tl!("Open a document to see its Action Studio list."));
        return;
    };
    let document = doc_key.0;
    // Entry ids restart at 1 per document and revert resets the list: a selection or
    // playback from another document or version would act on the wrong entries.
    if app.ui.action_studio_ui.doc != Some(doc_key) {
        app.ui.action_studio_ui.doc = Some(doc_key);
        app.ui.action_studio_ui.selection = Selection::default();
        app.ui.action_studio_ui.playing = None;
    }
    let now = ui.ctx().input(|i| i.time);
    advance_playback(app, ui, now);
    // A stepped command may have switched, closed, or reverted the active document.
    let Some(live) = app.session.active().filter(|st| (st.uid, st.reverts) == doc_key).map(|st| st.action_studio.clone()) else {
        app.ui.action_studio_ui.doc = app.session.active().map(|st| (st.uid, st.reverts));
        app.ui.action_studio_ui.selection = Selection::default();
        app.ui.action_studio_ui.playing = None;
        return;
    };
    let rows = flatten(&live);
    let mut selection = std::mem::take(&mut app.ui.action_studio_ui.selection);
    let mut acts: Vec<Act> = Vec::new();
    let mut pending: Vec<(&'static str, Value)> = Vec::new();
    let mut footer_pick = None;
    let mut menu_row = None;
    let mut rename_row = None;
    let picked = selection.lead;
    let selected = ordered_selection(&rows, &selection);
    Stack::new()
        .fill()
        .footer(|ui, _| {
            let footer = FooterBar::actions([
                FooterAction::new(IconId::new("x"), tl!("Clear Action Studio List")),
                FooterAction::new(IconId::new("save"), tl!("Save Selected as Action")).enabled(picked.is_some()),
                if live.recording_paused {
                    FooterAction::new(IconId::new("circle"), tl!("Resume Recording"))
                } else {
                    FooterAction::new(IconId::new("pause"), tl!("Pause Recording"))
                },
                FooterAction::new(IconId::new("lock"), tl!("Lock Selected Entry")).enabled(picked.is_some()),
                FooterAction::new(IconId::new("play"), tl!("Play Selected Entry or Group")).enabled(!selected.is_empty()),
            ])
            .show_footer(ui);
            if !ui.is_sizing_pass() {
                footer_pick = footer.picked;
            }
        })
        .show(ui, |ui, _| {
            let columns =
                vec![ColumnSpec::toggle(PAUSE, Label::Empty, ToggleColumn::default()), ColumnSpec::new(NAME, Label::Empty, ColumnWidth::fill(1.0))];
            // Locked rows can be played and renamed but not dragged.
            let drag_locked: std::collections::HashSet<u64> = rows.iter().filter(|r| r.lock != Lock::None).map(|r| r.key).collect();
            let list = List::<u64>::new(tl!("Action Studio"))
                .id(ui.scope_id().with(("action-studio-rows", document)))
                .tree(true)
                .columns(columns)
                .select(SelectMode::Multi)
                .deletable(true)
                .row_menu()
                .rename(true)
                .can_drag(move |key: &u64| !drag_locked.contains(key))
                .reorder(ReorderRule::new().into_groups())
                .selection(Bind::bound(&mut selection))
                .sizing(Sizing::Fill);
            let out = list.show_items(ui, &Rows { rows: &rows }, &mut |key, icx| {
                let row = &rows[icx.at];
                let mut item = ListRow::new(row.name.clone()).depth(row.depth).cells(icx.cells()).state(icx.row.clone()).striped(icx.at % 2 == 1);
                if row.group {
                    item = item.group(icx.row.open);
                }
                match row.lock {
                    Lock::None => {}
                    Lock::History => item = item.icon(IconId::new("lock-open").into()),
                    Lock::Full => item = item.icon(IconId::new("lock").into()),
                }
                if !row.detail.is_empty() {
                    item = item.detail(row.detail.clone()).detail_after();
                }
                let _ = key;
                item
            });
            if ui.is_sizing_pass() {
                return;
            }
            if let Some(request) = out.menu.as_ref() {
                menu_row = Some(request.key);
            }
            for event in &out.events {
                match event {
                    CollectionEvent::Toggle(edit) => {
                        if let Some(after) = edit.value() {
                            pending.push(("actionStudio.setPauseType", json!({ "id": after.key, "paused": after.on })));
                        }
                    }
                    CollectionEvent::Open(change) => {
                        pending.push(("actionStudio.setCollapsed", json!({ "id": change.key, "collapsed": !change.open })));
                    }
                    CollectionEvent::Rename(EditEvent::Commit { after, .. } | EditEvent::Set { after, .. }) => {
                        pending.push(("actionStudio.rename", json!({ "id": after.key, "name": after.name })));
                    }
                    CollectionEvent::Rename(_) => {}
                    CollectionEvent::Delete(keys) => {
                        for key in keys {
                            acts.push(Act::Delete(*key));
                        }
                    }
                    CollectionEvent::Activate(key) => acts.push(Act::Play(*key)),
                    CollectionEvent::Reorder(edit) => {
                        if let Some(mv) = edit.value() {
                            pending.extend(move_commands(&live, &rows, mv));
                        }
                    }
                    _ => {}
                }
            }
            if let Some(key) = menu_row {
                let row = rows.iter().find(|r| r.key == key);
                let locked = row.is_some_and(|r| r.lock != Lock::None);
                let shown = Menu::context(tl!("Action Studio"), &out.response).show(ui, |ui, _| {
                    if MenuItem::new(tl!("Play")).show(ui).ran {
                        acts.push(Act::Play(key));
                    }
                    if MenuItem::new(tl!("Rename")).show(ui).ran {
                        rename_row = Some(key);
                    }
                    if MenuItem::new(tl!("Save as Action…")).show(ui).ran {
                        acts.push(Act::Save(key));
                    }
                    let _ = Menu::submenu_row(ui, tl!("Function Key"), |ui, _| {
                        if MenuItem::new(tl!("None")).show(ui).ran {
                            acts.push(Act::Hotkey(key, None));
                        }
                        for n in 2..=12 {
                            if MenuItem::new(format!("F{n}")).show(ui).ran {
                                acts.push(Act::Hotkey(key, Some(format!("F{n}"))));
                            }
                        }
                    });
                    if MenuItem::new(tl!("Delete")).enabled(!locked).show(ui).ran {
                        acts.push(Act::Delete(key));
                    }
                });
                let _ = shown;
            }
            if let Some(key) = rename_row {
                request_rename(ui.ctx(), out.response.id, &key);
            }
        });
    app.ui.action_studio_ui.selection = selection;
    for (command, params) in pending {
        let _ = app.run(command, params);
    }
    // Hotkeys play their entry or group while the panel is open and no text field takes
    // the keys. Require unmodified function keys and stop at the first match so
    // shortcuts like Shift+F5 / Cmd+F5 never fire a hotkey and duplicates never double-run.
    if !ui.ctx().egui_wants_keyboard_input() {
        'hotkeys: for node in &live.nodes {
            let keyed: Vec<(u64, &Option<String>)> = match node {
                LiveNode::Entry(e) => vec![(e.id, &e.hotkey)],
                LiveNode::Group(g) => std::iter::once((g.id, &g.hotkey)).chain(g.children.iter().map(|e| (e.id, &e.hotkey))).collect(),
            };
            for (id, hotkey) in keyed {
                if let Some(hotkey) = hotkey
                    && let Some(key) = fkey(hotkey)
                    && ui.ctx().input(|i| {
                        i.modifiers.is_none()
                            && i.events.iter().any(|e| {
                                matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers, .. } if *k == key && modifiers.is_none())
                            })
                    })
                {
                    acts.push(Act::Play(id));
                    break 'hotkeys;
                }
            }
        }
    }
    match footer_pick {
        Some(0) => {
            let _ = app.run("actionStudio.clear", json!({}));
        }
        Some(1) => {
            if let Some(id) = picked {
                acts.push(Act::Save(id));
            }
        }
        Some(2) => {
            let _ = app.run("actionStudio.setRecording", json!({ "paused": !live.recording_paused }));
        }
        Some(3) => {
            if let Some(id) = picked
                && let Some(row) = rows.iter().find(|r| r.key == id)
            {
                let next = if row.lock == Lock::Full { Lock::None } else { Lock::Full };
                acts.push(Act::Lock(id, next));
            }
        }
        Some(4) => {
            play_all(app, &live, &selected);
        }
        _ => {}
    }
    for act in acts {
        match act {
            Act::Play(id) => play(app, &live, id),
            Act::Delete(id) => {
                let _ = app.run("actionStudio.delete", json!({ "id": id }));
            }
            Act::Lock(id, lock) => {
                let _ = app.run("actionStudio.setLock", json!({ "id": id, "lock": lock_name(lock) }));
            }
            Act::Hotkey(id, hotkey) => {
                let _ = app.run("actionStudio.setHotkey", json!({ "id": id, "hotkey": hotkey }));
            }
            Act::Save(id) => save_as_action(app, id),
        }
    }
}

/// The commands a drag the list reported runs: into a group, onto an entry (grouping the
/// pair), or to a place at a level.
fn move_commands(live: &ActionStudio, rows: &[Row], mv: &craft::ui::contract::ReorderMove<u64>) -> Vec<(&'static str, Value)> {
    if mv.copy || mv.keys.is_empty() {
        return Vec::new();
    }
    mv.keys
        .iter()
        .map(|key| match mv.parent {
            // Dropped into a group, or onto an entry (which groups the pair).
            Some(parent) if live.find_group(parent).is_some() => {
                ("actionStudio.move", json!({ "id": key, "parent": parent, "index": child_index_at(live, rows, mv, parent) }))
            }
            Some(target) => ("actionStudio.group", json!({ "id": key, "target": target })),
            None => {
                let (parent, index) = place_at(rows, mv);
                ("actionStudio.move", json!({ "id": key, "parent": parent, "index": index }))
            }
        })
        .collect()
}

/// The child index in group `parent` that a drop at `mv.to` (a display position in the order
/// without the dragged rows) names. Dropping into a collapsed group appends to its children.
fn child_index_at(live: &ActionStudio, rows: &[Row], mv: &craft::ui::contract::ReorderMove<u64>, parent: u64) -> usize {
    if let Some(group) = live.find_group(parent)
        && group.collapsed
    {
        return group.children.len();
    }
    let dragged: Vec<u64> = mv.keys.clone();
    let mut index = 0;
    let mut in_group = false;
    let mut position = 0;
    for row in rows {
        if dragged.contains(&row.key) {
            continue;
        }
        if position >= mv.to {
            break;
        }
        position += 1;
        if row.group {
            in_group = row.key == parent;
        } else if in_group && row.depth == 1 {
            index += 1;
        }
    }
    index
}

/// The (parent group, index at that level) a drop at the top level names.
fn place_at(rows: &[Row], mv: &craft::ui::contract::ReorderMove<u64>) -> (Option<u64>, usize) {
    let dragged: Vec<u64> = mv.keys.clone();
    let remaining: Vec<&Row> = rows.iter().filter(|r| !dragged.contains(&r.key)).collect();
    let at = mv.to.min(remaining.len());
    // Walk to the landing place: `top` counts the top-level rows before it, and `group` with
    // `child` counts the children of the group the landing row sits among, if any.
    let (mut top, mut group, mut child) = (0, None, 0);
    for row in &remaining[..at] {
        if row.depth == 0 {
            top += 1;
            group = if row.group { Some(row.key) } else { None };
            child = 0;
        } else {
            child += 1;
        }
    }
    if at < remaining.len()
        && remaining[at].depth == 1
        && let Some(group) = group
    {
        return (Some(group), child);
    }
    (None, top)
}

/// The selected rows' ids in list order, without the children of a selected group
/// (the group's play already runs them).
fn ordered_selection(rows: &[Row], selection: &Selection<u64>) -> Vec<u64> {
    let mut out = Vec::new();
    let mut skip_below: Option<usize> = None;
    for row in rows {
        if let Some(depth) = skip_below {
            if row.depth > depth {
                continue;
            }
            skip_below = None;
        }
        if selection.contains(&row.key) {
            out.push(row.key);
            if row.group {
                skip_below = Some(row.depth);
            }
        }
    }
    out
}

/// Play an entry or a group: at once with Accelerated, stepped with the other speeds.
fn play(app: &mut VectorcraftApp, live: &ActionStudio, id: u64) {
    match app.ui.action_playback.speed {
        PlaybackSpeed::Accelerated => {
            if let Err(e) = app.run("actionStudio.play", json!({ "id": id })) {
                app.status(e);
            }
        }
        _ => {
            let entries: Vec<u64> = if live.find_entry(id).is_some() {
                vec![id]
            } else if let Some(group) = live.find_group(id) {
                group.children.iter().map(|e| e.id).collect()
            } else {
                return;
            };
            let Some(document) = app.session.active().map(|st| (st.uid, st.reverts)) else { return };
            if entries.is_empty() {
                return;
            }
            app.ui.action_studio_ui.playing = Some(LivePlaying { document, entries, next: 0, due: 0.0, pause_pending: false });
        }
    }
}

/// Play the selected entries and groups one by one in list order: each at once with
/// Accelerated, their steps queued back to back with the other speeds.
fn play_all(app: &mut VectorcraftApp, live: &ActionStudio, ids: &[u64]) {
    match app.ui.action_playback.speed {
        PlaybackSpeed::Accelerated => {
            for id in ids {
                if let Err(e) = app.run("actionStudio.play", json!({ "id": id })) {
                    app.status(e);
                    return;
                }
            }
        }
        _ => {
            let mut entries = Vec::new();
            for id in ids {
                if live.find_entry(*id).is_some() {
                    entries.push(*id);
                } else if let Some(group) = live.find_group(*id) {
                    entries.extend(group.children.iter().map(|e| e.id));
                }
            }
            if entries.is_empty() {
                return;
            }
            let Some(document) = app.session.active().map(|st| (st.uid, st.reverts)) else { return };
            app.ui.action_studio_ui.playing = Some(LivePlaying { document, entries, next: 0, due: 0.0, pause_pending: false });
        }
    }
}

/// Run the next stepped entry when its time comes, and ask for the frame it is due in:
/// nothing else wakes the panel while a stepped group plays.
fn advance_playback(app: &mut VectorcraftApp, ui: &Ui, now: f64) {
    let Some(mut playing) = app.ui.action_studio_ui.playing.take() else { return };
    // The steps name entries of one document version; switch or revert and playback stops.
    if app.session.active().map(|st| (st.uid, st.reverts)) != Some(playing.document) {
        return;
    }
    if playing.next >= playing.entries.len() {
        return;
    }
    let pause = match app.ui.action_playback.speed {
        PlaybackSpeed::Pause => f64::from(app.ui.action_playback.seconds),
        _ => 0.0,
    };
    // The pause after a step starts in this frame, the frame after that step ran, so a
    // step that took longer than the pause does not shorten it.
    if playing.pause_pending {
        playing.pause_pending = false;
        playing.due = now + pause;
        if pause > 0.0 {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(pause));
        }
        app.ui.action_studio_ui.playing = Some(playing);
        return;
    }
    if now < playing.due {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(playing.due - now));
        app.ui.action_studio_ui.playing = Some(playing);
        return;
    }
    let id = playing.entries[playing.next];
    playing.next += 1;
    if let Err(e) = app.run("actionStudio.play", json!({ "id": id })) {
        app.status(e);
        return;
    }
    if playing.next < playing.entries.len() {
        playing.pause_pending = pause > 0.0;
        ui.ctx().request_repaint();
        app.ui.action_studio_ui.playing = Some(playing);
    }
}

/// Save an entry or a group as a regular action in the Actions panel's current set: one
/// `command.batch` step holding the entry's flattened steps, so the action plays them with
/// the same per-step execution options Action Studio playback uses.
fn save_as_action(app: &mut VectorcraftApp, id: u64) {
    let out = match app.run("actionStudio.steps", json!({ "id": id })) {
        Ok(out) => out,
        Err(e) => return app.status(e),
    };
    let name = out["name"].as_str().unwrap_or("Action Studio").to_string();
    let steps: Vec<Value> = out["steps"].as_array().cloned().unwrap_or_default();
    if steps.is_empty() {
        return app.status(tl!("Nothing to save: the entry has no steps.").to_string());
    }
    let name = app.ui.actions.unique_name(&name);
    let batch = craft::automation::actions::ActionStep::new("command.batch", json!({ "label": name, "commands": steps }));
    let mut action = craft::automation::actions::Action::new(name.clone(), vec![batch]);
    // Into the current set while it lasts, as New Action saves, else the first set.
    let sets = app.ui.actions.sets();
    action.set = app
        .ui
        .action_set
        .as_deref()
        .filter(|current| sets.iter().any(|s| s == current))
        .map(str::to_owned)
        .or_else(|| sets.first().map(|s| s.to_string()));
    if let Err(e) = app.ui.actions.push(action) {
        app.status(e.to_string());
    }
}

fn lock_name(lock: Lock) -> &'static str {
    match lock {
        Lock::None => "none",
        Lock::History => "history",
        Lock::Full => "full",
    }
}

/// The egui key a stored hotkey name (`F5`) names.
fn fkey(name: &str) -> Option<egui::Key> {
    use egui::Key::*;
    Some(match name {
        "F1" => F1,
        "F2" => F2,
        "F3" => F3,
        "F4" => F4,
        "F5" => F5,
        "F6" => F6,
        "F7" => F7,
        "F8" => F8,
        "F9" => F9,
        "F10" => F10,
        "F11" => F11,
        "F12" => F12,
        _ => return None,
    })
}

/// The panel menu's rows (the settings hamburger).
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![
        PanelRow::Command(CommandRef::new("ui.actionStudio.playbackOptions")),
        PanelRow::Command(CommandRef::new("ui.actionStudio.limit")),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::new("ui.actionStudio.persistLocked")),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::new("ui.actionStudio.pauseRecording")),
        PanelRow::Command(CommandRef::new("ui.actionStudio.playSelected")),
    ]
}

/// The titles and enabled states of [`menu_rows`].
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let state = |title: &'static str, enabled: bool| CommandState::new().title(title).enabled(enabled);
    let live = app.session.active().map(|st| &st.action_studio);
    states.set(CommandRef::new("ui.actionStudio.playbackOptions"), state(tl!("Playback Options…"), true));
    states.set(CommandRef::new("ui.actionStudio.limit"), state(tl!("History Limit…"), live.is_some()));
    states.set(
        CommandRef::new("ui.actionStudio.persistLocked"),
        state(tl!("Save Locked Entries with the Document"), live.is_some()).checked(live.is_some_and(|l| l.persist_locked)),
    );
    states.set(
        CommandRef::new("ui.actionStudio.pauseRecording"),
        state(tl!("Pause Recording"), live.is_some()).checked(live.is_some_and(|l| l.recording_paused)),
    );
    states.set(
        CommandRef::new("ui.actionStudio.playSelected"),
        state(tl!("Play Selected Entry or Group"), app.ui.action_studio_ui.selection.lead.is_some()),
    );
}

/// Runs the panel menu's own rows; `None` for an id that is not one of them.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    match id {
        "ui.actionStudio.playbackOptions" => {
            crate::dialogs::action_playback::open(app);
            Some(Ok(Value::Null))
        }
        "ui.actionStudio.limit" => Some(crate::dialogs::action_studio_limit::open(app).map(|_| Value::Null)),
        "ui.actionStudio.persistLocked" => {
            let on = app.session.active().is_some_and(|st| st.action_studio.persist_locked);
            Some(app.run("actionStudio.setPersistLocked", json!({ "persist": !on })))
        }
        "ui.actionStudio.pauseRecording" => {
            let on = app.session.active().is_some_and(|st| st.action_studio.recording_paused);
            Some(app.run("actionStudio.setRecording", json!({ "paused": !on })))
        }
        "ui.actionStudio.playSelected" => {
            let live = app.session.active()?.action_studio.clone();
            // The selection belongs to its document (see `show`); another document's
            // selection plays nothing here.
            if app.ui.action_studio_ui.doc != app.session.active().map(|st| (st.uid, st.reverts)) {
                return Some(Ok(Value::Null));
            }
            let rows = flatten(&live);
            let selected = ordered_selection(&rows, &app.ui.action_studio_ui.selection);
            play_all(app, &live, &selected);
            Some(Ok(Value::Null))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
        app.session.execute(id, &p).unwrap()
    }

    fn entries(app: &VectorcraftApp) -> usize {
        app.session.active().map_or(0, |st| st.action_studio.entry_count())
    }

    #[test]
    fn the_panel_lists_recorded_commands_and_plays_the_selection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(panel.shows("Rectangle"), "the recorded step is listed by its command's name");
        panel.click("Rectangle");
        panel.click("Play Selected Entry or Group");
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 2, "playing the entry drew the rectangle again");
    }

    #[test]
    fn playing_several_selected_entries_runs_each_one() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        {
            let mut app = panel.app();
            let ids: Vec<u64> = app
                .session
                .active()
                .unwrap()
                .action_studio
                .nodes
                .iter()
                .filter_map(|n| match n {
                    LiveNode::Entry(e) if e.command == "shape.rectangle" => Some(e.id),
                    _ => None,
                })
                .collect();
            assert_eq!(ids.len(), 2);
            let lead = ids.last().copied();
            app.ui.action_studio_ui.selection = Selection::new(ids, lead, None);
        }
        panel.click("Play Selected Entry or Group");
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 4, "each selected entry played once");
    }

    #[test]
    fn saving_an_entry_as_an_action_keeps_it_as_one_batch_step() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        crate::panels::actions::tests_support::push_set(&mut app, "Test", Vec::new());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let live = run(&mut app, "actionStudio.list", json!({}));
        let entry = live["actionStudio"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["command"] == "shape.rectangle")
            .and_then(|n| n["id"].as_u64())
            .unwrap();
        save_as_action(&mut app, entry);
        let saved = app.ui.actions.actions().iter().find(|a| a.name.starts_with("Rectangle")).expect("the saved action");
        assert_eq!(saved.steps.len(), 1, "the entry is one batch step, not one step per command");
        let step = &saved.steps[0];
        assert_eq!(step.command, "command.batch");
        let inner = step.params["commands"].as_array().expect("the batch step holds the entry's steps");
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0]["command"], "shape.rectangle");
    }

    #[test]
    fn pausing_recording_in_the_footer_stops_new_entries() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        {
            let mut app = panel.app();
            assert!(app.session.active().unwrap().action_studio.recording_paused, "recording starts paused");
            run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        assert_eq!(entries(&panel.app()), 0, "nothing was recorded while paused");
        panel.click("Resume Recording");
        {
            let mut app = panel.app();
            assert!(!app.session.active().unwrap().action_studio.recording_paused);
            run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        assert_eq!(entries(&panel.app()), 1, "resuming records again");
        panel.click("Pause Recording");
        {
            let mut app = panel.app();
            assert!(app.session.active().unwrap().action_studio.recording_paused);
            run(&mut app, "shape.rectangle", json!({ "x": 160, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        assert_eq!(entries(&panel.app()), 1, "nothing was recorded while paused");
    }

    #[test]
    fn dropping_into_a_collapsed_group_appends_to_its_children() {
        let mut live = ActionStudio { recording_paused: false, ..ActionStudio::default() };
        let a = live.record("a".into(), "a".into(), json!({})).unwrap();
        let b = live.record("b".into(), "b".into(), json!({})).unwrap();
        let c = live.record("c".into(), "c".into(), json!({})).unwrap();
        let group = live.group_onto(b, a).unwrap();
        assert!(live.set_collapsed(group, true));
        let rows = flatten(&live);
        let mv = craft::ui::contract::ReorderMove { key: c, keys: vec![c], parent: Some(group), to: 0, copy: false };
        assert_eq!(child_index_at(&live, &rows, &mv, group), 2);
    }

    #[test]
    fn modified_function_key_does_not_fire_action_studio_hotkey() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let entry = app
            .session
            .active()
            .unwrap()
            .action_studio
            .nodes
            .iter()
            .find(|n| matches!(n, LiveNode::Entry(e) if e.command == "shape.rectangle"))
            .unwrap()
            .id();
        run(&mut app, "actionStudio.setHotkey", json!({ "id": entry, "hotkey": "F5" }));
        let mut panel = Panel::new(app, show);
        let key = |pressed, modifiers| egui::Event::Key { key: egui::Key::F5, physical_key: None, pressed, repeat: false, modifiers };
        panel.frame_with(vec![key(true, egui::Modifiers::SHIFT), key(false, egui::Modifiers::SHIFT)]);
        {
            let mut app = panel.app();
            run(&mut app, "select.all", json!({}));
            assert_eq!(app.session.active().unwrap().selection.len(), 1, "Shift+F5 event modifiers must not fire an F5 hotkey");
        }
        panel.frame_with(vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            key(true, egui::Modifiers::SHIFT),
            key(false, egui::Modifiers::SHIFT),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ]);
        {
            let mut app = panel.app();
            run(&mut app, "select.all", json!({}));
            assert_eq!(app.session.active().unwrap().selection.len(), 1, "Shift+F5 must not fire an F5 hotkey");
        }
        panel.frame_with(vec![key(true, egui::Modifiers::NONE), key(false, egui::Modifiers::NONE)]);
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 2, "unmodified F5 fires its hotkey");
    }
}
