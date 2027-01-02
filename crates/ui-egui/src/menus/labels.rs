use super::slots::{perspective_grid, recent_slot, saved_selection_name, saved_selection_slot, saved_view, saved_view_slot};
use super::state::{command_chords, command_shortcuts, hidden_when_disabled};
use super::tree::menu_tree;
use super::ui_commands::UI_COMMANDS;
use super::{Node, Value, VectorcraftApp, unbound};
use crate::panels::{action_studio, option_rows};
use craft::keymap::{Chord, CommandRef};
use std::sync::Arc;
use vectorcraft_engine::cmd::prefscmds::PREF_CATEGORIES;

/// Label for toggles whose text flips (Outline/Preview, Hide/Show …).
pub fn dynamic_label(app: &VectorcraftApp, id: &str, label: &str) -> String {
    if id == "window.workspace.reset" {
        return format!("Reset {}", crate::workspaces::current_name(&app.ui));
    }
    flip_label(app, id).or_else(|| slot_label(app, id)).or_else(|| command_label(app, id, label)).unwrap_or_else(|| label.into())
}

/// An item whose label names what choosing it does: its command id, its label while the state is on, its label while
/// the state is off, and the state.
type Flip = (&'static str, &'static str, &'static str, fn(&VectorcraftApp) -> bool);

/// The View and Type menu items and the panel menu rows ([`option_rows`]) whose label flips between Hide and Show
/// (Outline and Preview, Lock and Unlock Guides, …). In checkmark mode, their off-state label stays visible and the
/// check shows the state.
const FLIPS: &[Flip] = &[
    ("view.outline", "Preview", "Outline", |app| app.outline_view()),
    ("view.edges", "Hide Edges", "Show Edges", |app| app.ui.view.edges),
    ("view.template", "Hide Template", "Show Template", |app| app.ui.view.templates),
    ("view.cornerWidget", "Hide Corner Widget", "Show Corner Widget", |app| app.ui.view.corner_widgets),
    ("view.shapeWidgets", "Hide Shape Widgets", "Show Shape Widgets", |app| app.ui.view.shape_widgets),
    ("view.textThreads", "Hide Text Threads", "Show Text Threads", |app| app.ui.view.text_threads),
    ("type.hiddenCharacters", "Hide Hidden Characters", "Show Hidden Characters", |app| app.ui.view.hidden_chars),
    ("view.gradientAnnotator", "Hide Gradient Annotator", "Show Gradient Annotator", |app| app.ui.view.gradient_annotator),
    ("view.livePaintGaps", "Hide Live Paint Gaps", "Show Live Paint Gaps", |app| app.ui.view.live_paint_gaps),
    ("view.curvatureComb", "Hide Curvature Comb", "Show Curvature Comb", |app| app.ui.view.curvature_comb),
    ("view.fontMetricGuides", "Hide Font Metric Guides", "Show Font Metric Guides", |app| app.ui.view.font_metric_guides),
    ("view.objectCenters", "Hide Object Centers", "Show Object Centers", |app| app.ui.view.object_centers),
    ("view.artboards", "Hide Artboards", "Show Artboards", |app| app.ui.view.artboards),
    ("view.rulers", "Hide Rulers", "Show Rulers", |app| app.ui.view.rulers),
    ("view.videoRulers", "Hide Video Rulers", "Show Video Rulers", |app| app.ui.view.video_rulers && app.ui.view.rulers),
    ("view.globalRulers", "Change to Artboard Rulers", "Change to Global Rulers", |app| {
        app.session.active().is_some_and(|d| d.doc.rulers == vectorcraft_doc::RulerMode::Global)
    }),
    ("view.boundingBox", "Hide Bounding Box", "Show Bounding Box", |app| app.ui.view.bounding_box),
    ("view.transparencyGrid", "Hide Transparency Grid", "Show Transparency Grid", |app| {
        let session = &app.session;
        session.active().is_some_and(|d| d.transparency_grid_enabled(session.prefs.transparency_grid_by_default))
    }),
    ("view.showMissingLinks", "Hide Missing Links", "Show Missing Links", |app| app.session.active().is_some_and(|d| d.show_missing_links)),
    ("view.guides", "Hide Guides", "Show Guides", |app| app.ui.view.guides),
    ("view.grid", "Hide Grid", "Show Grid", |app| app.ui.view.grid),
    ("view.guides.lock", "Unlock Guides", "Lock Guides", |app| app.session.guides_locked()),
    ("view.slices.hide", "Show Slices", "Hide Slices", |app| app.session.slices_hidden()),
    ("view.printTiling", "Hide Print Tiling", "Show Print Tiling", |app| app.session.active().is_some_and(|d| d.print_tiling)),
    ("perspective.grid.show", "Hide Grid", "Show Grid", |app| perspective_grid(app).is_some_and(|g| g.visible)),
    ("perspective.grid.rulers", "Hide Rulers", "Show Rulers", |app| perspective_grid(app).is_some_and(|g| g.rulers)),
    ("perspective.grid.lock", "Unlock Grid", "Lock Grid", |app| perspective_grid(app).is_some_and(|g| g.locked)),
    (option_rows::CONTOUR_GRADIENT, "Hide Contour Gradient Type", "Show Contour Gradient Type", |app| app.session.prefs.show_contour_gradient),
    (option_rows::OUTSIDE_EDGES, "Hide Outside Edge Align Buttons", "Show Outside Edge Align Buttons", |app| app.session.prefs.align_outside_edges),
    (option_rows::PUSH_TOGETHER, "Hide Push Together Buttons", "Show Push Together Buttons", |app| app.session.prefs.align_push_together),
    (option_rows::EAST_ASIAN, "Hide East Asian Options", "Show East Asian Options", |app| app.session.prefs.show_east_asian_options),
    (option_rows::INDIC, "Hide Indic Options", "Show Indic Options", |app| app.session.prefs.show_indic_options),
];

/// The other items whose label names what choosing them does now. They have no check, so their label switches in
/// checkmark mode too.
const SWITCHES: &[Flip] = &[
    ("select.globalEdit", "Stop Global Edit", "Start Global Edit", |app| app.session.active().is_some_and(|d| d.global_edit.is_some())),
    (action_studio::TOGGLE_RECORDING, "Pause Recording", "Resume Recording", |app| {
        app.session.active().is_some_and(|d| !d.action_studio.recording_paused)
    }),
    // Edit Contents reads Edit Envelope while the contents of the first selected envelope are being edited, which the
    // command goes by.
    ("object.envelope.editContents", "Edit Envelope", "Edit Contents", |app| {
        app.session.active().filter(|st| st.selection.symbol_part.is_none()).is_some_and(|st| {
            let mut find = st.doc.nearest_finder();
            let envelope = |n: &vectorcraft_doc::Node| matches!(n.kind, vectorcraft_doc::NodeKind::Envelope { .. });
            let first = st.selection.objects.iter().find_map(|id| find.nearest(*id, envelope));
            first.is_some_and(|e| matches!(e.kind, vectorcraft_doc::NodeKind::Envelope { editing: true, .. }))
        })
    }),
    // The tabs after a tab are on its left where the strip runs from the right.
    ("file.closeToTheRight", "Close to the Left", "Close to the Right", |app| app.ui_direction().is_rtl()),
];

/// The [`FLIPS`] or [`SWITCHES`] entry of item `id`.
fn action(id: &str) -> Option<&'static Flip> {
    flip(id).or_else(|| SWITCHES.iter().find(|f| f.0 == id))
}

/// The [`FLIPS`] entry of item `id`.
fn flip(id: &str) -> Option<&'static Flip> {
    FLIPS.iter().find(|f| f.0 == id)
}

/// Whether item `id` belongs to the show/hide-style toggles ([`FLIPS`]).
pub(super) fn flips_label(id: &str) -> bool {
    flip(id).is_some()
}

/// The state the label of item `id` follows (the rulers show, the document is in Outline), for a [`FLIPS`] item;
/// `None` for any other item.
pub(crate) fn flip_state(app: &VectorcraftApp, id: &str) -> Option<bool> {
    flip(id).map(|f| (f.3)(app))
}

/// The state that says what choosing item `id` of [`FLIPS`] or [`SWITCHES`] does now; `None` for any other item.
pub(crate) fn action_state(app: &VectorcraftApp, id: &str) -> Option<bool> {
    action(id).map(|f| (f.3)(app))
}

/// The two English labels of item `id` of [`FLIPS`] or [`SWITCHES`], each naming what choosing the item does: the one
/// while its state is on (Hide Rulers), then the one while it is off (Show Rulers). `None` for any other item.
pub(crate) fn actions(id: &str) -> Option<[&'static str; 2]> {
    action(id).map(|&(_, on, off, _)| [on, off])
}

/// Whether the label of item `id` of [`SWITCHES`] names a side of the tab strip. The direction of the interface gives the
/// side, and choosing the item does not change it.
pub(crate) fn names_side(id: &str) -> bool {
    id == "file.closeToTheRight"
}

/// The label item `id` of [`FLIPS`] shows now.
fn flip_label(app: &VectorcraftApp, id: &str) -> Option<String> {
    flip(id).map(|&(_, on, off, state)| {
        if app.session.prefs.menu_toggle_checkmarks {
            match id {
                "view.slices.hide" => on,
                "view.globalRulers" => "Global Rulers",
                _ => off,
            }
        } else if state(app) {
            on
        } else {
            off
        }
        .to_string()
    })
}

/// The menu slots that show a name: recent fonts, saved views and selections, recent files, libraries and presets.
fn slot_label(app: &VectorcraftApp, id: &str) -> Option<String> {
    let text: String = match id {
        id if id.starts_with("type.recentFont") => {
            let n: usize = id["type.recentFont".len()..].parse().unwrap_or(0);
            n.checked_sub(1).and_then(|i| app.recent_fonts().get(i)).cloned().unwrap_or_else(|| "—".into())
        }
        id if saved_view_slot(id).is_some() => saved_view(app, id).map(|v| v.name.clone()).unwrap_or_else(|| "—".into()),
        id if saved_selection_slot(id).is_some() => saved_selection_name(app, id).unwrap_or_else(|| "—".into()),
        id if id.starts_with("file.openRecent") => recent_slot(app, id)
            .map(|p| std::path::Path::new(p).file_name().map_or(p.clone(), |f| f.to_string_lossy().to_string()))
            .unwrap_or_else(|| "—".into()),
        id if crate::closed_docs::is_slot(id) => crate::closed_docs::of_command(app, id).map_or("—", |closed| closed.title()).into(),
        id if id.starts_with(crate::panels::swatches::USER_SLOT) => {
            crate::panels::swatches::user_library(app, id).map_or_else(|| "—".into(), |l| l.name)
        }
        id if id.starts_with(crate::panels::graphic_styles::USER_SLOT) => {
            crate::panels::graphic_styles::user_library(app, id).map_or_else(|| "—".into(), |l| l.name)
        }
        id if id.starts_with(crate::panels::symbols::USER_SLOT) => {
            crate::panels::symbols::user_library(app, id).map_or_else(|| "—".into(), |l| l.name)
        }
        id if id.starts_with(crate::panels::brushes::USER_SLOT) => {
            crate::panels::brushes::user_library(app, id).map_or_else(|| "—".into(), |l| l.name)
        }
        id if id.starts_with(crate::dialogs::perspective_presets::SLOT) => {
            crate::dialogs::perspective_presets::slot_preset(app, id).unwrap_or_else(|| "—".into())
        }
        _ => return None,
    };
    Some(text)
}

/// The name Last Effect gives effect `e`: its Effect menu label, a plug-in's name in the UI language
/// as Effect › Plug-ins shows it ([`crate::dialogs::plugin::effect_item_label`]).
fn last_effect_name(e: &str) -> &str {
    vectorcraft_effects::effect_info(e).map(|i| crate::dialogs::plugin::effect_item_label(&i)).unwrap_or(e)
}

/// The labels that follow the last effect, the envelope being edited, the history and the perspective grid.
fn command_label(app: &VectorcraftApp, id: &str, label: &str) -> Option<String> {
    let text: String = match id {
        "effect.last" => match &app.last_effect {
            Some((e, _)) => format!("Last Effect: {}", last_effect_name(e)),
            None => label.into(),
        },
        // Repeat Pathfinder is named after the Shape Mode or Pathfinder operation that ran last.
        "pathfinder.repeat" => match last_pathfinder_label(app) {
            Some(name) => format!("Repeat {name}"),
            None => label.into(),
        },
        // Apply Last Filter and Last Filter… are named after the filter that ran last.
        crate::dialogs::plugin::APPLY_LAST | crate::dialogs::plugin::LAST => match crate::dialogs::plugin::last_filter_name(app) {
            Some(name) if id == crate::dialogs::plugin::APPLY_LAST => format!("Apply {name}"),
            Some(name) => format!("{name}…"),
            None => label.into(),
        },
        "edit.undo" => {
            app.session.active().and_then(|d| d.history.undo.last()).map(|h| format!("Undo {}", h.described())).unwrap_or_else(|| "Undo".into())
        }
        "edit.redo" => {
            app.session.active().and_then(|d| d.history.redo.last()).map(|h| format!("Redo {}", h.described())).unwrap_or_else(|| "Redo".into())
        }
        // Replay is named after the entry it plays.
        action_studio::REPLAY => match action_studio::replayed_name(app) {
            Some(name) => format!("Replay {name}"),
            None => label.into(),
        },
        _ => {
            let &(_, on, off, state) = SWITCHES.iter().find(|f| f.0 == id)?;
            if state(app) { on } else { off }.into()
        }
    };
    Some(text)
}

/// The Pathfinder panel's name for the Shape Mode or Pathfinder operation that ran last.
fn last_pathfinder_label(app: &VectorcraftApp) -> Option<&'static str> {
    app.last_pathfinder.as_deref().and_then(crate::panels::pathfinder::operation_label)
}

/// Does the menu item `id` show a name that is user, file or system data rather than an interface
/// label: a recent file, a saved view, a font, a user library or preset, a custom workspace, a
/// plug-in, an SVG filter, a script of the Scripts folder? Such names are shown as they are, never
/// translated (a workspace the user calls "Layers" stays "Layers").
pub(crate) fn shows_a_name(id: &str, label: &str) -> bool {
    const SLOTS: [&str; 8] = [
        "file.openRecent",
        "view.goto",
        "type.recentFont",
        crate::panels::swatches::USER_SLOT,
        crate::panels::graphic_styles::USER_SLOT,
        crate::panels::symbols::USER_SLOT,
        crate::panels::brushes::USER_SLOT,
        crate::dialogs::perspective_presets::SLOT,
    ];
    SLOTS.iter().any(|s| id.starts_with(s))
        || saved_selection_slot(id).is_some()
        || crate::closed_docs::is_slot(id)
        || matches!(
            id,
            "text.setStyle"
                | "plugin.dialog"
                | "file.openWith"
                | "window.toolbar.custom"
                | "svgFilter.apply"
                | crate::scripts_menu::COMMAND
                | crate::dialogs::proof_setup::LOAD
                | action_studio::PLAY_ENTRY
        )
        || vectorcraft_engine::cmd::plugin::is_command_id(id)
        || (id == "window.workspace" && !crate::workspaces::builtins().iter().any(|w| w.name.eq_ignore_ascii_case(label.trim())))
        || (matches!(id, "effect.apply" | "effect.dialog")
            && vectorcraft_effects::plugin_effects().iter().any(|e| e.label == label || crate::dialogs::plugin::effect_item_label(e) == label))
}

/// Does the menu item `id` with `params` list an installed plug-in (an Object › Plug-ins filter, an
/// Effect › Plug-ins effect, a File › Open With importer or a Window › Plug-ins panel) or one of its
/// commands, by the plug-in's own text? Told by the item itself, so it holds while another thread
/// installs or removes plug-ins.
pub(crate) fn lists_plugin(id: &str, params: &Value) -> bool {
    matches!(id, "plugin.dialog" | "file.openWith")
        || vectorcraft_engine::cmd::plugin::is_command_id(id)
        || (id == "window.panel" && params.get("panel").and_then(Value::as_str).and_then(crate::panels::plugin_panel::parse).is_some())
        || params.get("effect").and_then(Value::as_str).and_then(vectorcraft_plugins::effect::plugin_id).is_some()
}

/// The label of a menu item as drawn: [`dynamic_label`] in the UI language. Labels assembled
/// around a name (Undo *Move*, Reset *Essentials*, Last Effect: *Drop Shadow*) are translated as
/// templates so the name can move; names that are user data (files, views, fonts, custom
/// workspaces, plug-ins: [`shows_a_name`]) pass through.
pub fn display_label(app: &VectorcraftApp, id: &str, label: &str) -> String {
    let lang = crate::i18n::current();
    let fmt = crate::i18n::fmt;
    match id {
        "edit.undo" | "edit.redo" => {
            let last = app.session.active().and_then(|d| if id == "edit.undo" { d.history.undo.last() } else { d.history.redo.last() });
            // The step's name as the History panel lists it.
            let name = crate::panels::history::shown;
            match last {
                Some(h) if id == "edit.undo" => fmt(tl!("Undo {name}"), &[("name", &name(h))]),
                Some(h) => fmt(tl!("Redo {name}"), &[("name", &name(h))]),
                None => tl!(if id == "edit.undo" { "Undo" } else { "Redo" }).to_string(),
            }
        }
        action_studio::REPLAY => match action_studio::replayed_name(app) {
            Some(name) => fmt(tl!("Replay {name}"), &[("name", &name)]),
            None => crate::i18n::tr_id(lang, id, label).to_string(),
        },
        "window.workspace.reset" => {
            let name: &str = crate::workspaces::current_name(&app.ui);
            fmt(tl!("Reset {name}"), &[("name", if crate::workspaces::is_builtin(&app.ui, name) { tl!(name) } else { name })])
        }
        // Basic and Advanced share this command id, so the label, not the id, is what translates.
        "window.toolbarAdvanced" => crate::i18n::tr(lang, label).to_string(),
        // Radial, Grid and Mirror end in "…" while they open Repeat Options after the make: the plain label translates.
        "object.repeat.radial" | "object.repeat.grid" | "object.repeat.mirror" if label.ends_with('…') => {
            format!("{}…", crate::i18n::tr_id(lang, id, label.trim_end_matches('…')))
        }
        "effect.last" => match &app.last_effect {
            Some((e, _)) => {
                // A plug-in's name is already in the UI language from its translations.
                let name = if vectorcraft_plugins::effect::plugin_id(e).is_some() {
                    last_effect_name(e).to_string()
                } else {
                    crate::i18n::effect_menu_label(lang, e).unwrap_or_else(|| e.clone())
                };
                fmt(tl!("Last Effect: {name}"), &[("name", &name)])
            }
            None => crate::i18n::tr_id(lang, id, label).to_string(),
        },
        "pathfinder.repeat" => match app.last_pathfinder.as_deref().and_then(crate::panels::pathfinder::operation_name) {
            Some(name) => fmt(tl!("Repeat {name}"), &[("name", name)]),
            None => crate::i18n::tr_id(lang, id, label).to_string(),
        },
        // The filter's name is the plug-in's own text, never translated.
        crate::dialogs::plugin::APPLY_LAST | crate::dialogs::plugin::LAST => match crate::dialogs::plugin::last_filter_name(app) {
            Some(name) if id == crate::dialogs::plugin::APPLY_LAST => fmt(tl!("Apply {filter}"), &[("filter", &name)]),
            Some(name) => format!("{name}…"),
            None => crate::i18n::tr_id(lang, id, label).to_string(),
        },
        _ => {
            let shown = dynamic_label(app, id, label);
            // PLAN: is_builtin needs the UI state, which shows_a_name has no access to; a custom
            // workspace's name is kept here, and other readers of shows_a_name must do the same.
            let own_workspace = id == "window.workspace" && !crate::workspaces::is_builtin(&app.ui, &shown);
            if own_workspace || shows_a_name(id, &shown) { shown } else { crate::i18n::tr_id(lang, id, &shown).to_string() }
        }
    }
}

/// The label of an Effect menu item in `lang`, by the effect's own id
/// ([`crate::i18n::effect_menu_label`]). Every effect item runs `effect.apply` or `effect.dialog`,
/// so the command id can't tell them apart. `None` for any other item, and for a plug-in effect,
/// whose item shows the plug-in's own text.
pub(crate) fn effect_item_label(id: &str, p: &Value, lang: crate::i18n::Lang) -> Option<String> {
    if !matches!(id, "effect.apply" | "effect.dialog") {
        return None;
    }
    let effect = p.get("effect")?.as_str()?;
    if vectorcraft_plugins::effect::plugin_id(effect).is_some() {
        return None;
    }
    crate::i18n::effect_menu_label(lang, effect)
}

/// The label of an item of the canvas context menu's Unlock submenu (`layer.setProps` with one id
/// and `locked: false`): the object's name as the Layers panel shows it in `lang`
/// ([`crate::panels::layers::shown_name`]). `None` for any other item, or when the object is gone.
pub(super) fn unlock_item_label(app: &VectorcraftApp, id: &str, p: &Value, lang: crate::i18n::Lang) -> Option<String> {
    if id != "layer.setProps" || p.get("locked") != Some(&Value::Bool(false)) {
        return None;
    }
    let [one] = p.get("ids")?.as_array()?.as_slice() else { return None };
    let n = app.session.active()?.doc.node(vectorcraft_doc::NodeId(one.as_u64()?))?;
    Some(crate::panels::layers::shown_name(app, n, lang))
}

/// A context menu suggestion's label: the word it puts in (`text.editRange {insert}`), as it is,
/// untranslated ([`super::context`]'s `spelling_items`).
pub(super) fn spelling_item_label(id: &str, p: &Value) -> Option<String> {
    (id == "text.editRange").then(|| p.get("insert")?.as_str().map(str::to_string)).flatten()
}

/// The shortcut a menu item shows: its command's (items without params), a panel's for the
/// Window menu's `window.panel {panel}` items, an effect's for the Effect menu's items, a filter
/// plug-in's for Object › Plug-ins' `plugin.dialog {id}` items, or its own for an item whose params
/// have a row in Keyboard Shortcuts ([`crate::shortcut_editor::has_item_row`]), as Type › Change
/// Case's items have. Settings' first page shows Preferences' shortcut.
pub fn item_shortcut(app: &VectorcraftApp, id: &str, p: &Value) -> Option<Chord> {
    item_shortcut_in(&command_shortcuts(app), id, p)
}

/// Every shortcut of a menu item, as the hover text of its button lists them: the one [`item_shortcut`] gives, then the
/// others.
pub(crate) fn all_item_shortcuts(app: &VectorcraftApp, id: &str, p: &Value) -> Arc<[Chord]> {
    let chords = command_chords(app);
    item_shortcut_in(&|command| Some(chords(command)), id, p).unwrap_or_default()
}

/// [`item_shortcut`] with each entry's command looked up in `chord` ([`command_shortcuts`]), or
/// [`all_item_shortcuts`] with a lookup of every shortcut.
pub(crate) fn item_shortcut_in<T>(chord: &dyn Fn(&CommandRef) -> Option<T>, id: &str, p: &Value) -> Option<T> {
    let field = |name: &str| p.get(name).and_then(Value::as_str);
    let key = match (id, field("panel")) {
        ("window.panel", Some(panel)) => format!("panel:{panel}"),
        ("edit.preferences", _) if field("category") == PREF_CATEGORIES.first().copied() => id.to_string(),
        ("effect.dialog" | "effect.apply", _) => format!("effect:{}", field("effect")?),
        ("plugin.dialog", _) => format!("plugin:{}", field("id")?),
        // The Artboard tool's canvas menu passes the point its Paste goes to.
        ("edit.paste", _) => id.to_string(),
        // That menu's Cut and Copy: with the tool chosen, the keys run `edit.cut` and `edit.copy`, which do the same.
        ("artboard.cut", _) => "edit.cut".to_string(),
        ("artboard.copy", _) => "edit.copy".to_string(),
        _ if p.is_null() => id.to_string(),
        // An item whose params have a row of their own has that row's shortcut (#14628).
        _ if crate::shortcut_editor::has_item_row(id, p) => return chord(&CommandRef::with_params(id, p.clone())),
        _ => return None,
    };
    chord(&crate::keymap::command_of(&key))
}

/// The shortcut the lists of menu items give the item that runs `id` with `p`: [`item_shortcut_in`], or the plain
/// command's for an item whose params have no row of their own in Keyboard Shortcuts.
pub(crate) fn listed_shortcut_in(chord: &dyn Fn(&CommandRef) -> Option<Chord>, id: &str, p: &Value) -> Option<Chord> {
    item_shortcut_in(chord, id, p).or_else(|| if crate::shortcut_editor::has_item_row(id, p) { None } else { chord(&crate::keymap::command_of(id)) })
}

/// Labels only the canvas context menu ([`context_items`]) shows, so the catalog tests can insist
/// every one of them is translated (a test checks the list against the menu).
pub const CONTEXT_LABELS: &[&str] = &[
    "Ignore All",
    "Add to Dictionary",
    "No Suggestions",
    "Add to Library",
    "Isolate Selected Group",
    "Isolate Selected Path",
    "Exit Isolation Mode",
    "Lock Artboards",
    "Lock Selected",
    "Lock All Except Selected",
    "Lock All",
    "Unlock Artboards",
    "Unlock Selected",
    "Unlock",
    "New Artboard",
    "Duplicate Artboards",
    "Rename",
    "Delete Artboards",
    "Delete Empty Artboards",
    "Select All Artboards",
    "Rearrange",
    "Switch Orientation",
    "Artboard Options",
    "Export",
    "Make Clipping Mask",
    "Release Clipping Mask",
    "Make Compound Path",
    "Release Compound Path",
    "Select All",
];

/// The labels [`dynamic_label`] can show in place of an item's own (Show/Hide pairs and the like),
/// so the catalog tests can insist every one of them is translated.
pub const DYNAMIC_LABELS: &[&str] = &[
    "Preview",
    "Outline",
    "Hide Edges",
    "Show Edges",
    "Hide Corner Widget",
    "Show Corner Widget",
    "Hide Shape Widgets",
    "Show Shape Widgets",
    "Hide Text Threads",
    "Show Text Threads",
    "Hide Hidden Characters",
    "Show Hidden Characters",
    "Hide Gradient Annotator",
    "Show Gradient Annotator",
    "Hide Live Paint Gaps",
    "Show Live Paint Gaps",
    "Hide Curvature Comb",
    "Show Curvature Comb",
    "Hide Font Metric Guides",
    "Show Font Metric Guides",
    "Hide Object Centers",
    "Show Object Centers",
    "Hide Artboards",
    "Show Artboards",
    "Hide Rulers",
    "Show Rulers",
    "Hide Video Rulers",
    "Show Video Rulers",
    "Change to Global Rulers",
    "Global Rulers",
    "Change to Artboard Rulers",
    "Hide Bounding Box",
    "Show Bounding Box",
    "Hide Transparency Grid",
    "Show Transparency Grid",
    "Show Missing Links",
    "Hide Missing Links",
    "Hide Guides",
    "Show Guides",
    "Hide Grid",
    "Show Grid",
    "Unlock Guides",
    "Lock Guides",
    "Show Slices",
    "Hide Slices",
    "Hide Template",
    "Show Template",
    "Hide Print Tiling",
    "Show Print Tiling",
    "Edit Envelope",
    "Edit Contents",
    "Start Global Edit",
    "Stop Global Edit",
    "Resume Recording",
    "Pause Recording",
    "Close to the Left",
    "Close to the Right",
    "Undo",
    "Redo",
    "Unlock Grid",
    "Lock Grid",
    "Hide Contour Gradient Type",
    "Show Contour Gradient Type",
    "Hide Outside Edge Align Buttons",
    "Show Outside Edge Align Buttons",
    "Hide Push Together Buttons",
    "Show Push Together Buttons",
    "Hide East Asian Options",
    "Show East Asian Options",
    "Hide Indic Options",
    "Show Indic Options",
    "Basic",
    "Advanced",
];

/// Is `children` a plug-in's submenu: does it hold a command the plug-in declares, and only items
/// that list plug-ins? A built-in submenu that a plug-in's manifest places a command in is not.
pub(crate) fn holds_plugin_commands(children: &[Node]) -> bool {
    children.iter().any(|c| matches!(c, Node::Item(i) if vectorcraft_engine::cmd::plugin::is_command_id(&i.command.id)))
        && children.iter().all(|c| match c {
            Node::Item(i) => lists_plugin(&i.command.id, &i.command.params),
            _ => true,
        })
}

/// Every English string the menus, the command palette, the panel registry, the toolbar and the
/// Preferences dialog can show: what a complete language catalog has to cover. Names that are user
/// data (fonts, recent files, saved views, libraries, installed plug-ins, the scripts and subfolders
/// of the Scripts folder, saved proof setups), the point sizes and the view angles are left out.
pub fn menu_strings() -> std::collections::BTreeSet<String> {
    use std::collections::BTreeSet;

    use crate::i18n::LangExt as _;
    fn user_data(id: &str, params: &Value) -> bool {
        hidden_when_disabled(id)
            || id.starts_with("type.recentFont")
            || lists_plugin(id, params)
            || matches!(id, crate::scripts_menu::COMMAND | crate::dialogs::proof_setup::LOAD)
    }
    fn walk(nodes: &[Node], under: &str, out: &mut BTreeSet<String>) {
        for node in nodes {
            match node {
                Node::Item(it) if unbound(&it.command.id) => {
                    out.insert(it.label.clone());
                }
                Node::Item(it) => {
                    let (l, id, params) = (it.label.as_str(), it.command.id.as_str(), &it.command.params);
                    let size = l.strip_suffix(" pt").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
                    // View › Rotate View lists angles: an optional minus sign, digits and a degree sign.
                    let angle = l
                        .strip_suffix('°')
                        .map(|n| n.strip_prefix('-').unwrap_or(n))
                        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
                    // VectorCraft › Language lists each language by its own name.
                    let language_name = id == "app.language" && crate::i18n::Lang::all().any(|lang| lang.name() == l);
                    if !user_data(id, params) && !size && !angle && !language_name && l != "—" {
                        out.insert(l.to_string());
                    }
                }
                Node::Heading(l) => {
                    out.insert(l.clone());
                }
                // A plug-in's submenu is named after the plug-in, and a subfolder's after the folder.
                Node::Submenu { children, .. } if holds_plugin_commands(children) || crate::scripts_menu::is_folder(children) => {
                    walk(children, under, out)
                }
                // The Mac application menu's own submenus (Settings pages, languages, appearances) are named
                // by the labels the layout asks for ([`super::MAC_LABELS`]) and by the catalogs of their own.
                Node::Submenu { label, role: Some(_), .. } => {
                    out.insert(label.clone());
                }
                Node::Submenu { label, children, .. } => {
                    out.insert(label.clone());
                    // Type › Font lists the installed families: names, not UI text.
                    if !(under == "Type" && label == "Font") {
                        walk(children, label, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = BTreeSet::new();
    for (title, items) in menu_tree() {
        out.insert(title.to_string());
        walk(&items, title, &mut out);
    }
    out.extend(super::MAC_LABELS.iter().map(|s| s.to_string()));
    out.extend(DYNAMIC_LABELS.iter().map(|s| s.to_string()));
    out.extend(CONTEXT_LABELS.iter().map(|s| s.to_string()));
    out.extend(crate::scripts_menu::LABELS.iter().map(|s| s.to_string()));
    out.extend(UI_COMMANDS.iter().map(|c| c.1.to_string()));
    for c in vectorcraft_engine::cmd::command_specs() {
        out.insert(c.label.to_string());
        out.extend(c.menu.iter().map(|m| m.to_string()));
    }
    out.extend(crate::state::all_panels().map(|(_, label)| label.to_string()));
    out.extend(vectorcraft_tools::catalog::all_tools().map(|t| t.label.to_string()));
    out.extend(crate::toolbar::BASIC.iter().map(|c| c.0.to_string()));
    out.extend(vectorcraft_color::BlendMode::ALL.iter().map(|m| m.label().to_string()));
    out.extend(vectorcraft_effects::effect_catalog().iter().map(|e| e.label.to_string()));
    out.extend(vectorcraft_engine::cmd::prefscmds::PREF_CATEGORIES.iter().map(|c| c.to_string()));
    for sp in vectorcraft_engine::cmd::prefscmds::PREF_SPECS {
        out.insert(sp.label.to_string());
        if !sp.section.is_empty() {
            out.insert(sp.section.to_string());
        }
        if let vectorcraft_engine::cmd::prefscmds::PrefKind::Choice(opts) = sp.kind {
            out.extend(opts.iter().map(|o| o.1.to_string()));
        }
    }
    out.extend(crate::prefs_dialog::UI_FIELDS.iter().map(|f| f.2.to_string()));
    out.extend(crate::prefs_dialog::section_titles().map(str::to_string));

    out.extend(crate::dialogs::FILM_GRAIN_FIELDS.iter().map(|(_, label, _)| label.to_string()));
    out.extend(crate::dialogs::PAINT_DAUB_BRUSH_TYPE_LABELS.iter().map(|label| label.to_string()));
    out.extend(crate::chrome::hint_strings().into_iter().map(str::to_string));
    out.remove("");
    out
}
