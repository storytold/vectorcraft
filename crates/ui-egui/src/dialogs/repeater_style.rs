//! Repeater Style, bound to a Repeater in the drawing that opened it.

use std::borrow::Cow;
use std::sync::Arc;

use craft::behavior::{Selection, keyed};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::display::Text;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::pickers::Select;
use craft::ui::primitives::textures::{Priority, ThumbPaint, ThumbRequest};
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::{NumberField, TextField};
use craft::ui::tile_grid::{Tile, TileGrid};
use serde_json::{Value, json};
use vectorcraft_doc::repeater_sources::SourceSelection;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind};

use crate::VectorcraftApp;
use crate::panels::layers::{LINK_THUMBS, NodeThumb, NodeThumbs, link_thumbnails};
use crate::panels::repeater::{dimmed_for, layout_option, selected_template};

mod adjustment;

pub(crate) const KEY: &str = "repeaterStyle";
type Command = (&'static str, Value);

struct RepeaterStyle {
    drawing: (u64, u64),
    node: NodeId,
    doc: Arc<Document>,
    selection: Selection<NodeId>,
    symbol: String,
    save_name: String,
    style_choice: String,
    preset_choice: String,
    presets: Vec<String>,
    template: Option<u64>,
    edit: Option<Command>,
    adjustment: Option<adjustment::Preview>,
}

pub(crate) fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let info = app.session.execute("object.repeater.info", &json!({})).map_err(|error| error.to_string())?;
    let node = info["repeaters"][0]["id"].as_u64().map(NodeId).ok_or_else(|| tl!("Select a Repeater.").to_owned())?;
    open_on(app, node)
}

pub(super) fn open_on(app: &mut VectorcraftApp, node: NodeId) -> Result<(), String> {
    let drawing = app.session.active().ok_or_else(|| tl!("No document is open.").to_owned())?;
    if repeated_art(&drawing.doc, node).is_none() {
        return Err(tl!("Select a Repeater.").to_owned());
    }
    let style = RepeaterStyle {
        drawing: (drawing.uid, drawing.reverts),
        node,
        doc: drawing.doc.clone(),
        selection: Selection::default(),
        symbol: String::new(),
        save_name: String::new(),
        style_choice: String::new(),
        preset_choice: String::new(),
        presets: app.session.prefs.repeater_presets.keys().cloned().collect(),
        template: selected_template(app),
        edit: None,
        adjustment: None,
    };
    app.dialogs().ok_or_else(|| tl!("No window is open.").to_owned())?.with(|host| host.open(style));
    Ok(())
}

impl StackDialog for RepeaterStyle {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(KEY)
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let shown = Dialog::new(tl!("Repeater Style"))
            .buttons([FooterButton::new(tl!("Close").to_owned(), DialogRole::Accept)])
            .collection_body()
            .show(ui, |ui, _| {
                let mut action = None;
                Stack::new().show(ui, |ui, _| {
                    let sources = self.source_controls(ui).map(|params| ("object.repeater.editSources", params));
                    action = sources.or(self.geometry_controls(ui));
                });
                action
            });
        if let Some(edit) = shown.inner.flatten() {
            self.edit = Some(edit);
        }
        shown.output.closed.map(|_| DialogResult::Ok(()))
    }

    fn confirm(&mut self, _: &egui::Context) -> Option<()> {
        Some(())
    }
}

impl RepeaterStyle {
    fn geometry_controls(&mut self, ui: &mut egui::Ui) -> Option<Command> {
        let mut action = None;
        Text::new(tl!("Geometry")).show(ui);
        let grid = match self.doc.node(self.node).map(|node| &node.kind) {
            Some(NodeKind::Repeat(spec)) => match &spec.kind {
                RepeatKind::Repeater(grid) => grid,
                _ => return None,
            },
            _ => return None,
        };
        let layout = serde_json::to_value(grid.geometry).unwrap_or_default();
        let path = serde_json::to_value(&grid.path_options).unwrap_or_default();
        if let Some(mut patch) = layout_option(ui, layout.as_str().unwrap_or("grid"), &path, grid.template.is_some(), self.template) {
            patch["ids"] = json!([self.node.0]);
            action = Some(("object.repeater.options", patch));
        }
        let styles: Vec<_> = self.doc.repeater_styles.keys().cloned().collect();
        for (scope, label, names, chosen) in [
            ("style", tl!("Geometry Style"), styles.as_slice(), &mut self.style_choice),
            ("preset", tl!("Geometry Preset"), self.presets.as_slice(), &mut self.preset_choice),
        ] {
            let choices: Vec<_> = std::iter::once(Entry::new(String::new(), tl!("Choose Saved Geometry")))
                .chain(names.iter().map(|name| Entry::new(name.clone(), name.clone())))
                .collect();
            let picked = Select::new(label, Bind::given(chosen.clone()), &choices).enabled(!names.is_empty()).show(ui);
            if let Some(name) = picked.events.committed().filter(|name| !name.is_empty()) {
                chosen.clone_from(name);
                action = Some(("object.repeater.geometry.apply", json!({ "id": self.node.0, "name": name, "scope": scope })));
            }
        }
        TextField::new(tl!("Geometry Name"), Bind::bound(&mut self.save_name)).submits().show(ui);
        Row::new().show(ui, |ui, _| {
            let name = self.save_name.trim();
            for (scope, label) in [("style", tl!("Save Geometry Style")), ("preset", tl!("Save Geometry Preset"))] {
                if Button::new(label).enabled(!name.is_empty()).show(ui).clicked() {
                    action = Some(("object.repeater.geometry.save", json!({ "id": self.node.0, "name": name, "scope": scope })));
                }
            }
        });
        Row::new().show(ui, |ui, _| {
            for (command, label) in
                [("object.repeater.geometry.copy", tl!("Copy Geometry")), ("object.repeater.geometry.paste", tl!("Paste Geometry"))]
            {
                if Button::new(label).show(ui).clicked() {
                    action = Some((command, json!({ "id": self.node.0 })));
                }
            }
            if Button::new(tl!("Adjustment…")).show(ui).clicked() {
                action = Some((adjustment::OPEN, json!({ "id": self.node.0 })));
            }
        });
        let clipped = Checkbox::new(Bind::given(grid.clipped)).label(tl!("Clipped Content")).show(ui);
        if let Some(clipped) = clipped.events.committed() {
            action = Some(("object.repeater.options", json!({ "ids": [self.node.0], "clipped": clipped })));
        }
        let distorted = Checkbox::new(Bind::given(grid.distorted)).label(tl!("Distorted")).show(ui);
        if let Some(distorted) = distorted.events.committed() {
            action = Some(("object.repeater.options", json!({ "ids": [self.node.0], "distorted": distorted })));
        }
        let entries = [
            Entry::new(SourceSelection::Together, tl!("All Sources")),
            Entry::new(SourceSelection::Cycle, tl!("Cycle Sources")),
            Entry::new(SourceSelection::Random, tl!("Random Sources")),
            Entry::new(SourceSelection::Backdrop, tl!("Sources by Backdrop")),
        ];
        let selection = Select::new(tl!("Selection"), Bind::given(grid.source_selection), &entries).show(ui);
        if let Some(selection) = selection.events.committed() {
            action = Some(("object.repeater.options", json!({ "ids": [self.node.0], "sourceSelection": selection })));
        }
        let fixed = (grid.source_selection != SourceSelection::Random).then(|| tl!("Set Selection to Random Sources to use this button."));
        if button_unless(ui, tl!("Randomize Sources"), fixed) {
            action = Some(("object.repeater.options", json!({ "ids": [self.node.0], "sourceSeed": grid.source_seed.wrapping_add(1) })));
        }
        let ordered =
            (!grid.geometry.is_scatter()).then(|| tl!("Set Geometry to Random, Dispersed, Halton, Hammersley or Scattered to use this option."));
        let label = tl!("Minimum Separation");
        let separation = NumberField::new(label, Bind::given(Some(grid.scatter_options.minimum_separation))).unit("pt").range(0.0..=1_000_000.0);
        let separation = dimmed_for(separation, label, ordered).show(ui);
        if let Some(separation) = separation.events.committed().copied().flatten() {
            action = Some(("object.repeater.options", json!({ "ids": [self.node.0], "scatterOptions": { "minimumSeparation": separation } })));
        }
        action
    }

    fn source_controls(&mut self, ui: &mut egui::Ui) -> Option<Value> {
        let sources = repeated_art(&self.doc, self.node)?;
        let mut edit = None;
        Stack::new().show(ui, |ui, _| {
            source_grid(ui, self.drawing.0, &self.doc, sources, &mut self.selection);
            let choices: Vec<_> = std::iter::once(Entry::new(String::new(), tl!("Choose Symbol")))
                .chain(self.doc.listed_symbols().map(|symbol| Entry::new(symbol.name.clone(), symbol.name.clone())))
                .collect();
            let picked = Select::new(tl!("Symbol"), Bind::given(self.symbol.clone()), &choices).show(ui);
            if let Some(symbol) = picked.events.committed() {
                self.symbol.clone_from(symbol);
            }
            let can_add = !self.symbol.is_empty() && self.doc.symbols.iter().any(|symbol| symbol.name == self.symbol);
            let selected = self.selection.items.first().and_then(|id| sources.iter().position(|source| source.id == *id));
            let no_symbol = (!can_add).then(|| tl!("Choose a symbol first."));
            let no_source = selected.is_none().then(|| tl!("Select a source first."));
            let only_source = (sources.len() <= 1).then(|| tl!("A Repeater needs at least one source."));
            let is_first = (selected == Some(0)).then(|| tl!("This source is already the first one."));
            let is_last = selected.is_some_and(|index| index + 1 >= sources.len()).then(|| tl!("This source is already the last one."));
            Row::new().show(ui, |ui, _| {
                if button_unless(ui, tl!("Add Symbol"), no_symbol) {
                    edit = Some(json!({ "id": self.node.0, "action": "add", "symbol": self.symbol }));
                }
                // The buttons that need a selected source stay here, dimmed, so selecting one does not widen the dialog.
                for (label, off, action, step) in [
                    (tl!("Replace"), no_source.or(no_symbol), "replace", 0),
                    (tl!("Remove"), no_source.or(only_source), "remove", 0),
                    (tl!("Move Earlier"), no_source.or(is_first), "move", -1),
                    (tl!("Move Later"), no_source.or(is_last), "move", 1),
                ] {
                    if button_unless(ui, label, off)
                        && let Some(index) = selected
                    {
                        let mut params = json!({ "id": self.node.0, "action": action, "source": sources[index].id.0 });
                        match action {
                            "replace" => params["symbol"] = json!(self.symbol),
                            "move" => params["to"] = json!(index.saturating_add_signed(step)),
                            _ => {}
                        }
                        edit = Some(params);
                    }
                }
            });
            if self.doc.symbols.is_empty() {
                Text::new(tl!("Add a symbol to the drawing to use it as a Repeater source.")).show(ui);
            }
        });
        edit
    }
}

/// A button `label`, dimmed with a tooltip that gives the reason in `off`, if any. Returns whether it was clicked.
fn button_unless(ui: &mut egui::Ui, label: &'static str, off: Option<&'static str>) -> bool {
    dimmed_for(Button::new(label), label, off).show(ui).clicked()
}

fn repeated_art(doc: &Document, id: NodeId) -> Option<&[Arc<Node>]> {
    match doc.node(id).map(|node| &node.kind) {
        Some(NodeKind::Repeat(spec)) if matches!(spec.kind, RepeatKind::Repeater(_)) => Some(spec.repeated()),
        _ => None,
    }
}

fn source_label(doc: &Document, source: &Node) -> String {
    match &source.kind {
        NodeKind::SymbolInstance { symbol, .. } => doc.base_symbol(symbol).to_owned(),
        _ => source.name.clone().unwrap_or_else(|| tl!("Artwork").to_owned()),
    }
}

fn source_grid(ui: &mut egui::Ui, uid: u64, doc: &Arc<Document>, sources: &[Arc<Node>], selection: &mut Selection<NodeId>) {
    let source = keyed(sources, |source: &Arc<Node>| source.id).with_text(|source| Cow::Owned(source_label(doc, source)));
    let by_id: std::collections::HashMap<_, _> = sources.iter().map(|source| (source.id, source)).collect();
    let _ = TileGrid::new(tl!("Sources")).select(SelectMode::Single).max_rows(2).selection(Bind::bound(selection)).show_items(
        ui,
        &source,
        &mut |node, _| {
            let Some(&art) = by_id.get(node) else { return Tile::new(String::new()) };
            let name = source_label(doc, art);
            let (doc, art) = (doc.clone(), art.clone());
            Tile::new(name).thumb(ThumbAspect::SQUARE, move |painter, rect| {
                let ctx = painter.painter.ctx();
                let store = link_thumbnails(ctx);
                let nodes = NodeThumbs::new(&doc, |id| (art.id == id).then(|| art.clone()));
                let nodes = crate::ink_retry::InkRetry::new(ctx, LINK_THUMBS, &nodes);
                let request = ThumbRequest::for_cell(rect.width().max(rect.height()), painter.pixels_per_point());
                let state = store.state(ctx, &nodes, &NodeThumb { uid, node: art.id }, &request, Priority::VISIBLE);
                store.paint(painter, rect, &state, &ThumbPaint::default());
            })
        },
    );
}

pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(host) = app.dialogs() else { return };
    let id = dialog_id(KEY);
    let Some((drawing, node, edit)) =
        host.with(|host| host.get_mut_by_id::<RepeaterStyle>(id).map(|style| (style.drawing, style.node, style.edit.take())))
    else {
        return;
    };
    let Some(active) = app.session.active().filter(|state| (state.uid, state.reverts) == drawing && repeated_art(&state.doc, node).is_some()) else {
        host.with(|host| host.cancel_by_id(ctx, id));
        return;
    };
    let mut doc = active.doc.clone();
    if let Some((command, edit)) = edit {
        let handled = if command == adjustment::OPEN {
            adjustment::open(app, drawing, node, id).map(|preview| {
                host.with(|host| {
                    if let Some(style) = host.get_mut_by_id::<RepeaterStyle>(id) {
                        style.adjustment = Some(preview);
                    }
                });
                Value::Null
            })
        } else {
            app.run(command, edit)
        };
        if let Err(error) = handled {
            app.status(error);
        }
        if let Some(state) = app.session.active() {
            doc = state.doc.clone();
        }
    }
    let adjustment = host.with(|host| host.get_by_id::<RepeaterStyle>(id).and_then(|style| style.adjustment.clone()));
    if let Some(preview) = adjustment {
        adjustment::pump(app, node, preview);
    }
    host.with(|host| {
        if let Some(style) = host.get_mut_by_id::<RepeaterStyle>(id) {
            style.doc = doc;
            style.presets = app.session.prefs.repeater_presets.keys().cloned().collect();
            style.template = selected_template(app);
        }
    });
}

#[cfg(test)]
mod tests {
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    /// The window's dialogs with Repeater Style open over a Repeater of two sources, named First and Second.
    fn dialog() -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        for (x, name) in [(150, "First"), (170, "Second")] {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
            app.session
                .edit("Name", |doc, _| {
                    doc.node_mut(NodeId(id)).unwrap().name = Some(name.to_owned());
                    Ok(())
                })
                .unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            app.ui_ctx = Some(ui.ctx().clone());
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            crate::dialogs::host::pump(app, ui.ctx());
        });
        open(&mut panel.app()).unwrap();
        panel.frame();
        panel.frame();
        panel
    }

    /// The selected Repeater's sources, in order.
    fn sources(panel: &Panel) -> Vec<NodeId> {
        let app = panel.app();
        let state = app.session.active().unwrap();
        repeated_art(&state.doc, state.selection.objects[0]).unwrap().iter().map(|source| source.id).collect()
    }

    fn option(panel: &Panel, key: &str) -> Value {
        panel.app().session.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0][key].clone()
    }

    fn steps(panel: &Panel) -> usize {
        panel.app().session.active().unwrap().history.undo.len()
    }

    /// Types `text` into Minimum Separation and leaves the field with Tab. Enter would also press the dialog's Close.
    fn type_separation(panel: &mut Panel, text: &str) {
        panel.click_role("Minimum Separation", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
    }

    /// Where Close, the first and last buttons of the source row, Randomize Sources and Minimum Separation are, once
    /// the dialog has taken its size.
    fn rects(panel: &mut Panel) -> Vec<egui::Rect> {
        for _ in 0..3 {
            panel.frame();
        }
        let buttons = ["Close", "Add Symbol", "Move Later", "Randomize Sources"].map(|name| (name, Role::BUTTON));
        buttons.into_iter().chain([("Minimum Separation", Role::SPIN_BUTTON)]).map(|(name, role)| panel.rect_role(name, role)).collect()
    }

    /// Whether Replace, Remove, Move Earlier and Move Later are on.
    fn source_buttons(panel: &Panel) -> [bool; 4] {
        ["Replace", "Remove", "Move Earlier", "Move Later"].map(|name| panel.enabled_role(name, Role::BUTTON))
    }

    /// Selecting a source turns on the buttons that act on it and moves no control of the dialog (#13886).
    #[test]
    fn selecting_a_source_keeps_the_dialog_in_place() {
        let mut panel = dialog();
        let before = rects(&mut panel);
        assert_eq!(source_buttons(&panel), [false; 4], "no source is selected");
        panel.click("First");
        assert_eq!(rects(&mut panel), before);
        assert_eq!(source_buttons(&panel), [false, true, false, true], "no symbol is chosen, and the first source is selected");
        panel.click_role("Move Later", Role::BUTTON);
        assert_eq!(rects(&mut panel), before);
        assert_eq!(source_buttons(&panel), [false, true, true, false], "the source is the last one now");
    }

    /// Each source button acts on the selected source, and changes nothing while it is dimmed.
    #[test]
    fn the_source_buttons_act_only_where_they_can() {
        let mut panel = dialog();
        let order = sources(&panel);
        let reversed = [order[1], order[0]];
        let press = |panel: &mut Panel, name: &str, on: bool| {
            let undo = steps(panel);
            assert_eq!(panel.enabled_role(name, Role::BUTTON), on, "{name}");
            panel.click_role(name, Role::BUTTON);
            panel.frame();
            assert_eq!(steps(panel), undo + usize::from(on), "{name}");
            sources(panel)
        };
        for name in ["Replace", "Remove", "Move Earlier", "Move Later"] {
            assert_eq!(press(&mut panel, name, false), order, "no source is selected");
        }
        panel.click("First");
        assert_eq!(press(&mut panel, "Replace", false), order);
        assert_eq!(press(&mut panel, "Add Symbol", false), order);
        assert_eq!(press(&mut panel, "Move Earlier", false), order);
        assert_eq!(press(&mut panel, "Move Later", true), reversed);
        assert_eq!(press(&mut panel, "Move Later", false), reversed);
        assert_eq!(press(&mut panel, "Move Earlier", true), order);
        assert_eq!(press(&mut panel, "Remove", true), [order[1]]);
        panel.click("Second");
        assert_eq!(press(&mut panel, "Remove", false), [order[1]], "a Repeater keeps its only source");
    }

    /// Add Symbol needs a symbol and puts it last. Replace needs a source too and puts the symbol where the source was.
    #[test]
    fn add_and_replace_use_the_chosen_symbol() {
        let mut panel = dialog();
        let repeater = panel.app().session.active().unwrap().selection.objects[0];
        let extra = panel.app().run("shape.rectangle", json!({"x": 185, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        panel.app().run("symbol.new", json!({"name": "Dot", "ids": [extra]})).unwrap();
        panel.app().run("select.set", json!({"ids": [repeater.0]})).unwrap();
        panel.frame();
        /// Which of the Repeater's sources are instances of Dot.
        fn dots(panel: &Panel) -> Vec<bool> {
            let ids = sources(panel);
            let app = panel.app();
            let doc = &app.session.active().unwrap().doc;
            ids.iter().map(|id| matches!(&doc.node(*id).unwrap().kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot")).collect()
        }
        assert!(!panel.enabled_role("Add Symbol", Role::BUTTON), "no symbol is chosen");
        panel.click("Symbol");
        panel.click("Dot");
        assert_eq!(source_buttons(&panel), [false; 4], "a symbol alone");
        panel.click("First");
        assert_eq!(source_buttons(&panel), [true, true, false, true], "a symbol and the first source");
        panel.click_role("Replace", Role::BUTTON);
        panel.frame();
        assert_eq!(dots(&panel), [true, false]);
        panel.click_role("Add Symbol", Role::BUTTON);
        panel.frame();
        assert_eq!(dots(&panel), [true, false, true]);
    }

    /// Randomize Sources and Minimum Separation stay, dimmed until Selection and Geometry read them.
    #[test]
    fn the_seed_and_separation_controls_stay_and_dim_while_they_do_nothing() {
        let mut panel = dialog();
        let before = rects(&mut panel);
        let undo = steps(&panel);
        let enabled =
            |panel: &Panel| (panel.enabled_role("Randomize Sources", Role::BUTTON), panel.enabled_role("Minimum Separation", Role::SPIN_BUTTON));
        assert_eq!(enabled(&panel), (false, false), "all sources on a grid");
        panel.click_role("Randomize Sources", Role::BUTTON);
        type_separation(&mut panel, "5");
        assert_eq!(steps(&panel), undo, "a dimmed control changes nothing");

        panel.app().run("object.repeater.options", json!({"sourceSelection": "random"})).unwrap();
        assert_eq!(rects(&mut panel), before);
        assert_eq!(enabled(&panel), (true, false));
        let seed = option(&panel, "sourceSeed").as_u64().unwrap();
        panel.click_role("Randomize Sources", Role::BUTTON);
        panel.frame();
        assert_eq!(option(&panel, "sourceSeed").as_u64(), Some(seed + 1));

        panel.app().run("object.repeater.options", json!({"geometry": "halton"})).unwrap();
        assert_eq!(rects(&mut panel), before);
        assert_eq!(enabled(&panel), (true, true));
        type_separation(&mut panel, "5");
        assert_eq!(option(&panel, "scatterOptions")["minimumSeparation"], json!(5.0));
    }
}
