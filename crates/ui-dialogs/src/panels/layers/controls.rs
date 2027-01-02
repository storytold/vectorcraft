use craft::behavior::IconId;
use craft::keymap::Mods;
use craft::layers::ui::panel::{LayersDrag, MenuTarget, document_hash};
use craft::layers::ui::tree::LayerRowKey;
use craft::ui::contract::{Entry, Show as _};
use craft::ui::dialog::whole_number;
use craft::ui::display::{Elide, Text};
use craft::ui::menu::{MenuRow, PanelRow};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::sections::{FooterAction, FooterBar};

// PLAN: assumed document-panels-w7's `model` exports `DocLayers` (accessors used here: `doc() -> &Arc<Document>`,
// `state() -> &DocState`, `root() -> Option<NodeId>`, `layers_only() -> bool`, `guides() -> &[usize]`,
// `targets(&MenuTarget<RowId>) -> Vec<u64>`: the ids a menu command acts on) and `RowId::{Node(NodeId), Guide(usize), Spine(NodeId)}`.
use super::model::{DocLayers, FilterObject, FilterState, RowId, names, painted_name, parse_names};
use super::{Arc, Document, HashSet, Node, NodeId, NodeKind, Ui, Value, VectorcraftApp, json};
use crate::panel_drag::PanelDrag;

/// The command of a Save Selection row that recalls one of the document's saved selections.
const RECALL: &str = "ui.layers.recall";
/// The command of the menu's Show Opacity.
const SHOW_OPACITY: &str = "ui.layers.showOpacity";

// The footer's actions, in the order given to the bar.
/// The footer's Delete Selection.
pub const DELETE: usize = 0;
const NEW_LAYER: usize = 1;
const NEW_SUBLAYER: usize = 2;
const MASK: usize = 3;
/// The footer's Locate Object.
pub const LOCATE: usize = 4;

/// One row of the panel menu with the state its command has.
enum Item {
    Separator,
    Command(CommandRef, CommandState),
    Submenu(String, Vec<Item>),
}

impl Item {
    /// The row the dock's panel menu shows for it.
    fn row(&self) -> PanelRow {
        match self {
            Item::Separator => PanelRow::Separator,
            Item::Command(command, _) => PanelRow::Command(command.clone()),
            Item::Submenu(label, items) => PanelRow::Submenu(label.clone().into(), items.iter().map(Item::row).collect()),
        }
    }

    /// Give each command of it and of its submenus its state.
    fn set_states(&self, states: &mut CommandStates) {
        match self {
            Item::Separator => {}
            Item::Command(command, state) => states.set(command.clone(), state.clone()),
            Item::Submenu(_, items) => items.iter().for_each(|item| item.set_states(states)),
        }
    }
}

/// A row running `id` with `params`, shown as `title`.
fn command(id: &str, params: Value, title: &str, enabled: bool) -> Item {
    Item::Command(CommandRef::with_params(id, params), CommandState::new().title(title).enabled(enabled))
}

/// A row running `id` with `params`, shown as `title` and checked when `checked`.
fn toggle(id: &str, params: Value, title: &str, checked: bool) -> Item {
    Item::Command(CommandRef::with_params(id, params), CommandState::new().title(title).checked(checked))
}

/// The rows of the Layers panel menu with their states: what `menu_rows` shows and `menu_states` answers.
fn items(app: &VectorcraftApp) -> Vec<Item> {
    let Some(st) = app.session().active() else { return vec![] };
    let doc = &st.doc;
    let rows = listed_highlighted_rows(st);
    let current = st.current_layer();
    let has_sel = !st.selection.is_empty();
    let isolated = st.isolation.is_some();
    let layers_only = app.layers_panel().layers_only;
    let targets: Vec<NodeId> = if rows.is_empty() { listed_current_layer(st).into_iter().collect() } else { rows.clone() };
    let ids: Vec<u64> = targets.iter().map(|i| i.0).collect();
    let (new_layer_ok, new_sublayer_ok) = (!new_layer_unlisted(st, false, false), !new_layer_unlisted(st, true, false));
    // A copy of the isolated node goes beside it, outside the isolated art.
    let duplicate_ok = !targets.is_empty() && !st.isolation.is_some_and(|r| targets.contains(&r));
    let one_container = match targets.as_slice() {
        [id] => doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })),
        _ => false,
    };
    let release_ok = matches!(targets.as_slice(), [id] if vectorcraft_engine::cmd::can_release_to_layers(doc, *id));
    let build_ok = matches!(targets.as_slice(), [id] if vectorcraft_engine::cmd::can_build_layers(doc, *id));
    let taken = (rows.len() >= 2).then(|| vectorcraft_engine::cmd::rows_taken(&st.doc, &st.highlighted_rows()));
    let first_layer = targets.iter().filter_map(|id| doc.node(*id)).find(|n| n.is_layer());
    let template = first_layer.is_some_and(|l| l.is_template());
    // The top-level layers holding the rows, and the others.
    let kept: HashSet<NodeId> = targets.iter().filter_map(|id| doc.layer_of(*id)).collect();
    let outlined = |l: &Node| matches!(l.kind, NodeKind::Layer { preview: false, .. });
    let (mut other_visible, mut other_preview, mut other_unlocked) = (false, false, false);
    for layer in doc.layers.iter().filter(|l| !kept.contains(&l.id)) {
        other_visible |= layer.visible;
        other_preview |= !outlined(layer);
        other_unlocked |= !layer.locked;
    }
    // The All commands consider nested layers as well as top-level ones.
    let (mut any_hidden, mut any_outlined, mut any_locked) = (false, false, false);
    doc.walk(|n| {
        if n.is_layer() {
            any_hidden |= !n.visible;
            any_outlined |= outlined(n);
            any_locked |= n.locked;
        }
    });
    // Collect for Export uses the canvas selection only when there are no targets.
    let (export_ids, collects) = collect_targets(doc, &ids);
    let export = |multiple: bool| {
        let mut p = json!({ "multiple": multiple });
        if !ids.is_empty() {
            p["ids"] = json!(export_ids);
        }
        p
    };
    let export_ok = if ids.is_empty() { has_sel } else { collects };
    // The rows listed, as for Duplicate Selection. With no row highlighted it takes the selected art.
    let (collect, collect_ok) = if rows.is_empty() {
        (json!({}), vectorcraft_engine::cmd::can_collect_selection(st))
    } else {
        (json!({ "ids": export_ids }), can_collect(st, &export_ids))
    };
    let mut items = vec![
        command("ui.newLayer", json!({}), tl!("New Layer…"), new_layer_ok),
        command("ui.newLayer", json!({"sublayer": true}), tl!("New Sublayer…"), current.is_some() && new_sublayer_ok),
        // The rows listed, so no highlighted row outside the isolated art is copied.
        command("layer.duplicate", json!({ "ids": ids }), tl!("Duplicate Selection"), duplicate_ok),
        command("ui.layerDelete", json!({}), tl!("Delete Selection"), !targets.is_empty()),
        command("ui.layerOptions", json!({}), tl!("Options for Selection…"), !targets.is_empty()),
        Item::Separator,
        command("layer.clippingMask.toggle", json!({}), tl!("Make/Release Clipping Mask"), true),
        Item::Separator,
        if isolated {
            command("object.exitIsolation", json!({}), tl!("Exit Isolation Mode"), true)
        } else {
            command("object.isolate", json!({ "id": targets.first().map(|i| i.0) }), tl!("Enter Isolation Mode"), one_container)
        },
        Item::Separator,
        if layers_only {
            command("layer.locate", json!({"layersOnly": true}), tl!("Locate Layer"), has_sel && super::rows::locate_layer_listed(doc, st.isolation))
        } else {
            command("layer.locate", json!({}), tl!("Locate Object"), has_sel)
        },
        command("layer.selectHighlighted", json!({}), tl!("Select Art of Highlighted Rows"), !rows.is_empty()),
        save_selection(app),
        Item::Separator,
        command("layer.merge", json!({}), tl!("Merge Selected"), taken.is_some_and(|t| t.merge)),
        command("layer.flatten", json!({}), tl!("Flatten Artwork"), doc.mask_edit.is_none()),
        command("layer.collectInNew", collect, tl!("Collect in New Layer"), collect_ok),
        Item::Submenu(
            tl!("Collect for Export").to_string(),
            vec![
                command("ui.collectForExport", export(false), "As Single Asset", export_ok),
                command("ui.collectForExport", export(true), "As Multiple Assets", export_ok),
            ],
        ),
        command("layer.releaseToLayers", json!({}), tl!("Release to Layers (Sequence)"), release_ok),
        command("layer.releaseToLayersBuild", json!({}), tl!("Release to Layers (Build)"), build_ok),
        command("layer.reverse", json!({}), tl!("Reverse Order"), taken.is_some_and(|t| t.reverse)),
        Item::Separator,
        toggle_or_enabled_template(first_layer.is_some(), template),
    ];
    // Each pair reads by state: Hide Others while another layer shows, else Show All Layers. In
    // isolation mode the other layers are outside the isolated art, so the pairs are off.
    items.push(if other_visible {
        command("layer.hideOthers", json!({}), tl!("Hide Others"), !isolated)
    } else {
        command("layer.showAll", json!({}), tl!("Show All Layers"), !isolated && any_hidden)
    });
    items.push(if other_preview {
        command("layer.outlineOthers", json!({}), tl!("Outline Others"), !isolated)
    } else {
        command("layer.previewAll", json!({}), tl!("Preview All Layers"), !isolated && any_outlined)
    });
    items.push(if other_unlocked {
        command("layer.lockOthers", json!({}), tl!("Lock Others"), !isolated)
    } else {
        command("layer.unlockAll", json!({}), tl!("Unlock All Layers"), !isolated && any_locked)
    });
    let remembers = doc.paste_remembers_layers;
    let show_opacity = app.layers_panel().show_opacity;
    items.extend([
        Item::Separator,
        toggle("layer.pasteRemembersLayers", json!({"on": !remembers}), tl!("Paste Remembers Layers"), remembers),
        Item::Separator,
        toggle(SHOW_OPACITY, json!({"on": !show_opacity}), tl!("Show Opacity"), show_opacity),
        command("ui.layersPanelOptions", json!({}), tl!("Panel Options…"), true),
    ]);
    items
}

/// The Template row: enabled with a layer among the targets, checked while the first one is one.
fn toggle_or_enabled_template(enabled: bool, checked: bool) -> Item {
    let state = CommandState::new().title(&*tl!("Template")).enabled(enabled).checked(checked);
    Item::Command(CommandRef::with_params("layer.template", json!({})), state)
}

/// Save Selection › Save Selection…, Update Selection and Edit Selection…, enabled as in the Select
/// menu, then the active document's saved selections: choosing one recalls it.
fn save_selection(app: &VectorcraftApp) -> Item {
    let mut rows: Vec<Item> = [("Save Selection…", "select.save"), ("Update Selection", "select.update"), ("Edit Selection…", "select.editSaved")]
        .into_iter()
        .map(|(label, id)| command(id, json!({}), label, crate::menus::enabled(app, id)))
        .collect();
    if let Some(st) = app.session().active()
        && !st.doc.saved_selections.is_empty()
    {
        rows.push(Item::Separator);
        rows.extend(st.doc.saved_selections.iter().map(|selection| command(RECALL, json!({ "name": selection.name }), &selection.name, true)));
    }
    Item::Submenu(tl!("Save Selection").to_string(), rows)
}

/// The rows of the Layers panel's (≡) menu.
pub fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    items(app).iter().map(Item::row).collect()
}

/// The states of the menu's commands (enabled, checked and the titles that follow the state), for
/// the frame's one set of command states.
pub fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    items(app).iter().for_each(|item| item.set_states(states));
}

/// Run this panel's own menu commands: `ui.layers.recall {name}` recalls a saved selection and
/// `ui.layers.showOpacity {on?}` shows or hides the Opacity control. Answers `None` for any other
/// id. The panel's own command reveals nothing for the selection it makes ([`super::unrevealed`]).
pub fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    match id {
        RECALL => {
            let Some(name) = params.get("name").and_then(Value::as_str) else { return Some(Err("`name` must be a name".into())) };
            Some(super::unrevealed(app, |app| app.run("select.recall", json!({ "name": name }))))
        }
        SHOW_OPACITY => Some(set_show_opacity(app, params)),
        _ => None,
    }
}

/// `ui.layers.showOpacity {on?}`: shows the Opacity control under Search All with `on` true, hides
/// it with false and switches it without `on`. Answers `{on}`.
fn set_show_opacity(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    if !params.is_object() && !params.is_null() {
        return Err("params must be an object or null".into());
    }
    if let Some(key) = params.as_object().and_then(|given| given.keys().find(|key| *key != "on")) {
        return Err(format!("unknown parameter `{key}`; the command takes: on"));
    }
    let on = match params.get("on") {
        None => !app.layers_panel().show_opacity,
        Some(on) => on.as_bool().ok_or("`on` must be true or false")?,
    };
    app.layers_panel_mut().show_opacity = on;
    Ok(json!({ "on": on }))
}

/// What the panel's Opacity control sets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpacityTargets {
    /// The layers, groups and objects whose opacity it shows.
    pub ids: Vec<NodeId>,
    /// Use the engine's mask editing target, which can be a compound member.
    pub masked_object: bool,
    /// Whether it can set them: off when they are all locked, hidden or drawn from a graph design, and with no `ids`.
    pub editable: bool,
}

/// What the panel's Opacity control sets: the highlighted rows, as for the panel's other commands.
/// With no row highlighted it is what the Transparency panel sets with no Appearance row or symbol
/// part active: the object whose opacity mask is edited, else the targeted layer, group or object,
/// else the selected objects. With nothing selected either it is the current layer, whose row the
/// panel then shows highlighted, unless a selected ruler guide's row is. While an opacity mask is
/// edited, the entry that stands for the mask counts as no row. Locked and hidden ones are left out,
/// and so is art a graph draws from a design, which `transparency.set` does not change.
pub fn opacity_targets(st: &vectorcraft_engine::DocState) -> OpacityTargets {
    let mask = st.doc.mask_edit;
    let in_mask = |id: &NodeId| mask.is_none_or(|m| *id != m.layer && st.doc.ancestry(*id).is_some_and(|a| a.contains(&m.layer)));
    let mut rows = listed_highlighted_rows(st);
    rows.retain(in_mask);
    let masked_object = rows.is_empty() && mask.is_some();
    if rows.is_empty() {
        rows = mask.map_or_else(|| st.selection.subjects().to_vec(), |m| vec![m.object]);
        if rows.is_empty() && st.selection.guides.is_empty() {
            rows.extend(listed_current_layer(st));
        }
    }
    let can_edit = st.doc.editable();
    let editable: Vec<NodeId> = rows.iter().copied().filter(|id| can_edit(*id) && !st.doc.is_graph_design_art(*id)).collect();
    if editable.is_empty() {
        OpacityTargets { ids: rows, masked_object, editable: false }
    } else {
        OpacityTargets { ids: editable, masked_object, editable: true }
    }
}

/// An entry of a row menu whose pick is the command `id` with `params`.
fn entry(id: &str, params: Value, label: impl Into<String>, enabled: bool) -> MenuRow<String> {
    Entry::new(CommandRef::with_params(id, params).key(), label.into()).enabled(enabled).into()
}

/// A separator of a row menu.
fn separator() -> MenuRow<String> {
    Entry::<String>::separator().into()
}

/// A row's name cut to 20 characters, as the Duplicate and Delete entries show it.
fn short_name(n: &Node) -> String {
    let raw = painted_name(n, &n.display_name(), crate::i18n::current());
    if raw.chars().count() > 20 { format!("{}…", raw.chars().take(20).collect::<String>()) } else { raw }
}

/// The entries of the menu on a row, with each pick's command as its value. It acts on the
/// highlighted rows when the row is one of them. The panel adds its own Label Color submenu.
pub fn row_menu(tree: &DocLayers, target: &MenuTarget<RowId>) -> Vec<MenuRow<String>> {
    let Some(LayerRowKey::Layer(row)) = &target.row else { return vec![] };
    match row {
        RowId::Guide(i) => guide_menu(tree, *i),
        RowId::Spine(blend) => spine_menu(tree, *blend),
        RowId::Node(id) => object_menu(tree, *id, &tree.targets(target)),
    }
}

/// The entries of a layer, sublayer, group or object row `id`; `ids` are the rows they act on.
fn object_menu(tree: &DocLayers, id: NodeId, ids: &[u64]) -> Vec<MenuRow<String>> {
    let doc = tree.doc();
    let Some(n) = doc.node(id) else { return vec![] };
    let multi = ids.len() > 1;
    if n.is_guide() {
        let any = |f: fn(&Node) -> bool| ids.iter().filter_map(|&id| doc.node(NodeId(id))).any(f);
        let (unlocked, visible) = (any(|n| !n.locked), any(|n| n.visible));
        return vec![
            entry("view.guides.release", json!({ "ids": ids }), if multi { "Release Guides" } else { "Release Guide" }, true),
            entry("layer.duplicate", json!({ "ids": ids }), if multi { "Duplicate Selection" } else { "Duplicate" }, true),
            entry("layer.delete", json!({ "ids": ids }), if multi { "Delete Guides" } else { "Delete Guide" }, true),
            separator(),
            entry("layer.setProps", json!({ "ids": ids, "locked": unlocked }), if unlocked { "Lock" } else { "Unlock" }, true),
            entry("layer.setProps", json!({ "ids": ids, "visible": !visible }), if visible { "Hide" } else { "Show" }, true),
        ];
    }
    let options = if multi {
        "Options for Selection…"
    } else if n.is_layer() {
        "Layer Options…"
    } else {
        "Options…"
    };
    let name = short_name(n);
    let duplicate = if multi { tl!("Duplicate Selection").to_string() } else { format!("{} \"{name}\"", tl!("Duplicate")) };
    let delete = if multi { tl!("Delete Selection").to_string() } else { format!("{} \"{name}\"", tl!("Delete")) };
    let listed: HashSet<NodeId> = ids.iter().map(|&id| NodeId(id)).collect();
    // A copy of the isolated node goes beside it, outside the isolated art.
    let duplicate_ok = !tree.root().is_some_and(|r| ids.contains(&r.0));
    let delete_ok = !doc.layers.iter().all(|l| listed.contains(&l.id));
    // In isolation mode the other layers are outside the isolated art, so these pairs are off.
    let others_ok = tree.root().is_none();
    let (lock, lock_params, lock_ok) = super::rows::multi_others_action(doc, ids, false);
    let (hide, hide_params, hide_ok) = super::rows::multi_others_action(doc, ids, true);
    let lock_label = if lock == "layer.lockOthers" { "Lock Others" } else { "Unlock All Layers" };
    let hide_label = if hide == "layer.hideOthers" { "Hide Others" } else { "Show All Layers" };
    let (export_ids, export_ok) = collect_targets(doc, ids);
    let export = |multiple: bool| json!({ "ids": export_ids, "multiple": multiple });
    // The rows listed: a highlighted row outside the isolated art stays where it is.
    let collect_ids: Vec<u64> = export_ids.iter().copied().filter(|&id| in_isolated_art(tree.state(), NodeId(id))).collect();
    let collect_ok = can_collect(tree.state(), &collect_ids);
    let mut rows = vec![
        entry("ui.layerOptions", json!({ "ids": ids }), options, true),
        entry("layer.duplicate", json!({ "ids": ids }), duplicate, duplicate_ok),
        entry("layer.delete", json!({ "ids": ids }), delete, delete_ok),
        separator(),
        entry(&lock, lock_params, lock_label, lock_ok && others_ok),
        entry(&hide, hide_params, hide_label, hide_ok && others_ok),
        separator(),
        locate_entry(tree),
        separator(),
        entry("layer.collectInNew", json!({ "ids": collect_ids }), tl!("Collect in New Layer").to_string(), collect_ok),
        MenuRow::Submenu(
            tl!("Collect for Export").to_string().into(),
            vec![
                entry("ui.collectForExport", export(false), "As Single Asset", export_ok),
                entry("ui.collectForExport", export(true), "As Multiple Assets", export_ok),
            ],
        ),
    ];
    // The commands plug-in manifests list in this menu (`menu.context`): a submenu per plug-in,
    // each entry running its command on these rows' objects.
    let plugins = crate::plugin::context_commands(vectorcraft_plugins::ContextMenu::Layers, doc, ids);
    if !plugins.is_empty() {
        let groups = plugins
            .into_iter()
            .map(|(name, commands)| {
                let entries = commands.into_iter().map(|c| entry(c.command, json!({ "ids": ids }), c.label, c.enabled)).collect();
                MenuRow::Submenu(name.to_string().into(), entries)
            })
            .collect();
        rows.extend([separator(), MenuRow::Submenu(tl!("Plug-ins").to_string().into(), groups)]);
    }
    rows
}

/// Locate Object, or Locate Layer with Show Layers Only on: it finds the art selected on the canvas, as the panel
/// menu's entry does, whichever row the menu opened on. Off with no art selected.
fn locate_entry(tree: &DocLayers) -> MenuRow<String> {
    let layers_only = tree.layers_only();
    let ok = tree.selects_art() && (!layers_only || super::rows::locate_layer_listed(tree.doc(), tree.root()));
    entry("layer.locate", json!({ "layersOnly": layers_only }), if layers_only { "Locate Layer" } else { "Locate Object" }, ok)
}

/// The entries of ruler guide row `i`: they act on the selected guides when it is one of them.
fn guide_menu(tree: &DocLayers, i: usize) -> Vec<MenuRow<String>> {
    let doc = tree.doc();
    let guides = doc.ruler_guides();
    let Some(g) = guides.get(i) else { return vec![] };
    let selected = tree.guides().contains(&i);
    let editable = doc.guide_editable(g);
    let acts: Vec<usize> = if selected { tree.guides().to_vec() } else { vec![i] };
    let nodes: Vec<u64> = acts.iter().filter_map(|&idx| guides.get(idx)?.id.map(|id| id.0)).collect();
    let node = g.id.and_then(|id| doc.node(id));
    let (visible, locked) = (node.is_none_or(|n| n.visible), node.is_some_and(|n| n.locked));
    let release = if acts.len() > 1 { json!({}) } else { json!({ "index": i }) };
    vec![
        entry("layer.setProps", json!({ "ids": nodes, "visible": !visible }), if visible { "Hide" } else { "Show" }, !nodes.is_empty()),
        entry("layer.setProps", json!({ "ids": nodes, "locked": !locked }), if locked { "Unlock" } else { "Lock" }, !nodes.is_empty()),
        separator(),
        entry("view.guides.release", release, "Release Guides", editable),
        entry("guide.remove", json!({ "indexes": acts }), "Delete", editable),
        separator(),
        locate_entry(tree),
    ]
}

/// The entries of the spine row of blend `blend`. They act on the selection, which the row's press
/// makes the blend (a click selects it), as the Object menu's blend commands do.
// PLAN: assumed document-panels-w7 selects the blend on the row's secondary press: a menu pick is one command, so it cannot select first.
fn spine_menu(tree: &DocLayers, blend: NodeId) -> Vec<MenuRow<String>> {
    let doc = tree.doc();
    let editable = (doc.editable())(blend);
    let has_spine = !matches!(doc.node(blend).map(|n| &n.kind), Some(NodeKind::Blend { spec, .. }) if spec.no_spine);
    vec![
        entry("select.set", json!({ "ids": [blend.0] }), "Select", editable),
        entry("ui.blendOptions", json!({}), "Blend Options…", editable),
        separator(),
        entry("object.blend.reverseSpine", json!({}), "Reverse Spine", editable && has_spine),
        entry("object.blend.reverseFrontToBack", json!({}), "Reverse Front to Back", editable),
        entry("object.blend.expand", json!({}), "Expand", editable),
        entry("object.blend.release", json!({}), "Release", editable),
        separator(),
        locate_entry(tree),
    ]
}

/// What was dropped on a footer action.
pub(super) enum FooterPayload<'a> {
    /// Rows of the panel.
    Rows(&'a [&'a RowId]),
    /// The target circle of an appearance (its node id).
    Appearance(u64),
}

/// The node ids and the ruler guide indexes among `keys`.
fn row_ids(keys: &[&RowId]) -> (Vec<u64>, Vec<usize>) {
    let (mut nodes, mut guides) = (vec![], vec![]);
    for key in keys {
        match key {
            RowId::Node(id) | RowId::Spine(id) => nodes.push(id.0),
            RowId::Guide(i) => guides.push(*i),
        }
    }
    (nodes, guides)
}

/// The command a press of footer action `index` runs, with the modifiers held at the press. Delete
/// with no row highlighted deletes the selected art and ruler guides. New Layer: Alt asks for its
/// options first, Ctrl/Cmd puts it on top of every layer, Ctrl/Cmd+Alt directly below the current
/// layer. New Sublayer: Alt asks for its options first, Ctrl/Cmd+Alt puts it under the layer's contents.
pub fn footer_pick(tree: &DocLayers, index: usize, mods: Mods) -> Option<(String, Value)> {
    let (id, params) = match index {
        DELETE => {
            let st = tree.state();
            if listed_highlighted_rows(st).is_empty() && st.selection.has_objects_or_guides() {
                ("edit.clear", json!({}))
            } else {
                ("ui.layerDelete", json!({}))
            }
        }
        NEW_LAYER => match (mods.alt, mods.cmd) {
            (true, true) => ("layer.new", json!({"below": true})),
            (true, false) => ("ui.newLayer", json!({})),
            _ => ("layer.new", json!({"top": mods.cmd})),
        },
        NEW_SUBLAYER => match (mods.alt, mods.cmd) {
            (true, true) => ("layer.newSublayer", json!({"bottom": true})),
            (true, false) => ("ui.newLayer", json!({"sublayer": true})),
            _ => ("layer.newSublayer", json!({})),
        },
        MASK => ("layer.clippingMask.toggle", json!({})),
        LOCATE => ("layer.locate", json!({ "layersOnly": tree.layers_only() })),
        _ => return None,
    };
    Some((id.into(), params))
}

/// The command for `drop` dropped on footer action `index`: rows on Delete delete them (the node
/// rows, else the ruler guides), rows on New Layer duplicate them (not the isolated node, not
/// guides), an appearance's target circle on Delete reduces it to one fill and one stroke.
pub(super) fn footer_drop(tree: &DocLayers, index: usize, drop: FooterPayload<'_>) -> Option<(String, Value)> {
    match (index, drop) {
        (DELETE, FooterPayload::Rows(keys)) => {
            let (nodes, guides) = row_ids(keys);
            if !nodes.is_empty() {
                Some(("ui.layerDelete".into(), json!({ "ids": nodes })))
            } else if !guides.is_empty() {
                Some(("guide.remove".into(), json!({ "indexes": guides })))
            } else {
                None
            }
        }
        (NEW_LAYER, FooterPayload::Rows(keys)) => {
            let (nodes, _) = row_ids(keys);
            let isolated = tree.root().is_some_and(|r| nodes.contains(&r.0));
            (!nodes.is_empty() && !isolated).then(|| ("layer.duplicate".into(), json!({ "ids": nodes })))
        }
        (DELETE, FooterPayload::Appearance(id)) => Some(("appearance.reduceToBasic".into(), json!({ "ids": [id] }))),
        _ => None,
    }
}

/// The panel's footer: the layer count and the buttons. A press or a drop adds its command to `out`.
pub fn footer(tree: &DocLayers, ui: &mut Ui, out: &mut Vec<(String, Value)>) {
    let st = tree.state();
    let mods = ui.input(|i| i.modifiers);
    // In isolation mode New Layer and New Sublayer are off while the layer they make would be
    // outside the isolated art, where the panel does not list it.
    let new_layer_ok = !new_layer_unlisted(st, false, mods.command && !mods.alt);
    let new_sublayer_ok = !new_layer_unlisted(st, true, false);
    let layers_only = tree.layers_only();
    let locate_ok = tree.selects_art() && (!layers_only || super::rows::locate_layer_listed(tree.doc(), tree.root()));
    let rows = listed_highlighted_rows(st);
    let delete_ok = if rows.is_empty() && st.selection.has_objects_or_guides() {
        true
    } else {
        let targets = if rows.is_empty() { listed_current_layer(st).into_iter().collect() } else { rows };
        !targets.is_empty() && st.doc.layers.iter().any(|layer| !targets.contains(&layer.id))
    };
    let root = tree.root();
    let icon = |name: &'static str| IconSpec::svg(IconId::new(name));
    let document = document_hash((st.uid, st.reverts));
    let own = move |drag: &LayersDrag<RowId>| drag.document() == Some(document);
    let duplicate = move |drag: &LayersDrag<RowId>| {
        let (nodes, guides) = row_ids(&drag.layers());
        own(drag) && !nodes.is_empty() && guides.is_empty() && !root.is_some_and(|r| nodes.contains(&r.0))
    };
    let (uid, reverts) = (st.uid, st.reverts);
    let actions = [
        FooterAction::new(icon("trash-2"), tl!("Delete Selection").to_string())
            .enabled(delete_ok)
            .takes_drops_disabled(true)
            .accepts_drops(move |d: &LayersDrag<RowId>| own(d) && !d.layers().is_empty())
            .also_accepts_drops(move |d: &PanelDrag| d.appearance_for(uid, reverts).is_some()),
        FooterAction::new(icon("dc-new-item"), tl!("Create New Layer").to_string()).enabled(new_layer_ok).accepts_drops(duplicate),
        FooterAction::new(icon("dc-new-sublayer"), tl!("Create New Sublayer").to_string()).enabled(new_sublayer_ok),
        FooterAction::new(icon("dc-clipping-mask"), tl!("Make/Release Clipping Mask").to_string())
            .enabled(vectorcraft_engine::cmd::can_toggle_layer_clip(st)),
        FooterAction::new(icon("search"), if layers_only { tl!("Locate Layer").to_string() } else { tl!("Locate Object").to_string() })
            .enabled(locate_ok),
    ];
    let count = crate::i18n::tn(tree.doc().layers.len() as u64, "{n} Layer", "{n} Layers").to_string();
    // The count is a unit of the footer's row, centred on its buttons' line in the text ink.
    let (output, _) = FooterBar::actions(actions).at_start(0).show_footer_leading(ui, |ui, _| {
        Text::new(count.clone()).elide(Elide::End).show(ui);
    });
    // The footer runs twice per pass: the sizing pass measures it and must report nothing.
    if ui.is_sizing_pass() {
        return;
    }
    out.extend(output.picked.and_then(|index| footer_pick(tree, index, output.mods)));
    if let Some(drop) = &output.dropped {
        let run = if let Some(d) = drop.payload::<LayersDrag<RowId>>().filter(|d| own(d)) {
            footer_drop(tree, drop.index, FooterPayload::Rows(&d.layers()))
        } else if let Some(source) = drop.payload::<PanelDrag>().and_then(|d| d.appearance_for(st.uid, st.reverts)) {
            footer_drop(tree, drop.index, FooterPayload::Appearance(source.0))
        } else {
            None
        };
        out.extend(run);
    }
}

/// `ui.layerDelete {ids?|id?, doc?, reverts?, confirmed?}`: Delete Selection as the Layers panel runs it (the
/// trash button, rows dropped on it, the panel menu, Delete and Backspace), on the rows
/// `layer.delete` takes (default: the highlighted rows, else the current layer; in isolation mode a
/// current layer outside the isolated art is an error). When a layer or sublayer among them holds art (an object other than a
/// guide, hidden, locked and nested ones included), it asks first: OK deletes those rows, by id, in
/// the same document (`doc`, its uid, and `reverts`, its saved-content generation, with `confirmed`).
/// Switching documents or reverting the drawing invalidates the approval. In isolation mode a row
/// outside the isolated art is an error. Other rows, and rows `layer.delete` refuses (an unknown id, every top-level layer,
/// an object on a locked artboard), go to `layer.delete` at once. → `layer.delete`'s result, or null while the question is open
pub fn delete(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    super::unrevealed(app, |app| delete_rows(app, p))
}

/// [`delete`], which locates nothing.
fn delete_rows(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let confirmed = crate::menus::opt_bool(p, "confirmed")?.unwrap_or(false);
    let opening = |key| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => whole_number::<u64>(v).map(Some).ok_or_else(|| format!("`{key}` must be a whole number of 0 or more")),
    };
    let doc = opening("doc")?;
    let reverts = opening("reverts")?;
    let st = app.session().active().ok_or("no document open")?;
    if doc.is_some_and(|d| d != st.uid) {
        return Err("the active document changed while the question was open; nothing was deleted".into());
    }
    if reverts.is_some_and(|reverts| reverts != st.reverts) {
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
    }
    // The rows given, for `layer.delete`: an id written `4.0` as `4`, and a value that is no whole number as it is.
    let integer = |value: &Value| whole_number::<u64>(value).map_or_else(|| value.clone(), Value::from);
    let rows: serde_json::Map<String, Value> = ["ids", "id"]
        .into_iter()
        .filter_map(|key| {
            let value = match (key, p.get(key)?) {
                ("ids", Value::Array(ids)) => Value::Array(ids.iter().map(integer).collect()),
                ("id", value) => integer(value),
                (_, value) => value.clone(),
            };
            Some((key.to_owned(), value))
        })
        .collect();
    // An id the engine refuses: `layer.delete` gives the error, and deletes nothing.
    let row = |v: &Value| v.as_u64().map(NodeId).filter(|id| st.doc.node(*id).is_some_and(|n| !n.is_ruler_guide()));
    let ids: Option<Vec<NodeId>> = match (rows.get("ids"), rows.get("id")) {
        (Some(v), _) => v.as_array().and_then(|a| a.iter().map(row).collect()),
        (None, Some(v)) => row(v).map(|id| vec![id]),
        (None, None) => {
            let rows = listed_highlighted_rows(st);
            // Selected ruler guides or blends, not the current layer, are what the panel shows
            // selected: they go as the trash deletes them (#10599). In isolation mode only blends in
            // the isolated art go this way; guides there are refused below, as before.
            let isolating = st.isolation.is_some_and(|i| st.doc.node(i).is_some());
            let guides = !st.selection.guides.is_empty();
            if rows.is_empty() && !confirmed && (guides || selects_a_blend(st)) && !(isolating && guides) && selected_blends_are_isolated_art(st) {
                return app.run("edit.clear", json!({}));
            }
            if rows.is_empty() && st.current_layer().is_some() && listed_current_layer(st).is_none() {
                return Err("the object is outside the isolated group".into());
            }
            Some(if rows.is_empty() { st.current_layer().into_iter().collect() } else { rows })
        }
    };
    // Isolation mode can start while rows are dragged to the trash or while the question is open:
    // nothing is deleted when a row is outside the isolated art.
    if ids.as_ref().is_some_and(|ids| ids.iter().any(|id| !in_isolated_art(st, *id))) {
        return Err("the object is outside the isolated group".into());
    }
    let ids = match ids {
        // Confirmed without rows given: the rows the panel lists, not every highlighted row.
        Some(ids) if confirmed && rows.is_empty() => return app.run("layer.delete", json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })),
        Some(ids) if !confirmed => ids,
        _ => return app.run("layer.delete", Value::Object(rows)),
    };
    let listed: HashSet<NodeId> = ids.iter().copied().collect();
    let mut roots = vec![];
    row_roots(&st.doc.layers, &listed, &mut roots);
    let every_layer = st.doc.layers.iter().all(|l| listed.contains(&l.id));
    if every_layer || !roots.iter().any(|n| n.is_layer() && holds_art(n)) {
        return app.run("layer.delete", json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }));
    }
    // `layer.delete` refuses these objects, and with them the rows, so there is nothing to ask.
    let held = st.doc.locked_artboards().held_in(&ids, 20);
    if !held.is_empty() {
        return app.run("layer.delete", json!({ "ids": held.iter().map(|i| i.0).collect::<Vec<_>>() }));
    }
    let message = match roots.as_slice() {
        [n] if n.is_layer() => tl!("Delete this layer and its artwork?"),
        _ => tl!("Delete the selected items and their artwork?"),
    };
    let params = json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "doc": st.uid, "reverts": st.reverts, "confirmed": true});
    crate::confirm::ask(app, message, "", "ui.layerDelete", params);
    Ok(Value::Null)
}

/// Whether `id` is the isolated node or inside it: a row the panel can list. Always true outside
/// isolation mode.
fn in_isolated_art(st: &vectorcraft_engine::DocState, id: NodeId) -> bool {
    let root = st.isolation.filter(|i| st.doc.node(*i).is_some());
    root.is_none_or(|r| st.doc.ancestry(id).is_some_and(|a| a.contains(&r)))
}

/// Whether every selected blend is in the isolated art (always outside isolation mode).
fn selected_blends_are_isolated_art(st: &vectorcraft_engine::DocState) -> bool {
    st.selection
        .objects
        .iter()
        .filter(|id| st.doc.node(**id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. })))
        .all(|id| in_isolated_art(st, *id))
}

/// Whether a blend is selected: the panel shows its spine's row selected.
fn selects_a_blend(st: &vectorcraft_engine::DocState) -> bool {
    st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. })))
}

/// The highlighted rows the panel lists: in isolation mode only those in the isolated art.
fn listed_highlighted_rows(st: &vectorcraft_engine::DocState) -> Vec<NodeId> {
    st.highlighted_rows().into_iter().filter(|id| in_isolated_art(st, *id)).collect()
}

/// The current layer, which the panel's commands act on when no row is highlighted. In isolation
/// mode it is None unless the layer is inside the isolated art, the only art the panel lists.
fn listed_current_layer(st: &vectorcraft_engine::DocState) -> Option<NodeId> {
    st.current_layer().filter(|l| in_isolated_art(st, *l))
}

/// In isolation mode, whether the layer that New Layer (`sublayer` false; `top`: on top of every
/// layer) or New Sublayer makes would be outside the isolated art, where the panel does not list
/// it. New Layer goes beside the current layer, New Sublayer into the layer of the last highlighted
/// row, else into the current layer, as `layer.new` and `layer.newSublayer` place them. Both are refused
/// while an opacity mask is edited: the isolated layer of the mask takes no sublayer.
pub fn new_layer_unlisted(st: &vectorcraft_engine::DocState, sublayer: bool, top: bool) -> bool {
    if st.doc.mask_edit.is_some() {
        return true;
    }
    let Some(root) = st.isolation.filter(|i| st.doc.node(*i).is_some()) else { return false };
    if sublayer {
        let row = st.highlighted_rows().last().and_then(|r| st.doc.layer_containing(*r));
        !row.or(st.current_layer()).is_some_and(|p| in_isolated_art(st, p))
    } else {
        top || !st.current_layer().is_some_and(|c| c != root && in_isolated_art(st, c))
    }
}

/// The rows among `nodes` (and the rows inside them) that are in `listed` and not inside another
/// listed row, top-level first.
fn row_roots<'a>(nodes: &'a [Arc<Node>], listed: &HashSet<NodeId>, out: &mut Vec<&'a Node>) {
    for n in nodes {
        if out.len() == listed.len() {
            return;
        }
        if listed.contains(&n.id) {
            out.push(n);
        } else if let Some(children) = n.children() {
            row_roots(children, listed, out);
        }
    }
}

/// Whether a layer holds art: an object other than a guide, in it or in one of its sublayers.
fn holds_art(layer: &Node) -> bool {
    layer.children().into_iter().flatten().any(|c| if c.is_layer() { holds_art(c) } else { !c.is_guide() })
}

/// The rows among `ids` that Collect for Export sends to `assets.add` and Collect in New Layer to
/// `layer.collectInNew`, which refuse ruler guides, and whether `assets.add` finds art to collect under any of them
/// ([`vectorcraft_engine::cmd::collects_art`]).
fn collect_targets(doc: &Document, ids: &[u64]) -> (Vec<u64>, bool) {
    let rows: Vec<u64> = ids.iter().copied().filter(|&id| doc.node(NodeId(id)).is_some_and(|n| !n.is_ruler_guide())).collect();
    let collects = rows.iter().any(|&id| vectorcraft_engine::cmd::collects_art(doc, NodeId(id)));
    (rows, collects)
}

/// Whether Collect in New Layer is on for the rows `ids`, in the panel menu and the row menu.
fn can_collect(st: &vectorcraft_engine::DocState, ids: &[u64]) -> bool {
    let ids: Vec<NodeId> = ids.iter().map(|&id| NodeId(id)).collect();
    vectorcraft_engine::cmd::can_collect_in_new(st, &ids)
}

/// `ui.layersExpand {ids?, open?}`: open (or close) rows of the active document's Layers panel;
/// without `ids`, every row that holds others.
pub fn expand(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let st = app.session().active().ok_or("no document open")?;
    let open = p.get("open").and_then(Value::as_bool).unwrap_or(true);
    let ids: Vec<u64> = match p.get("ids").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_u64).filter(|i| st.doc.node(NodeId(*i)).is_some()).collect(),
        None => {
            let mut v = vec![];
            st.doc.walk(|n| {
                if n.is_container() {
                    v.push(n.id.0);
                }
            });
            v
        }
    };
    let st = app.session_mut().active_mut().ok_or("no document open")?;
    for i in &ids {
        st.layers_open.set(NodeId(*i), open);
    }
    Ok(json!({ "count": ids.len() }))
}

/// `ui.layersFilter {objects?, layers?}`: set the Layers panel's Filter, `objects` to the object
/// kinds ticked under By Object and `layers` to the row states ticked under By Layer, by parameter
/// name ([`FilterObject::ALL`], [`FilterState::ALL`]). A key left out or set to null keeps its list; any
/// other value that is not an array of those names is an error, and then nothing changes. The
/// panel deselects nothing.
/// → {objects, layers}
pub fn set_filter(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let objects = parse_names(p, "objects", &FilterObject::ALL)?;
    let layers = parse_names(p, "layers", &FilterState::ALL)?;
    let f = app.layers_filter_mut();
    if let Some(objects) = objects {
        f.objects = objects;
    }
    if let Some(layers) = layers {
        f.states = layers;
    }
    Ok(json!({"objects": names(&FilterObject::ALL, &f.objects), "layers": names(&FilterState::ALL, &f.states)}))
}
