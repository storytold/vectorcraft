//! SVG Interactivity panel (Window → SVG Interactivity): the JavaScript the selected objects run on
//! each event in web output. Pick an Event, type its JavaScript and press Enter to add it
//! (`svgInteractivity.setEvent`, which an empty field turns into a removal). The list shows the
//! objects' events, and a click on one picks it to edit. Remove Selected Entry
//! (`svgInteractivity.removeEvent`) and the panel menu's Clear Events (`svgInteractivity.clearEvents`)
//! remove them; Link JavaScript Files… opens the JavaScript Files dialog (`ui.javascriptFilesDialog`).
//! A right-click on an event row (or Shift+F10 on the focused row) picks that event and opens its
//! menu: Remove Event, Clear Events and Link JavaScript Files…, the same commands as the footer and
//! the panel menu.
//! Everything reads `svgInteractivity.info`.

use std::hash::{DefaultHasher, Hash, Hasher};

use craft::behavior::{IconId, Selection, SelectionChange, keyed};
use craft::keymap::CommandRef;
use craft::ui::contract::{
    Bind, CollectionEvent, Entry, Politeness, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, announce,
};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::pickers::Select;
use craft::ui::primitives::SubmitKey;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::text::TextField;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, SVG_EVENTS};

use super::selection_len;
use crate::VectorcraftApp;

pub const ID: &str = "svgInteractivity";

/// The engine command of the panel menu's one row.
const CLEAR_EVENTS: &str = "svgInteractivity.clearEvents";

/// What the footer or a row's menu picked, run once the list is drawn.
#[derive(Clone, Copy)]
enum RowAction {
    Clear,
    LinkFiles,
}

/// The SVG Interactivity panel's own state, kept while the app runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct SvgInteractivityPanel {
    /// The event picked to edit ([`picked`] reads it).
    pub(crate) event: String,
    list_stamp: u64,
    /// The history restore and rollback counts when the list last drew an open row menu.
    menu_restores: Option<(u64, u64)>,
    /// Part of the events list's id: it advances to close a row menu that was open when Undo, Redo
    /// or a rollback ran.
    list_epoch: u64,
}

/// The panel's values: whether there are targets, and their events (`None` where they differ).
#[derive(Clone, Debug, Default)]
pub(crate) struct Info {
    has: bool,
    events: Option<Vec<(String, String)>>,
    /// The JavaScript field's id: the drawing generation, history restores and rollbacks, and the targets.
    script_target: Option<egui::IdSalt>,
    /// The events list's id: the drawing generation and the targets.
    events_target: Option<egui::IdSalt>,
    /// The document's history restore and rollback counts.
    restores: (u64, u64),
}

/// What [`info`] was read for: drawing (uid and File Revert count), revision, and selected objects.
pub(crate) type SelKey = ((u64, u64), u64, Vec<NodeId>);

/// A side label's text without its colon: the label draws the colon itself
/// (`CommonWords::caption`), so the catalog's "Event:" keeps its translation here.
// PLAN: the catalog keys carry the colon the side label now adds; strip it where a label is given.
pub(crate) fn caption(label: &'static str) -> &'static str {
    crate::i18n::t(label).trim_end_matches(':')
}

/// The memoized [`Info`] when it was read for the current document and selection.
fn cached(app: &VectorcraftApp) -> Option<&Info> {
    let st = app.session.active()?;
    let (((uid, reverts), revision, selection), info) = app.canvas.svg_info.as_ref()?;
    (*uid == st.uid && *reverts == st.reverts && *revision == st.revision && selection == &st.selection.objects).then_some(info)
}

/// `svgInteractivity.info`, read again only when the document or the selection changes.
pub(crate) fn info(app: &mut VectorcraftApp) -> Info {
    if let Some(v) = cached(app) {
        return v.clone();
    }
    let Some(st) = app.session.active() else { return Info::default() };
    let key = ((st.uid, st.reverts), st.revision, st.selection.objects.clone());
    let restores = (st.history_restores, st.rollbacks);
    let r = app.session.execute("svgInteractivity.info", &json!({})).unwrap_or_default();
    let events = r["events"]
        .as_array()
        .map(|a| a.iter().filter_map(|e| Some((e["event"].as_str()?.to_string(), e["script"].as_str()?.to_string()))).collect::<Vec<_>>());
    let mut targets: Vec<u64> = r["ids"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    targets.sort_unstable();
    let has = !targets.is_empty();
    // The editor's draft belongs to this drawing generation and its targets, independent of selection order.
    // Undo, Redo and other rollbacks start a new generation: after one, a node id can name another object.
    let script_target = has.then(|| egui::IdSalt::new((key.0, restores, &targets)));
    // The events list holds no typed value, so it keeps its keyboard position across Undo and Redo;
    // `show` closes a row menu that was open across them.
    let events_target = has.then(|| egui::IdSalt::new((key.0, &targets)));
    let v = Info { has, events, script_target, events_target, restores };
    app.canvas.svg_info = Some((key, v.clone()));
    v
}

/// The event picked in the panel (the first of [`SVG_EVENTS`] until one is).
fn picked(app: &VectorcraftApp) -> &'static str {
    let e = app.ui.svg_interactivity_panel.event.as_str();
    SVG_EVENTS.iter().find(|n| **n == e).copied().unwrap_or(SVG_EVENTS[0])
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let info = info(app);
    let event = picked(app);
    let events = info.events.as_deref().unwrap_or_default();
    let names: Vec<Entry<String>> = SVG_EVENTS.iter().map(|e| Entry::new((*e).to_string(), *e)).collect();
    let mut pick = None;
    Field::new(caption(tl_later!("Event:"))).show(ui, |ui, _| {
        let out = Select::new(caption("Event:"), Bind::given(event.to_string()), &names).enabled(info.has).show(ui);
        pick = out.events.committed().cloned();
    });
    let menu_changed = pick.as_deref().is_some_and(|picked| picked != event);
    let reveal = pick.as_ref().filter(|picked| menu_changed && events.iter().any(|(key, _)| key == *picked)).cloned();
    // Blank where the objects' events differ; empty where none of them has the event.
    let script = info.events.as_ref().map(|l| l.iter().find(|(e, _)| e == event).map_or("", |(_, js)| js.as_str()));
    let shown = script.unwrap_or_default();
    let mut typed = None;
    Field::new(caption(tl_later!("JavaScript:"))).show(ui, |ui, _| {
        let out = TextField::new(caption("JavaScript:"), Bind::given(shown.to_string()))
            .lines(3)
            .submits()
            .submit_key(SubmitKey::Enter)
            .id_salt((event, info.script_target))
            .enabled(info.has)
            .show(ui);
        typed = out.events.committed().filter(|js| js.as_str() != shown).cloned();
    });
    let source = keyed(events, |(e, _): &(String, String)| e.clone());
    let mut stamp = DefaultHasher::new();
    app.ui.svg_interactivity_panel.list_stamp.hash(&mut stamp);
    for (key, _) in events {
        key.hash(&mut stamp);
    }
    let rows_stamp = stamp.finish();
    let mut remove = None;
    let mut footer_pick = None;
    let mut row_action = None;
    let document = app.session.active().map(|st| st.uid);
    let has_doc = document.is_some();
    let can_clear = clearable(&info);
    let listed = events.iter().any(|(e, _)| e == event);
    let state = &mut app.ui.svg_interactivity_panel;
    // After Undo, Redo or a rollback a node id can name another object, so a row menu open across one closes.
    if state.menu_restores.is_some_and(|r| r != info.restores) {
        state.list_epoch = state.list_epoch.wrapping_add(1);
    }
    let epoch = state.list_epoch;
    // Whether the drawn list has a row menu open; `None` while the list is not drawn.
    let mut menu_open = None;
    Stack::new()
        .fill()
        .footer(|ui, _| {
            let footer = FooterBar::actions([
                FooterAction::new(IconId::new("trash"), tl!("Remove Selected Entry")).enabled(listed),
                FooterAction::new(IconId::new("new_file"), tl!("Link JavaScript Files…")).enabled(has_doc),
            ])
            .show_footer(ui);
            if !ui.is_sizing_pass() {
                footer_pick = footer.picked;
            }
        })
        .show(ui, |ui, _| {
            if !info.has && selection_len(app) == 0 {
                Text::new(tl!("No Selection")).shade(Shade::Muted).show(ui);
                return;
            }
            let selection = if listed { Selection::single(event.to_string()) } else { Default::default() };
            let mut list = List::<String>::new(tl!("Events"))
                // Keep each row menu with the drawing and artwork it was opened for.
                .id(ui.scope_id().with(("svg-events", document, info.events_target, epoch)))
                .select(SelectMode::Single)
                .arrows_select(true)
                .deletable(true)
                .row_menu()
                .rows_stamp(rows_stamp)
                .selection(Bind::given(selection))
                .sizing(Sizing::Fill);
            if let Some(key) = reveal.as_ref() {
                list = list.reveal(key.clone());
            }
            // Event names and scripts are data: shown as they are.
            let list = list.show_items(ui, &source, &mut |key, _| {
                let js = events.iter().find(|(e, _)| e == key).map_or("", |(_, js)| js.as_str());
                ListRow::new(format!("{key}: {js}"))
            });
            if ui.is_sizing_pass() {
                return;
            }
            for e in list.events {
                match e {
                    CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } => {
                        if let Some(key) = keys.into_iter().next() {
                            pick = Some(key);
                        }
                    }
                    CollectionEvent::Activate(key) => pick = Some(key),
                    // The menu acts on the row it opened on, so that row becomes the picked event.
                    CollectionEvent::ContextMenu(request) => pick = Some(request.key),
                    CollectionEvent::Delete(_) => {
                        remove = pick.as_deref().or(listed.then_some(event)).map(str::to_owned);
                    }
                    _ => {}
                }
            }
            // `list.menu` is `None` once its row leaves the list.
            menu_open = Some(list.menu.is_some());
            if let Some(request) = list.menu {
                let key = request.key.clone();
                Menu::context(request.key, &list.response).show(ui, |ui, _| {
                    if MenuItem::new(tl!("Remove Event")).show(ui).ran {
                        remove = Some(key.clone());
                    }
                    if MenuItem::new(tl!("Clear Events")).enabled(can_clear).show(ui).ran {
                        row_action = Some(RowAction::Clear);
                    }
                    if MenuItem::new(tl!("Link JavaScript Files…")).enabled(has_doc).show(ui).ran {
                        row_action = Some(RowAction::LinkFiles);
                    }
                });
            }
        });
    if let Some(open) = menu_open {
        app.ui.svg_interactivity_panel.menu_restores = open.then_some(info.restores);
    }
    if let Some(e) = pick {
        let state = &mut app.ui.svg_interactivity_panel;
        state.event = e;
        if menu_changed {
            // The list must seed its keyboard position from the new picker selection.
            state.list_stamp = state.list_stamp.wrapping_add(1);
        }
    }
    if let Some(js) = typed {
        app.run("svgInteractivity.setEvent", json!({ "event": event, "script": js })).ok();
    }
    match footer_pick {
        Some(0) => remove = Some(event.to_string()),
        Some(1) => row_action = Some(RowAction::LinkFiles),
        _ => {}
    }
    match row_action {
        Some(RowAction::Clear) => {
            app.run(CLEAR_EVENTS, json!({})).ok();
        }
        Some(RowAction::LinkFiles) => {
            crate::menus::invoke(app, "ui.javascriptFilesDialog", json!({}));
        }
        None => {}
    }
    if let Some(event) = remove
        && app.run("svgInteractivity.removeEvent", json!({ "event": event })).is_ok_and(|out| out["changed"].as_u64().unwrap_or(0) > 0)
    {
        let message = crate::i18n::fmt(tl!("Removed SVG event {event}"), &[("event", &event)]);
        announce(ui.ctx(), message, Politeness::Polite);
    }
}

/// The panel (≡) menu's rows: Clear Events.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![PanelRow::Command(CommandRef::new(CLEAR_EVENTS))]
}

/// Clear Events is on while the objects have events. The panel reads the events each frame it shows; a
/// panel that is not shown leaves the row off.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let any = cached(app).is_some_and(clearable);
    states.set(CommandRef::new(CLEAR_EVENTS), CommandState::new().enabled(any));
}

/// Clear Events has something to clear: the objects have events. (Where their events differ, some
/// of them have events.)
fn clearable(info: &Info) -> bool {
    info.has && info.events.as_ref().is_none_or(|l| !l.is_empty())
}

/// The panel's own `ui.svgInteractivity.*` commands: it has none, because its menu row is the engine
/// command `svgInteractivity.clearEvents`.
pub(crate) fn run(_app: &mut VectorcraftApp, _id: &str, _params: &Value) -> Option<Result<Value, String>> {
    None
}

/// `ui.javascriptFilesDialog {}`: open the JavaScript Files dialog for the active document.
pub(crate) fn files_dialog(app: &mut VectorcraftApp, _p: &Value) -> Result<Value, String> {
    crate::dialogs::javascript_files::open(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    include!("../tests/support/panels/svg_interactivity/tests.rs");

    // (Only names and scripts are checked: they are shown as they are, while tests running
    // alongside change the language the labels are drawn in.)
    #[test]
    fn panel_lists_the_selections_events() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(!panel.shows("onclick: alert(1)"), "nothing is selected");
        {
            let mut app = panel.app();
            run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
            run(&mut app, "svgInteractivity.setEvent", json!({"event": "onclick", "script": "alert(1)"}));
            run(&mut app, "svgInteractivity.setEvent", json!({"event": "onmouseover", "script": "hover()"}));
        }
        panel.frame();
        for want in ["onclick: alert(1)", "onmouseover: hover()"] {
            assert!(panel.shows(want), "{want} is listed");
        }
        // With an event picked, the field shows its script.
        panel.app().ui.svg_interactivity_panel.event = "onclick".into();
        panel.frame();
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some("alert(1)"));
        // Two objects whose events differ show none.
        {
            let mut app = panel.app();
            let b = run(&mut app, "shape.ellipse", json!({"x": 60, "y": 0, "width": 30, "height": 30}))["id"].clone();
            let a = app.session.active().unwrap().doc.layers[0].children().unwrap()[0].id.0;
            run(&mut app, "select.set", json!({"ids": [a, b]}));
        }
        panel.frame();
        assert!(!panel.shows("onclick: alert(1)"));
        assert_eq!(panel.value(caption("JavaScript:")).as_deref(), Some(""));
        assert!(info(&mut panel.app()).events.is_none());
    }

    #[test]
    fn row_menu_offers_the_panel_menu_and_footer_commands() {
        let mut panel = two_events();
        panel.secondary_click("onclick: 1;");
        let mut states = CommandStates::default();
        menu_states(&panel.app(), &mut states);
        let panel_menu_clear = states.remove(&CommandRef::new(CLEAR_EVENTS)).is_some_and(|s| s.is_enabled());
        assert_eq!(panel.menu_item_enabled(tl!("Clear Events")), panel_menu_clear, "Clear Events follows the panel menu");
        assert!(panel.menu_item_enabled(tl!("Link JavaScript Files…")), "a document is open");

        let undo = undo_len(&panel);
        panel.click_menu_item(tl!("Clear Events"));
        panel.frame();
        assert!(!panel.shows("onclick: 1;") && !panel.shows("onmouseover: 2;"));
        assert_eq!(undo_len(&panel), undo + 1);
    }
}
