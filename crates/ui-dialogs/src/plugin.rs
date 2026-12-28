//! What the dialogs and panels of this crate use of the app's `dialogs::plugin`.

use crate::i18n::LangExt as _;
use serde_json::{Map, Value, json};
use vectorcraft_plugins::{ContextMenu, ContextWhen, Kind, permissions, registry};

/// The command that runs a plug-in's command.
pub const CMD: &str = "plugin.run";

/// The UI language's code, which a plug-in's translations are looked up under
/// ([`vectorcraft_plugins::translations`]): plug-in text comes from the plug-in, never from the
/// app's catalogs.
pub fn lang() -> &'static str {
    crate::i18n::current().code()
}

/// Plug-in `id`'s name in the UI language as menus show it, without a trailing ellipsis (`None`
/// while no such plug-in is installed).
pub fn shown_name(id: &str) -> Option<String> {
    registry::get(id).map(|p| p.manifest().shown_name(lang()).trim_end_matches('…').to_string())
}

/// The name of live effect `effect` (an effect id) in the UI language when a plug-in gives it
/// ([`shown_name`]); `None` for a built-in effect.
pub fn effect_name(effect: &str) -> Option<String> {
    vectorcraft_plugins::effect::plugin_id(effect).and_then(shown_name)
}

/// A menu label for plug-in `name`: with an ellipsis when it opens a dialog.
pub fn label(name: &str, has_params: bool) -> &'static str {
    let dots = if has_params && !name.ends_with('…') { "…" } else { "" };
    registry::intern(&format!("{name}{dots}"))
}

/// Does condition `when` of a context menu item hold for objects `ids` of `doc` (the selection on
/// the canvas, the clicked rows in the Layers panel)? `selection`: one or more; `oneObject`: one,
/// which is not a layer; `typeObject`: one of them is a type object; `layerRow`: each is a layer or
/// sublayer. Without a condition the item can always be chosen.
pub fn context_holds(doc: &vectorcraft_doc::Document, ids: &[u64], when: Option<ContextWhen>) -> bool {
    let nodes = || ids.iter().filter_map(|id| doc.node(vectorcraft_doc::NodeId(*id)));
    match when {
        None => true,
        Some(ContextWhen::Selection) => !ids.is_empty(),
        Some(ContextWhen::OneObject) => ids.len() == 1 && nodes().count() == 1 && nodes().all(|n| !n.is_layer()),
        Some(ContextWhen::TypeObject) => nodes().any(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Text(_))),
        Some(ContextWhen::LayerRow) => !ids.is_empty() && nodes().count() == ids.len() && nodes().all(|n| n.is_layer()),
    }
}

/// One plug-in command of a context menu: its label (with an ellipsis when it has parameters), its
/// command id and whether its condition holds.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextCommand {
    /// The label, with an ellipsis when the command has parameters.
    pub label: &'static str,
    /// The command's id in the plug-in.
    pub command: &'static str,
    /// Whether the command's condition holds.
    pub enabled: bool,
}

/// The plug-in commands context menu `menu` lists for objects `ids` of `doc`
/// ([`vectorcraft_plugins::Command::context`]): for each filter or live effect, in plug-in id
/// order, its name as it is and its commands in manifest order, each enabled only while its `when`
/// holds ([`context_holds`]).
pub fn context_commands(menu: ContextMenu, doc: &vectorcraft_doc::Document, ids: &[u64]) -> Vec<(&'static str, Vec<ContextCommand>)> {
    registry::list()
        .iter()
        .filter(|p| matches!(p.manifest().kind, Kind::Filter | Kind::Effect))
        .filter_map(|p| {
            let m = p.manifest();
            let commands: Vec<ContextCommand> = m
                .context_commands(menu)
                .map(|(c, when)| ContextCommand {
                    label: label(&c.shown_label(), !c.params.is_empty()),
                    command: registry::intern(&vectorcraft_engine::cmd::plugin::command_id(&m.id, &c.id)),
                    enabled: context_holds(doc, ids, when),
                })
                .collect();
            let name = registry::intern(&permissions::display_text(m.name.trim(), permissions::MAX_SHOWN_NAME));
            (!commands.is_empty()).then_some((name, commands))
        })
        .collect()
}

/// The command a filter dialog runs and its params: `plugin.run` for the filter's own dialog, else
/// its plug-in command, given objects `ids` when a context menu opened it.
pub fn command(plugin: &str, command: Option<&str>, ids: Option<&Value>, values: Map<String, Value>, use_selection: bool) -> (String, Value) {
    match (command, ids) {
        (None, _) if use_selection => (CMD.to_string(), json!({"id": plugin, "params": values, "useSelection": true})),
        (None, None) => (CMD.to_string(), json!({"id": plugin, "params": values})),
        (None, Some(ids)) => (CMD.to_string(), json!({"id": plugin, "ids": ids, "params": values})),
        (Some(c), Some(ids)) => (c.to_string(), json!({"ids": ids, "params": values})),
        (Some(c), None) => (c.to_string(), json!({"params": values})),
    }
}
