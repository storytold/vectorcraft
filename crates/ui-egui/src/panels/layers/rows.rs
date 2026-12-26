use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Weak};

use craft::behavior::{CancelReason, EditEvent, GestureId, SelectionChange};
use craft::keymap::{CommandRef, Mods};
use craft::layers::ui::panel::{ActivateOn, LayerColumn, LayerDrop, LayerMove, LayerPosition, LayerSelect, LayerToggle, LayersEvent};
use craft::layers::ui::tree::{LayerRowKey, LayerTree};
use craft::ui::contract::{DropPayload, OpenChange, ReorderMove};
use vectorcraft_doc::Selection;
use vectorcraft_engine::DocState;
use vectorcraft_tools::intertwine::{in_intertwine, refused_member};

use super::cells::ArtDrag;
use super::model::{DocLayers, RowId, opens};
use super::{Document, LayerFilter, Node, NodeId, NodeKind, Value, VectorcraftApp, json};
use crate::edits::end_preview;
use crate::panels::Live;

/// Whether row `n` can take what is moved (`moving`, objects only when `objects`) inside it. A
/// layer takes them; a group or an Intertwine group takes objects; an Intertwine group, or a group
/// in one, only objects that can be intertwined.
pub(super) fn takes(n: &Node, objects: bool, moving: &[NodeId], doc: &Document) -> bool {
    match n.kind {
        NodeKind::Layer { .. } => true,
        NodeKind::Group { .. } | NodeKind::Intertwine { .. } => {
            objects && (!in_intertwine(doc, n.id) || moving.iter().filter_map(|i| doc.node(*i)).all(|m| refused_member(m).is_none()))
        }
        _ => false,
    }
}

/// Context menu Others action for `ids`: Lock Others / Unlock All Layers or Hide Others / Show All Layers.
/// When any other layer is unlocked (visible), returns `lockOthers` (`hideOthers`) preserving all layers holding
/// `ids`. When all other layers are locked (hidden) already, returns `unlockAll` (`showAll`).
pub(crate) fn multi_others_action(doc: &Document, ids: &[u64], eye: bool) -> (String, Value, bool) {
    let own_layers: std::collections::HashSet<NodeId> = ids.iter().filter_map(|&id| doc.layer_of(NodeId(id))).collect();
    let has_other_active = if eye {
        doc.layers.iter().any(|l| !own_layers.contains(&l.id) && l.visible)
    } else {
        doc.layers.iter().any(|l| !own_layers.contains(&l.id) && !l.locked)
    };
    let cmd = match (eye, has_other_active) {
        (true, true) => "layer.hideOthers",
        (true, false) => "layer.showAll",
        (false, true) => "layer.lockOthers",
        (false, false) => "layer.unlockAll",
    };
    let enabled = match (eye, has_other_active) {
        (true, true) | (false, true) => true,
        (true, false) => any_layer_state(doc, |n| !n.visible),
        (false, false) => any_layer_state(doc, |n| n.locked),
    };
    let params = if cmd.ends_with("Others") { json!({ "ids": ids }) } else { json!({}) };
    (cmd.into(), params, enabled)
}

fn any_layer_state(doc: &Document, pred: impl Fn(&Node) -> bool) -> bool {
    let mut found = false;
    doc.walk(|n| {
        if !found && n.is_layer() && pred(n) {
            found = true;
        }
    });
    found
}

/// Alt-clicking row `n`'s eye (`eye`) or lock: Hide Others or Lock Others, every top-level layer
/// but the one holding the row; when they all are hidden (locked) already, Show All Layers (Unlock
/// All Layers). Each is one undo step.
fn others_action(doc: &Document, n: &Node, eye: bool) -> (String, Value) {
    let own = doc.layer_of(n.id);
    let mut others = doc.layers.iter().filter(|l| Some(l.id) != own);
    let cmd = match (eye, if eye { others.any(|l| l.visible) } else { others.any(|l| !l.locked) }) {
        (true, true) => "layer.hideOthers",
        (true, false) => "layer.showAll",
        (false, true) => "layer.lockOthers",
        (false, false) => "layer.unlockAll",
    };
    // Show All and Unlock All take no rows; a ruler guide's row names its layer.
    let params = if cmd.ends_with("Others") { json!({ "ids": [layer_row(n, own).0] }) } else { json!({}) };
    (cmd.into(), params)
}

/// Ctrl/Cmd+Alt-clicking row `n`'s eye runs Outline Others, which puts every top-level layer but the
/// one holding the row in Outline and puts that one in Preview. When all the other layers are in
/// Outline already, it runs Preview All Layers. Each is one undo step.
fn outline_others_action(doc: &Document, n: &Node) -> (String, Value) {
    let own = doc.layer_of(n.id);
    if doc.layers.iter().any(|l| Some(l.id) != own && !matches!(l.kind, NodeKind::Layer { preview: false, .. })) {
        ("layer.outlineOthers".into(), json!({ "ids": [layer_row(n, own).0] }))
    } else {
        // Preview All takes no rows.
        ("layer.previewAll".into(), json!({}))
    }
}

/// The row the layer commands of an Alt-click on row `n`'s eye or lock name: `n` itself, or for a
/// ruler guide's row the layer `own` that holds the guide (the layer commands refuse a guide).
fn layer_row(n: &Node, own: Option<NodeId>) -> NodeId {
    if n.is_ruler_guide() { own.unwrap_or(n.id) } else { n.id }
}

/// Whether Locate Layer can highlight a row the panel lists: outside isolation mode, or with a
/// layer or sublayer isolated (`root`). An isolated group or object holds no layer row, and the
/// layer holding it is not listed.
pub(super) fn locate_layer_listed(doc: &Document, root: Option<NodeId>) -> bool {
    root.is_none_or(|r| doc.node(r).is_some_and(Node::is_layer))
}

/// Whether `n`'s target circle shows as targeted: `n` is the one target, or, with nothing
/// targeted, it is selected. A layer is never selected itself (its art is), so with nothing
/// targeted a layer shows as targeted while all of its visible, unlocked art is selected, as an
/// object added to the selection from its circle does (#8646).
pub(super) fn shows_targeted(tree: &DocLayers<'_>, n: &Node, is_sel: bool) -> bool {
    match tree.state().selection.target {
        Some(id) => id == n.id,
        None if n.is_layer() => tree.is_full(n.id),
        None => is_sel,
    }
}

/// The layers and sublayers of `doc` whose [`Node::layer_art`] with `editable` is not empty and
/// all in `sel`, found in one pass over the layers and their direct children.
pub(super) fn full_layers(doc: &Document, sel: &HashSet<NodeId>) -> HashSet<NodeId> {
    /// Adds `layer` to `out` when it is full, and returns its art's count and selected count.
    fn visit(layer: &Node, sel: &HashSet<NodeId>, out: &mut HashSet<NodeId>) -> (usize, usize) {
        let (mut art, mut selected) = (0, 0);
        for c in layer.children().into_iter().flatten() {
            let counts = !(c.is_ruler_guide() || !c.visible || c.locked || c.is_template());
            if c.is_layer() {
                let (a, s) = visit(c, sel, out);
                if counts {
                    art += a;
                    selected += s;
                }
            } else if counts {
                art += 1;
                selected += usize::from(sel.contains(&c.id));
            }
        }
        if art > 0 && selected == art {
            out.insert(layer.id);
        }
        (art, selected)
    }
    let mut out = HashSet::new();
    if !sel.is_empty() {
        for layer in doc.layers.iter().filter(|l| l.is_layer()) {
            visit(layer, sel, &mut out);
        }
    }
    out
}

#[cfg(test)]
thread_local! {
    /// How many nodes [`holding`] visited on this thread.
    pub(super) static HOLDING_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The nodes of `doc` that hold an object of `sel` below them, found in one pass over the tree: the rows whose
/// selection square shows the small mark when they are not full.
pub(super) fn holding(doc: &Document, sel: &HashSet<NodeId>) -> HashSet<NodeId> {
    /// Adds `n` to `out` when an object of `sel` is below it, and returns whether `n` or one below it is in `sel`.
    fn visit(n: &Node, sel: &HashSet<NodeId>, out: &mut HashSet<NodeId>) -> bool {
        #[cfg(test)]
        HOLDING_VISITS.with(|v| v.set(v.get() + 1));
        let mut below = false;
        for c in n.children().into_iter().flatten() {
            below |= visit(c, sel, out);
        }
        if below {
            out.insert(n.id);
        }
        below || sel.contains(&n.id)
    }
    let mut out = HashSet::new();
    if !sel.is_empty() {
        for n in &doc.layers {
            visit(n, sel, &mut out);
        }
    }
    out
}

/// The `layer.target` of a click with `mods` on the target circle of `id`, by the rules of a row click (#8639): plain
/// targets it, Ctrl/Cmd adds it to the selection or takes it out, Shift selects the art of every row `filter` lists
/// from `anchor` (the last circle clicked, else the targeted row) to it, and Shift+Ctrl/Cmd adds that art. With it,
/// whether the click moves the anchor to `id`: every click but a Shift range.
pub(super) fn target_click(tree: &DocLayers<'_>, filter: &LayerFilter, anchor: Option<NodeId>, id: NodeId, mods: Mods) -> ((String, Value), bool) {
    if mods.shift
        && let Some(range) = anchor.or(tree.state().selection.target).and_then(|start| listed_range(tree, filter, start, id))
    {
        let params = if mods.cmd { json!({"range": range, "add": true}) } else { json!({"range": range}) };
        return (("layer.target".into(), params), false);
    }
    let params = if mods.cmd { json!({"id": id.0, "add": true}) } else { json!({"id": id.0}) };
    (("layer.target".into(), params), true)
}

/// The `layer.selectAll` of a click with `mods` on the selection square of `id`. A plain click selects the row's art.
/// Shift selects the art of every row `filter` lists from `anchor` (the last square clicked) to it, and Shift+Ctrl/Cmd
/// adds that art to the selection. With no anchor listed, Shift adds the row's art or removes it when it is all
/// selected, and so does Ctrl/Cmd. With it, whether the click moves the anchor to `id`: every click but a Shift range.
pub(super) fn art_click(tree: &DocLayers<'_>, filter: &LayerFilter, anchor: Option<NodeId>, id: NodeId, mods: Mods) -> ((String, Value), bool) {
    if mods.shift
        && let Some(range) = anchor.and_then(|start| listed_range(tree, filter, start, id))
    {
        let params = if mods.cmd { json!({"range": range, "add": true}) } else { json!({"range": range}) };
        return (("layer.selectAll".into(), params), false);
    }
    let params = if mods.shift || mods.cmd { json!({"id": id.0, "add": true}) } else { json!({"id": id.0}) };
    (("layer.selectAll".into(), params), true)
}

/// The rows `filter` lists from `start` to `end`, both included, top-down; `None` when either is not listed.
fn listed_range(tree: &DocLayers<'_>, filter: &LayerFilter, start: NodeId, end: NodeId) -> Option<Vec<u64>> {
    let order = listed_nodes(tree, filter);
    let at = |k: NodeId| order.iter().position(|r| *r == k);
    let (i, j) = (at(start)?, at(end)?);
    Some(order.get(i.min(j)..=i.max(j)).unwrap_or_default().iter().map(|r| r.0).collect())
}

/// The layer, group and object rows among [`listed_rows`].
fn listed_nodes(tree: &DocLayers<'_>, filter: &LayerFilter) -> Vec<NodeId> {
    listed_rows(tree, filter).into_iter().filter_map(|row| if let RowId::Node(id) = row { Some(id) } else { None }).collect()
}

/// The rows the panel over `tree` lists under `filter`, top-down: the children of open rows, and while the filter is
/// on every row it keeps and every row holding one, open or not.
pub(super) fn listed_rows(tree: &DocLayers<'_>, filter: &LayerFilter) -> Vec<RowId> {
    fn walk(tree: &DocLayers<'_>, filter: &LayerFilter, parent: Option<&RowId>, out: &mut Vec<RowId>) -> bool {
        use craft::layers::ui::tree::LayerTree as _;
        let filtered = filter.active();
        let mut any = false;
        for row in tree.children(parent) {
            let at = out.len();
            out.push(row);
            let inner = if filtered || tree.is_open(&row) { walk(tree, filter, Some(&row), out) } else { false };
            let keep = !filtered || inner || tree.listed(&row, filter);
            if !keep {
                // No descendant was kept either. Discard the provisional row without shifting any retained children.
                out.truncate(at);
            }
            any |= keep;
        }
        any
    }
    let mut out = Vec::new();
    walk(tree, filter, None, &mut out);
    out
}

/// The radius of a target circle's outer ring.
pub(super) const TARGET_RADIUS: f32 = 5.0;
/// The radius of the inner ring of a targeted item's target circle (the double ring).
pub(super) const TARGET_RING: f32 = 2.8;
/// The radius of the outlined diamond marking an item's own appearance or transparency.
pub(super) const APPEARANCE_MARK: f32 = 2.5;
/// A mitered thin stroke extends a diamond's corner by width / sqrt(2). Radius 1 keeps
/// the diamond clear of the targeted ring's inner edge (#8711).
pub(super) const APPEARANCE_MARK_IN_RING: f32 = 1.0;

/// The inner target ring's radius and the own-appearance diamond's radius. Each of the four
/// combinations differs, and the diamond inside a targeted ring leaves that ring visible.
pub(super) fn target_marks(targeted: bool, styled: bool) -> (Option<f32>, Option<f32>) {
    let mark = if targeted { APPEARANCE_MARK_IN_RING } else { APPEARANCE_MARK };
    (targeted.then_some(TARGET_RING), styled.then_some(mark))
}

/// Whether an object's target circle shows its appearance mark: its appearance is not basic (a group, layer or
/// blend: it has fills, strokes or effects of its own) or its transparency (opacity, blend mode,
/// isolation, knockout or an opacity mask) is not the default.
pub(super) fn has_styled_target(n: &Node) -> bool {
    !n.appearance.is_basic()
        || (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. }) && !n.appearance.items.is_empty())
        || !n.has_default_transparency()
}

/// Applies what the panel reported this pass, in order, each through its commands.
pub(super) fn apply(app: &mut VectorcraftApp, events: Vec<LayersEvent<RowId>>) {
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    if app.ui.layers_ui.sweep.as_ref().is_some_and(|sweep| Some(sweep.document) != document) {
        app.ui.layers_ui.sweep = None;
    }
    for event in events {
        match event {
            LayersEvent::Toggle(toggle) => apply_toggle(app, &toggle),
            LayersEvent::Open(change) => set_open(app, &change),
            // A row clicked in view.
            LayersEvent::Select(_) => super::unrevealed(app, |app| run_commands(app, event)),
            event => run_commands(app, event),
        }
    }
}

/// Runs the commands of one event other than a toggle sweep or an open. A plug-in command from a
/// row's menu asks for its parameters first, as its menu item does.
fn run_commands(app: &mut VectorcraftApp, event: LayersEvent<RowId>) {
    let Some(st) = app.session.active() else { return };
    for (c, p) in commands(app, st, event) {
        if vectorcraft_engine::cmd::plugin::is_command_id(&c) {
            crate::menus::invoke(app, &c, p);
        } else {
            app.run(&c, p).ok();
        }
    }
}

/// The commands of one event other than a toggle sweep or an open.
fn commands(app: &VectorcraftApp, st: &DocState, event: LayersEvent<RowId>) -> Vec<(String, Value)> {
    match event {
        LayersEvent::Select(select) => select_commands(st, &select),
        LayersEvent::ShowOnly(LayerRowKey::Layer(row)) => {
            row_node(st, &row).filter(|_| !isolated(st)).map(|n| others_action(&st.doc, n, true)).into_iter().collect()
        }
        // The Show Only of the sweep that Escape took back was one undo step.
        LayersEvent::UndoShowOnly(_) if !isolated(st) => vec![("edit.undo".into(), json!({}))],
        LayersEvent::CellClick { row: LayerRowKey::Layer(row), column, mods, .. } => cell_click(st, &row, column, mods).into_iter().collect(),
        LayersEvent::Drop(EditEvent::Set { after: LayerDrop::Layers(mv), .. }) => drop_command(&DocLayers::new(app, st), &mv).into_iter().collect(),
        LayersEvent::HostDrop { payload, target: RowId::Node(target), position, copy, .. } => {
            art_drop(st, &payload, target, position, copy).into_iter().collect()
        }
        LayersEvent::Rename { row: LayerRowKey::Layer(RowId::Node(id)), text, .. } => {
            vec![("layer.setProps".into(), json!({"ids": [id.0], "name": text}))]
        }
        LayersEvent::Activate { row: LayerRowKey::Layer(RowId::Node(id)), on: ActivateOn::Row | ActivateOn::Thumbnail(_), .. } => {
            vec![("ui.layerOptions".into(), json!({"ids": [id.0]}))]
        }
        LayersEvent::Delete(rows) => delete_command(&rows, isolated(st)).into_iter().collect(),
        LayersEvent::Menu { command, .. } => CommandRef::parse_key(&command).map(|c| (c.id, c.params)).into_iter().collect(),
        LayersEvent::LabelColor { rows, color, .. } => label_color_command(&st.doc, &rows, color).into_iter().collect(),
        _ => vec![],
    }
}

/// A pick in the Label Color submenu or the eye menu: the layer and sublayer rows among `rows` take the layer color
/// that `color` sets ([`label_layer_color`](super::model::label_layer_color)) in one `layer.setProps`, one undo step.
/// Other rows have no layer color of their own and are left alone; with no layer row there is no command.
pub(super) fn label_color_command(doc: &Document, rows: &[RowId], color: Option<craft::theme::LabelColor>) -> Option<(String, Value)> {
    let ids: Vec<u64> = rows
        .iter()
        .filter_map(|row| match row {
            RowId::Node(id) if doc.node(*id).is_some_and(Node::is_layer) => Some(id.0),
            _ => None,
        })
        .collect();
    (!ids.is_empty()).then(|| ("layer.setProps".into(), json!({ "ids": ids, "color": super::model::label_layer_color(color) })))
}

/// Whether isolation mode is on: the other layers are outside the isolated art, so the Alt and
/// Ctrl/Cmd+Alt clicks that change them change nothing.
fn isolated(st: &DocState) -> bool {
    st.isolation.is_some_and(|i| st.doc.node(i).is_some())
}

/// The node of a row's eye and lock: the row's own, a ruler guide's node; a spine has none.
fn row_node<'a>(st: &'a DocState, row: &RowId) -> Option<&'a Node> {
    let id = match *row {
        RowId::Node(id) => id,
        RowId::Guide(i) => st.doc.ruler_guides().get(i).and_then(|g| g.id)?,
        RowId::Spine(_) => return None,
    };
    st.doc.node(id)
}

/// Whether the document still has the object, layer or guide of `row`.
pub(super) fn row_there(st: &DocState, row: &RowId) -> bool {
    match *row {
        RowId::Node(id) | RowId::Spine(id) => st.doc.node(id).is_some(),
        RowId::Guide(i) => i < st.doc.ruler_guides().len(),
    }
}

/// Whether the selection square of one of the rows `ids` has art to select: the row is visible and unlocked, a layer
/// holds visible, unlocked art that is not on a locked artboard, and a group or object is not the isolated one itself.
pub(super) fn gives_art(st: &DocState, ids: &[NodeId]) -> bool {
    // The locked artboards are measured once for every row.
    let locks = st.doc.locked_artboards();
    ids.iter().any(|&id| {
        st.doc.is_editable_with(&locks, id)
            && st.doc.node(id).is_some_and(|n| {
                if n.is_layer() {
                    n.layer_art(true).into_iter().any(|art| !locks.holds_id(art))
                } else {
                    !n.is_ruler_guide() && st.isolation != Some(id)
                }
            })
    })
}

/// Whether `select` also selects the art of its row: an Alt-click on a layer's or sublayer's row.
pub(super) fn selects_art(st: &DocState, select: &LayerSelect<RowId>) -> bool {
    let mods = select.mods;
    mods.alt
        && !mods.shift
        && !mods.cmd
        && matches!(&select.change, SelectionChange::Set(rows) if matches!(rows.as_slice(), [RowId::Node(id)] if st.doc.node(*id).is_some_and(|n| n.is_layer())))
}

/// A row click or a selection key. A layer, group or object row highlights rows: one row alone
/// makes its layer current (`layer.setCurrent`) and lets go of the selected ruler guides, keeping
/// the selected art (#7340), and an Alt-click on a layer's or sublayer's row also selects its art,
/// as its selection square does. A ruler guide's row selects the guide and leaves no row
/// highlighted, so Delete then deletes the guide; a hidden or locked guide is not selected. A
/// spine's row selects its blend, unless the blend is hidden or locked. A click on the empty space
/// below the rows keeps the highlighted rows.
fn select_commands(st: &DocState, select: &LayerSelect<RowId>) -> Vec<(String, Value)> {
    let (rows, toggle) = match &select.change {
        SelectionChange::Set(rows) => (rows.clone(), false),
        SelectionChange::Toggle(row) => (vec![*row], true),
        _ => return vec![],
    };
    let mut out: Vec<(String, Value)> = vec![];
    let nodes: Vec<NodeId> = rows.iter().filter_map(|r| if let RowId::Node(id) = r { Some(*id) } else { None }).collect();
    let guides: Vec<usize> = rows.iter().filter_map(|r| if let RowId::Guide(i) = r { Some(*i) } else { None }).collect();
    let blends: Vec<u64> = rows.iter().filter_map(|r| if let RowId::Spine(b) = r { Some(b.0) } else { None }).collect();
    match nodes.as_slice() {
        [] if !guides.is_empty() => {
            let all = st.doc.ruler_guides();
            let editable: Vec<usize> = guides.into_iter().filter(|i| all.get(*i).is_some_and(|g| st.doc.guide_editable(g))).collect();
            if editable.is_empty() {
                return out;
            }
            // The highlighted rows are let go, so Delete then deletes the selected guide (Edit › Clear)
            // rather than those rows.
            if !st.highlighted_rows().is_empty() {
                out.push(("layer.highlight".into(), json!({"ids": [], "mode": "set"})));
            }
            out.push(("guide.select".into(), json!({"indexes": editable, "toggle": toggle})));
        }
        [] => {
            let editable = st.doc.editable();
            let blends: Vec<u64> = blends.into_iter().filter(|b| editable(NodeId(*b))).collect();
            if !blends.is_empty() {
                let action = if toggle { "select.toggle" } else { "select.set" };
                out.push((action.into(), json!({"ids": blends})));
            }
        }
        [id] if toggle => out.push(("layer.highlight".into(), json!({"ids": [id.0], "mode": "toggle"}))),
        [id] => {
            let selected_guides = vectorcraft_engine::cmd::guide_indexes(&st.doc, &st.selection.guides);
            if !selected_guides.is_empty() {
                // Toggled out of the selection, so the selected art stays.
                out.push(("guide.select".into(), json!({"indexes": selected_guides, "toggle": true})));
            }
            out.push(("layer.setCurrent".into(), json!({"id": id.0})));
            if selects_art(st, select) {
                out.push(("layer.selectAll".into(), json!({"id": id.0})));
            }
        }
        ids => out.push(("layer.highlight".into(), json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "mode": "set"}))),
    }
    out
}

/// A press on an eye or lock cell that is the app's, not a toggle: Ctrl/Cmd on an eye switches a
/// layer between Preview and Outline (any other row's eye toggles), Ctrl/Cmd+Alt on an eye is
/// Outline Others, Alt on a lock is Lock Others; the last two change nothing in isolation mode.
fn cell_click(st: &DocState, row: &RowId, column: LayerColumn, mods: Mods) -> Option<(String, Value)> {
    let n = row_node(st, row)?;
    match column {
        LayerColumn::Visibility if mods.cmd && mods.alt => (!isolated(st)).then(|| outline_others_action(&st.doc, n)),
        LayerColumn::Visibility if mods.cmd && n.is_layer() => {
            let preview = !matches!(n.kind, NodeKind::Layer { preview: false, .. });
            Some(("layer.setProps".into(), json!({"ids": [n.id.0], "preview": !preview})))
        }
        LayerColumn::Visibility if mods.cmd => Some(("layer.setProps".into(), json!({"ids": [n.id.0], "visible": !n.visible}))),
        LayerColumn::Lock if mods.alt => (!isolated(st)).then(|| others_action(&st.doc, n, false)),
        _ => None,
    }
}

/// The rows visited by one sweep and the preview it may finish or cancel.
#[derive(Clone, Debug)]
pub(super) struct ToggleSweep {
    document: (u64, u64),
    id: GestureId,
    column: LayerColumn,
    visited: BTreeSet<u64>,
    preview: Option<Weak<Selection>>,
}

impl ToggleSweep {
    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        app.session.active().is_some_and(|st| {
            (st.uid, st.reverts) == self.document
                && st.interaction.as_ref().zip(self.preview.as_ref()).is_some_and(|(it, owner)| Arc::as_ptr(&it.selection) == owner.as_ptr())
        })
    }
}

/// A removed cell ends its sweep, keeping the last preview as the other panel edits do.
pub(crate) fn end_removed_sweep(app: &mut VectorcraftApp, removed: &[GestureId]) {
    if app.ui.layers_ui.sweep.as_ref().is_some_and(|sweep| removed.contains(&sweep.id))
        && let Some(sweep) = app.ui.layers_ui.sweep.take()
        && sweep.owns_preview(app)
    {
        end_preview(app, CancelReason::Removed);
    }
}

/// Each batch contains only this pass's rows. Replay the whole sweep against the interaction's
/// original snapshot, so release keeps every visited row in one undo step.
fn apply_toggle(app: &mut VectorcraftApp, toggle: &LayerToggle<RowId>) {
    let Some(st) = app.session.active() else { return };
    let document = (st.uid, st.reverts);
    if let EditEvent::Begin { id, .. } = &toggle.edit {
        app.ui.layers_ui.sweep = Some(ToggleSweep { document, id: *id, column: toggle.column, visited: BTreeSet::new(), preview: None });
        return;
    }
    let mut sweep = match toggle.edit.id() {
        // The lock key pressed during a drag down a column: the drag goes on, and its release records its step.
        None if app.ui.layers_ui.sweep.as_ref().is_some_and(|sweep| sweep.owns_preview(app)) => return,
        None if matches!(toggle.edit, EditEvent::Set { .. }) => None,
        Some(id) if app.ui.layers_ui.sweep.as_ref().is_some_and(|s| (s.document, s.id, s.column) == (document, id, toggle.column)) => {
            app.ui.layers_ui.sweep.take()
        }
        _ => return,
    };
    if let Some(sweep) = &sweep
        && sweep.preview.is_some()
        && !sweep.owns_preview(app)
    {
        return;
    }
    if let EditEvent::Cancel { reason, .. } = &toggle.edit {
        if sweep.as_ref().is_some_and(|sweep| sweep.owns_preview(app)) {
            end_preview(app, *reason);
        }
        return;
    }
    let (on, phase) = match &toggle.edit {
        EditEvent::Update { value, .. } => (*value, Live::Dragging),
        EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } => (*after, Live::Released),
        _ => return,
    };
    let rows = toggle.rows.iter().filter_map(|key| match key {
        LayerRowKey::Layer(row) => row_node(st, row).map(|n| n.id.0),
        _ => None,
    });
    let ids: Vec<u64> = if let Some(sweep) = &mut sweep {
        sweep.visited.extend(rows);
        // A command may have removed a row from the snapshot while the sweep was held.
        if let Some(it) = st.interaction.as_ref() {
            sweep.visited.retain(|id| it.doc.node(NodeId(*id)).is_some());
        }
        sweep.visited.iter().copied().collect()
    } else {
        rows.collect()
    };
    let (prop, label) = match toggle.column {
        LayerColumn::Visibility => ("visible", "Visibility"),
        _ => ("locked", "Lock"),
    };
    if !ids.is_empty() {
        crate::panels::live_run(app, label, "layer.setProps", json!({"ids": ids, prop: on}), phase);
    }
    if phase == Live::Dragging
        && let Some(mut sweep) = sweep
    {
        if !ids.is_empty() {
            sweep.preview = app.session.active().and_then(|st| st.interaction.as_ref()).map(|it| Arc::downgrade(&it.selection));
        }
        app.ui.layers_ui.sweep = Some(sweep);
    }
}

/// A row opened or closed; Alt opens or closes every row inside it too. A view change: no undo step.
fn set_open(app: &mut VectorcraftApp, change: &OpenChange<RowId>) {
    let RowId::Node(id) = change.key else { return };
    let opts = &app.ui.layers_panel;
    let Some(st) = app.session.active_mut() else { return };
    st.layers_open.set(id, change.open);
    if change.all {
        let doc = st.doc.clone();
        if let Some(n) = doc.node(id) {
            n.walk(&mut |c| {
                if c.id != id && opens(c, opts) {
                    st.layers_open.set(c.id, change.open);
                }
            });
        }
    }
}

/// Where a place lands as `layer.move` names it.
fn place(position: LayerPosition) -> &'static str {
    match position {
        LayerPosition::Before => "above",
        LayerPosition::After => "below",
        _ => "inside",
    }
}

/// Rows dropped above, below or into a row (Alt copies): layers, groups and objects move there
/// (`layer.move`); ruler guides go to the layer the place is in: a layer dropped into, or the layer
/// that holds the row they land beside, and beside a top-level layer that layer (`guide.setLayer`).
/// A place beside a ruler guide's row is at the top of its layer's art; a place just above a
/// spine's row is below the blend's last key object. Layers dropped in the empty space under the last
/// row arrive as a place after the bottom layer (`layer_drop` in craft-layers' `panel/drag.rs`); the
/// engine's `layer.move` takes the bottom layer there only as a copy (#8237). Objects dropped there
/// arrive as a place in the bottom layer ([`LayerTree::top_level_takes`](craft::layers::ui::tree::LayerTree)).
fn drop_command(tree: &DocLayers<'_>, mv: &LayerMove<RowId>) -> Option<(String, Value)> {
    // Only where the list takes the rows (in isolation mode, inside the isolated art): the group they
    // land in is the target, or the one holding it.
    let parent = match mv.position {
        LayerPosition::Into => Some(mv.target),
        _ => tree.parent(&mv.target),
    };
    let keys: Vec<LayerRowKey<RowId>> = mv.layers.iter().map(|row| LayerRowKey::Layer(*row)).collect();
    let landing = ReorderMove { key: keys.first()?.clone(), keys, to: 0, copy: mv.copy, parent: parent.map(LayerRowKey::Layer) };
    if !tree.accepts_drop(&landing, Mods::NONE) {
        return None;
    }
    let doc = tree.doc();
    let (target, position) = match mv.target {
        RowId::Node(id) => (id, mv.position),
        RowId::Guide(i) => (doc.ruler_guides().get(i).and_then(|g| g.layer)?, LayerPosition::Into),
        RowId::Spine(blend) if mv.position == LayerPosition::Before => {
            (doc.node(blend).and_then(|b| b.children()).and_then(|c| c.first()).map(|c| c.id)?, LayerPosition::After)
        }
        RowId::Spine(_) => return None,
    };
    let guides: Vec<usize> = mv.layers.iter().filter_map(|r| if let RowId::Guide(i) = r { Some(*i) } else { None }).collect();
    if !guides.is_empty() {
        // Into a row: that layer, or the layer holding the object. Beside a row: the layer holding the row, as the line
        // shows, so beside a sublayer the guide goes to its parent layer; beside a top-level layer, to that layer.
        let holder = if position == LayerPosition::Into { Some(target) } else { doc.parent_of(target) };
        let layer = doc.layer_containing(holder.unwrap_or(target))?;
        return (guides.len() == mv.layers.len()).then(|| ("guide.setLayer".into(), json!({"indexes": guides, "layer": layer.0})));
    }
    let ids: Vec<u64> = mv.layers.iter().filter_map(|r| if let RowId::Node(id) = r { Some(id.0) } else { None }).collect();
    (ids.len() == mv.layers.len()).then(|| ("layer.move".into(), json!({"ids": ids, "target": target.0, "place": place(position), "copy": mv.copy})))
}

/// The selected art carried by a row's selection square, dropped on `target`: the selection's top
/// objects, as Arrange and Group take them, move there (Alt copies them).
fn art_drop(st: &DocState, payload: &DropPayload, target: NodeId, position: LayerPosition, copy: bool) -> Option<(String, Value)> {
    let art = payload.get::<ArtDrag>().filter(|art| art.document == (st.uid, st.reverts))?;
    let ids: Vec<u64> = st.doc.paint_order(art.ids.iter().copied()).iter().map(|i| i.0).collect();
    Some(("layer.move".into(), json!({"ids": ids, "target": target.0, "place": place(position), "copy": copy})))
}

/// Delete or Backspace in the rows: the layer, group and object rows and the blends of spine rows
/// (`ui.layerDelete`, which asks first when a layer among them holds art), else the ruler guides.
/// Spine rows with guide rows and no other row are the selected blends and guides, which go
/// together in one undo step (`edit.clear` with their ids and the guides, so other selected art
/// stays), outside isolation mode: there guides are not deleted from the rows, so the blends alone
/// go, and guide rows alone do nothing.
fn delete_command(rows: &[LayerRowKey<RowId>], isolated: bool) -> Option<(String, Value)> {
    let row_of = |key: &LayerRowKey<RowId>| if let LayerRowKey::Layer(row) = key { Some(*row) } else { None };
    let kinds = |f: fn(&RowId) -> bool| rows.iter().filter_map(row_of).any(|r| f(&r));
    if !isolated && kinds(|r| matches!(r, RowId::Spine(_))) && kinds(|r| matches!(r, RowId::Guide(_))) && !kinds(|r| matches!(r, RowId::Node(_))) {
        let spines: Vec<u64> = rows.iter().filter_map(row_of).filter_map(|r| if let RowId::Spine(id) = r { Some(id.0) } else { None }).collect();
        return Some(("edit.clear".into(), json!({"ids": spines, "guides": true})));
    }
    let node = |r: RowId| if let RowId::Node(id) | RowId::Spine(id) = r { Some(id.0) } else { None };
    let ids: Vec<u64> = rows.iter().filter_map(row_of).filter_map(node).collect();
    if !ids.is_empty() {
        return Some(("ui.layerDelete".into(), json!({"ids": ids})));
    }
    let guides: Vec<usize> = rows.iter().filter_map(row_of).filter_map(|r| if let RowId::Guide(i) = r { Some(i) } else { None }).collect();
    // In isolation mode guides aren't deleted from the rows, as Delete Selection refuses them there.
    (!isolated && !guides.is_empty()).then(|| ("guide.remove".into(), json!({"indexes": guides})))
}
