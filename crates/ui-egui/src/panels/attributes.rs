//! Attributes panel: Overprint Fill / Overprint Stroke, Show / Don't Show Center, Reverse Path
//! Direction Off / On, the fill rule (non-zero winding or even-odd), Image Map, URL (with the
//! recent URLs and a Browser button) and the note. The menu hides the options and shows the note,
//! and its Panel Options… sets how many recent URLs the URL menu lists ([`PanelOptions`]).
//! Everything reads `attributes.info` ([`vectorcraft_engine::Session::attributes_info`]) and acts
//! through `attributes.set`, `path.reverse` and `path.setFillRule`.

use std::ops::ControlFlow::{Break, Continue};
use std::sync::Arc;

use craft::behavior::{IconId, Mixed, Value as Valued};
use craft::keymap::CommandRef;
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, Entry, FieldLayout, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::menu::PanelRow;
use craft::ui::pickers::{ComboBox, Select};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::text::TextField;
use craft_geom::FillRule;
use egui::Ui;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{ImageMap, NodeId, NodeKind};
use vectorcraft_engine::cmd::{AttributesInfo, RECENT_URLS};

use super::{part_hidden, selection_len, selection_target, set_part_hidden};
use crate::VectorcraftApp;

/// The part store's key for the options (centre, direction, fill rule, image map, URL).
const OPTIONS_KEY: &str = "attr-hide-options";
/// The part store's key for the note field.
const NOTE_KEY: &str = "attr-hide-note";
/// The UI command that opens Panel Options.
const PANEL_OPTIONS: &str = "ui.attributesPanelOptions";

/// How many recent URLs the URL menu lists by default (VectorCraft's own value).
pub const DEFAULT_RECENT_URLS: u8 = 10;

/// Attributes panel options (≡ › Panel Options…), kept with the UI state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PanelOptions {
    /// How many of the recent URLs the URL menu lists, 1 to [`RECENT_URLS`]. A saved value that is
    /// not a whole number in that range reads as [`DEFAULT_RECENT_URLS`].
    #[serde(deserialize_with = "saved_count")]
    pub recent_urls: u8,
}

impl Default for PanelOptions {
    fn default() -> Self {
        Self { recent_urls: DEFAULT_RECENT_URLS }
    }
}

impl PanelOptions {
    /// How many recent URLs the URL menu lists: [`Self::recent_urls`], or the default when it is
    /// out of range.
    pub fn shown(&self) -> usize {
        Some(usize::from(self.recent_urls)).filter(|n| (1..=RECENT_URLS).contains(n)).unwrap_or(usize::from(DEFAULT_RECENT_URLS))
    }
}

/// A saved count of recent URLs: a whole number from 1 to [`RECENT_URLS`], anything else the default.
fn saved_count<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(count(&v).unwrap_or(DEFAULT_RECENT_URLS))
}

/// `v` as a count of recent URLs, when it is a whole number from 1 to [`RECENT_URLS`].
fn count(v: &Value) -> Option<u8> {
    let n = v.as_f64().filter(|n| n.fract() == 0.0 && (1.0..=RECENT_URLS as f64).contains(n))?;
    u8::try_from(n as u64).ok()
}

/// `ui.attributesPanelOptions {count?}`: without `count`, open Panel Options on the panel's
/// options; otherwise set how many recent URLs the URL menu lists and answer the options. A count
/// that is not a whole number from 1 to 30 is an error, and nothing changes.
pub fn set_options(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let Some(c) = p.get("count") else {
        return crate::dialogs::attributes_panel_options::open(app);
    };
    let n = count(c).ok_or("`count` must be a whole number from 1 to 30")?;
    app.ui.attributes_panel.recent_urls = n;
    Ok(json!({ "count": n }))
}

/// The recent URLs the URL menu lists, newest first: as many as Panel Options sets.
fn menu_urls(app: &VectorcraftApp) -> &[String] {
    let urls = &app.session.recent_urls;
    &urls[..urls.len().min(app.ui.attributes_panel.shown())]
}

/// The key the memo of [`info`] is valid for: the document and revision, and the selection's size
/// and ends.
pub(crate) type AttrKey = (u64, u64, usize, Option<NodeId>, Option<NodeId>);

/// The panel's values and whether the targets hold paths (direction and fill rule apply),
/// recomputed only when the document or the selection changes.
fn info(app: &mut VectorcraftApp) -> (Arc<AttributesInfo>, bool) {
    let Some(st) = app.session.active() else { return Default::default() };
    let sel = &st.selection.objects;
    let key: AttrKey = (st.uid, st.revision, sel.len(), sel.first().copied(), sel.last().copied());
    if let Some((k, v)) = &app.canvas.attributes_info
        && *k == key
    {
        return v.clone();
    }
    let info = app.session.attributes_info();
    let paths = info
        .ids
        .iter()
        .filter_map(|id| st.doc.node(*id))
        .any(|n| n.try_walk(&mut |c| if matches!(c.kind, NodeKind::Path { guide: false, .. }) { Break(()) } else { Continue(()) }).is_break());
    let v = (Arc::new(info), paths);
    app.canvas.attributes_info = Some((key, v.clone()));
    v
}

/// A value the targets share, or mixed where they differ (`None`).
fn or_mixed<T>(v: Option<T>) -> Mixed<T> {
    v.map_or(Mixed::Mixed, Mixed::Same)
}

/// The name a framework label shows for a catalog string written with a trailing colon: the
/// framework draws the colon itself.
pub(crate) fn side_name(label: &str) -> String {
    label.trim_end().trim_end_matches([':', '：']).trim_end().to_owned()
}

/// A pair of icon segments choosing one of two values (`current`: the targets' value, mixed where
/// they differ, which picks none); returns the value picked. Each item is the icon, its tip and
/// the value.
fn pair<T: Valued>(ui: &mut Ui, name: &'static str, enabled: bool, current: Option<T>, items: [(&'static str, &'static str, T); 2]) -> Option<T> {
    let entries = items.map(|(icon, tip, v)| Entry::new(v, tip).icon(IconId::new(icon)));
    Segmented::new(name, Bind::given(or_mixed(current)), &entries).enabled(enabled).show(ui).events.committed().cloned()
}

/// The panel: the rows only read; their edits are collected and run once the rows are drawn.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let (info, paths) = info(app);
    let has = !info.ids.is_empty();
    // With an object of a symbol instance's art selected, the image map, URL and note are the instance's; overprint
    // and Show Center belong to the object itself and are dimmed. The instance holds no paths, so the path direction
    // and the fill rule are dimmed too.
    let own = has && !info.symbol_part;
    // The URL and Note fields drop an unfinished value when the selection target changes.
    let target = selection_target(app);
    // (command, params) for each edit of this pass; errors show in the status bar through `run`.
    let mut acts: Vec<(&'static str, Value)> = Vec::new();
    Row::new().show(ui, |ui, _| {
        for (label, key, value, differs) in [
            (tl!("Overprint Fill"), "overprintFill", info.overprint_fill, info.overprint_fill_differs),
            (tl!("Overprint Stroke"), "overprintStroke", info.overprint_stroke, info.overprint_stroke_differs),
        ] {
            // Only values that differ show the dash: with nothing to overprint the box is unchecked.
            let shown = if differs { Mixed::Mixed } else { Mixed::Same(value.unwrap_or(false)) };
            // A click on a mixed or unchecked box turns it on; on a checked box, off.
            let edit = Checkbox::new(Bind::given(shown)).label(label).enabled(own).show(ui);
            if let Some(on) = edit.events.committed() {
                acts.push(("attributes.set", json!({ key: *on })));
            }
        }
    });
    if !part_hidden(app, OPTIONS_KEY) {
        Divider::horizontal().show(ui);
        Row::new().wrap(true).show(ui, |ui, _| {
            let center = [("dc-center-hide", tl!("Don't Show Center"), false), ("dc-center-show", tl!("Show Center"), true)];
            acts.extend(pair(ui, tl!("Show Center"), own, info.show_center, center).map(|v| ("attributes.set", json!({ "showCenter": v }))));
            let dir = [("dc-dir-off", tl!("Reverse Path Direction Off"), false), ("dc-dir-on", tl!("Reverse Path Direction On"), true)];
            acts.extend(pair(ui, tl!("Reverse Path Direction"), paths, info.reversed, dir).map(|v| ("path.reverse", json!({ "reversed": v }))));
            let rules = [
                ("dc-rule-nonzero", tl!("Use Non-Zero Winding Fill Rule"), FillRule::NonZero),
                ("dc-rule-evenodd", tl!("Use Even-Odd Fill Rule"), FillRule::EvenOdd),
            ];
            let rule = pair(ui, tl!("Fill Rule"), paths, info.fill_rule, rules);
            acts.extend(rule.map(|r| ("path.setFillRule", json!({ "rule": if r == FillRule::EvenOdd { "evenOdd" } else { "nonZero" } }))));
        });
        let url = info.url.clone().filter(|u| !u.is_empty());
        let maps = ImageMap::ALL.map(|m| Entry::new(m, m.label()));
        let name = side_name(tl!("Image Map:"));
        Field::new(name.clone()).show(ui, |ui, _| {
            Row::new().wrap(true).show(ui, |ui, _| {
                // With nothing selected the menu shows None, as for an object without an image map.
                let map = if has { info.image_map } else { Some(ImageMap::None) };
                let pick = Select::new(name.clone(), Bind::given(or_mixed(map)), &maps).enabled(has).show(ui);
                acts.extend(pick.events.committed().map(|m| ("attributes.set", json!({ "imageMap": m }))));
                let browser = Button::new(tl!("Browser")).enabled(url.is_some()).tooltip(tl!("Open the URL in the web browser")).show(ui);
                if browser.clicked() {
                    acts.push(("attributes.openUrl", json!({})));
                }
            });
        });
        // With no recent URLs the options have nothing to list and the chevron does nothing.
        let recent: Vec<Entry<String>> = menu_urls(app).iter().map(|u| Entry::new(u.clone(), u.clone())).collect();
        let name = side_name(tl!("URL:"));
        Field::new(name.clone()).show(ui, |ui, _| {
            let edit = ComboBox::new(name.clone(), Bind::given(or_mixed(info.url.clone())), &recent).enabled(has).edit_target(&target).show(ui);
            acts.extend(edit.edit.events.committed().map(|u| ("attributes.set", json!({ "url": u }))));
        });
    }
    if !part_hidden(app, NOTE_KEY) {
        Divider::horizontal().show(ui);
        let name = side_name(tl!("Note:"));
        Field::new(name.clone()).layout(FieldLayout::Above).show(ui, |ui, _| {
            let edit = TextField::new(name.clone(), Bind::given(or_mixed(info.note.clone()))).lines(3).enabled(has).edit_target(&target).show(ui);
            acts.extend(edit.events.committed().map(|n| ("attributes.set", json!({ "note": n }))));
        });
    }
    if !has && selection_len(app) == 0 {
        Text::new(tl!("No Selection")).shade(Shade::Muted).show(ui);
    }
    for (id, params) in acts {
        app.run(id, params).ok();
    }
}

/// The panel's hideable parts, each as its UI command, part-store key and menu titles (shown, hidden).
fn parts() -> [(&'static str, &'static str, &'static str, &'static str); 2] {
    [
        ("ui.attributes.options", OPTIONS_KEY, tl!("Hide Options"), tl!("Show Options")),
        ("ui.attributes.note", NOTE_KEY, tl!("Hide Note"), tl!("Show Note")),
    ]
}

/// The panel menu's rows: hide or show the options and the note, then Panel Options….
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    parts().into_iter().map(|p| p.0).chain([PANEL_OPTIONS]).map(|id| PanelRow::Command(CommandRef::new(id))).collect()
}

/// The titles of the rows of [`menu_rows`]: Hide or Show by whether the part is hidden.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    for (id, key, hide, show) in parts() {
        states.set(CommandRef::new(id), CommandState::new().title(if part_hidden(app, key) { show } else { hide }));
    }
    states.set(CommandRef::new(PANEL_OPTIONS), CommandState::new().title(tl!("Panel Options…")));
}

/// Runs the panel's own UI commands: flips the options or the note; `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    let (_, key, ..) = parts().into_iter().find(|p| p.0 == id)?;
    let hidden = !part_hidden(app, key);
    set_part_hidden(app, key, hidden);
    Some(Ok(json!({ "hidden": hidden })))
}

/// `attributes.openUrl {url?}`: open `url`, else the selection's URL, in the web browser.
pub(crate) fn open_url(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    app.refuse_automation("attributes.openUrl")?;
    let url = match p.get("url").and_then(Value::as_str) {
        Some(u) => u.to_string(),
        None => app.session.attributes_info().url.filter(|u| !u.is_empty()).ok_or("the selection has no URL (or they differ)")?,
    };
    app.open_document_url(&url)?;
    Ok(json!({ "url": url }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
        app.session.execute(id, &p).unwrap()
    }

    /// The URLs the app asked egui to open in one frame.
    fn opened(app: &mut VectorcraftApp) -> Vec<String> {
        let mut out = crate::testing::ui_context().run_ui(egui::RawInput::default(), |ui| app.tick(ui.ctx()));
        out.textures_delta.clear();
        out.platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn panel_shows_the_selections_attributes() {
        let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
        run(&mut panel.app(), "file.new", json!({"width": 100, "height": 100}));
        panel.frame();
        assert!(panel.shows("No Selection") && panel.shows("Overprint Fill"));
        assert!(!panel.enabled("Overprint Fill"), "nothing selected to overprint");
        run(&mut panel.app(), "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        run(&mut panel.app(), "attributes.set", json!({"url": "https://example.com/a", "note": "first note", "imageMap": "polygon"}));
        panel.frame();
        assert_eq!(panel.value("URL").as_deref(), Some("https://example.com/a"));
        assert_eq!(panel.value("Note").as_deref(), Some("first note"));
        assert_eq!(panel.value("Image Map").as_deref(), Some("Polygon"));
        assert!(panel.shows("Browser") && panel.enabled("Browser") && !panel.shows("No Selection"));
        // A click turns overprint on, and a click on it turns it off.
        let fill = |panel: &Panel| info(&mut panel.app()).0.overprint_fill;
        panel.click("Overprint Fill");
        assert_eq!(fill(&panel), Some(true));
        panel.click("Overprint Fill");
        assert_eq!(fill(&panel), Some(false));
        // The URL button opens the selection's URL.
        let (found, paths) = info(&mut panel.app());
        assert!(paths && found.url.as_deref() == Some("https://example.com/a"));
        assert_eq!(open_url(&mut panel.app(), &json!({})).unwrap()["url"], "https://example.com/a");
        // Two objects whose values differ show blanks.
        let b = run(&mut panel.app(), "shape.ellipse", json!({"x": 60, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let a = panel.app().session.active().unwrap().doc.layers[0].children().unwrap()[0].id.0;
        run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
        panel.frame();
        assert_ne!(panel.value("URL").as_deref(), Some("https://example.com/a"));
        assert_ne!(panel.value("Note").as_deref(), Some("first note"));
        assert!(!panel.enabled("Browser"));
        assert!(open_url(&mut panel.app(), &json!({})).is_err());
    }

    /// The Overprint boxes show a dash only where the selected objects differ. With nothing selected they are unchecked
    /// and dimmed, so selecting an object that does not overprint leaves their mark alone, and the Image Map menu shows
    /// None. A box whose object has nothing to overprint is unchecked.
    #[test]
    fn overprint_boxes_are_unchecked_with_nothing_to_overprint_and_mixed_only_where_objects_differ() {
        let shown = |panel: &Panel| ["Overprint Fill", "Overprint Stroke"].map(|name| panel.toggled(name));
        let (app, a, b) = twins();
        let mut panel = Panel::new(app, show);
        run(&mut panel.app(), "select.set", json!({"ids": []}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Same(false)); 2], "nothing is selected");
        assert!(!panel.enabled("Overprint Fill") && !panel.enabled("Overprint Stroke"));
        assert_eq!(panel.value("Image Map").as_deref(), Some("None"));

        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Same(false)); 2], "the object does not overprint");
        assert!(panel.enabled("Overprint Fill") && panel.enabled("Overprint Stroke"));

        run(&mut panel.app(), "attributes.set", json!({"overprintFill": true, "imageMap": "polygon", "ids": [a]}));
        run(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Mixed), Some(Mixed::Same(false))], "only the fills differ");
        assert_ne!(panel.value("Image Map").as_deref(), Some("None"), "the image maps differ");

        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        let items = panel.app().session.active().unwrap().doc.node(NodeId(a)).unwrap().appearance.items.clone();
        let stroke = items.iter().position(|i| !i.is_fill()).unwrap();
        run(&mut panel.app(), "appearance.removeItem", json!({"index": stroke, "ids": [a]}));
        panel.frame();
        assert_eq!(shown(&panel), [Some(Mixed::Same(true)), Some(Mixed::Same(false))], "the object has no stroke");
    }

    /// With an object of a dynamic symbol instance's art selected, the Note, URL and Image Map fields show the
    /// instance's values and a note typed there changes the instance's note in one undo step. Overprint, Show Center,
    /// the path direction and the fill rule belong to the selected object and are dimmed.
    #[test]
    fn a_selected_object_of_a_symbol_instance_shows_and_edits_the_instances_note() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let left = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let right = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let instance = run(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].as_u64().unwrap();
        let attrs = json!({"ids": [instance], "note": "instance note", "url": "https://example.com/instance", "imageMap": "rectangle"});
        run(&mut app, "attributes.set", attrs);
        run(&mut app, "select.set", json!({"ids": [instance]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        assert!(panel.enabled_role("Overprint Fill", Role::CHECK_BOX), "the instance selected whole takes overprinting");
        run(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        settle(&mut panel);
        let fields = [("Note", Role::MULTILINE_TEXT_INPUT), ("URL", Role::COMBO_BOX), ("Image Map", Role::COMBO_BOX)];
        assert_eq!(
            fields.map(|(f, r)| panel.value_role(f, r)).each_ref().map(Option::as_deref),
            [Some("instance note"), Some("https://example.com/instance"), Some("Rectangle")],
            "the fields show the instance's note, URL and image map"
        );
        assert!(fields.iter().all(|(f, r)| panel.enabled_role(f, *r)), "the instance's note, URL and image map can change");
        let dimmed = [
            ("Overprint Fill", Role::CHECK_BOX),
            ("Overprint Stroke", Role::CHECK_BOX),
            ("Show Center", Role::RADIO_BUTTON),
            ("Don't Show Center", Role::RADIO_BUTTON),
            ("Reverse Path Direction On", Role::RADIO_BUTTON),
            ("Use Even-Odd Fill Rule", Role::RADIO_BUTTON),
        ];
        let enabled: Vec<&str> = dimmed.iter().filter(|(f, r)| panel.enabled_role(f, *r)).map(|(f, _)| *f).collect();
        assert_eq!(enabled, Vec::<&str>::new(), "the selected object's own attributes are dimmed");
        let boxes = ["Overprint Fill", "Overprint Stroke"].map(|name| panel.toggled(name));
        assert_eq!(boxes, [Some(Mixed::Same(false)); 2], "the dimmed overprint boxes show no dash");

        unfinished(&mut panel, "Note", "typed note");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(url_and_note(&panel, instance).1.as_deref(), Some("typed note"), "the note changes on the instance");
        assert!(panel.app().session.active().unwrap().selection.symbol_part.is_some(), "the object stays selected");
        run(&mut panel.app(), "edit.undo", json!({}));
        assert_eq!(url_and_note(&panel, instance).1.as_deref(), Some("instance note"), "one undo brings the note back");
    }

    /// Two rectangles with the same URL and note, the first selected: the app and both ids.
    fn twins() -> (VectorcraftApp, u64, u64) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        let b = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        run(&mut app, "attributes.set", json!({"ids": [a, b], "url": "https://example.com/same", "note": "same note"}));
        run(&mut app, "select.set", json!({"ids": [a]}));
        (app, a, b)
    }

    /// The URL and note of the object `id`.
    fn url_and_note(panel: &Panel, id: u64) -> (Option<String>, Option<String>) {
        let info = panel.app().session.execute("attributes.info", &json!({"ids": [id]})).unwrap();
        (info["url"].as_str().map(str::to_owned), info["note"].as_str().map(str::to_owned))
    }

    /// Selects `field` and types `text` over its value, leaving it unfinished.
    fn unfinished(panel: &mut Panel, field: &str, text: &str) {
        panel.focus(field);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        assert_eq!(panel.value(field).as_deref(), Some(text), "the {field} field shows the unfinished text");
    }

    /// Two frames: the fields' nodes read the values of a new edit target from the second frame after it changes.
    fn settle(panel: &mut Panel) {
        panel.frame();
        panel.frame();
    }

    /// A point of the panel below its fields, where a click only takes the focus away.
    fn below(panel: &Panel) -> egui::Pos2 {
        panel.rect("Note").center_bottom() + egui::vec2(0.0, 40.0)
    }

    const SAME: (Option<&str>, Option<&str>) = (Some("https://example.com/same"), Some("same note"));

    fn same(v: &(Option<String>, Option<String>)) -> (Option<&str>, Option<&str>) {
        (v.0.as_deref(), v.1.as_deref())
    }

    /// An unfinished URL or note belongs to the object it was typed for: after the selection moves to an object with
    /// the same URL and note, the field shows that object's value, and Enter or a click elsewhere changes neither
    /// object. Typed for the object still selected, the text applies and the field keeps the focus until it is left.
    #[test]
    fn unfinished_url_and_note_stay_with_the_objects_they_were_typed_for() {
        let (app, a, b) = twins();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();

        unfinished(&mut panel, "URL", "https://example.com/typed");
        run(&mut panel.app(), "select.set", json!({"ids": [b]}));
        settle(&mut panel);
        assert_eq!(panel.value("URL").as_deref(), Some("https://example.com/same"), "the URL field shows the new object's URL");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!((same(&url_and_note(&panel, a)), same(&url_and_note(&panel, b))), (SAME, SAME), "Enter commits the old URL to neither object");

        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("same note"), "the Note field shows the new object's note");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(
            (same(&url_and_note(&panel, a)), same(&url_and_note(&panel, b))),
            (SAME, SAME),
            "a click elsewhere commits the old note to neither object"
        );

        // Typed for the object that stays selected, the text applies.
        unfinished(&mut panel, "Note", "kept note");
        panel.frame();
        assert!(panel.focused("Note"), "the field keeps the focus while the selection stays");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(url_and_note(&panel, a).1.as_deref(), Some("kept note"));
        unfinished(&mut panel, "URL", "https://example.com/kept");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(url_and_note(&panel, a).0.as_deref(), Some("https://example.com/kept"));
        assert_eq!(same(&url_and_note(&panel, b)), SAME);
    }

    /// File › Revert drops an unfinished note: the restored object keeps its id, URL and note, and a click elsewhere
    /// leaves the note as the file has it.
    #[test]
    fn file_revert_drops_an_unfinished_note() {
        let (mut app, a, _) = twins();
        let dir = vectorcraft_testkit::TempDir::new("attributes-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        run(&mut app, "shape.ellipse", json!({"x": 0, "y": 50, "width": 30, "height": 30}));
        run(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("same note"), "the Note field shows the restored note");
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(same(&url_and_note(&panel, a)), SAME, "the reverted object keeps the file's note");
    }

    /// Undo drops an unfinished URL, though the object it takes away and the object made and selected after it have
    /// the same id and no URL: Enter leaves the new object without one.
    #[test]
    fn undo_drops_an_unfinished_url() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        run(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "URL", "https://example.com/typed");
        run(&mut panel.app(), "edit.undo", json!({}));
        let b = run(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap();
        assert_eq!(b, a, "the new rectangle has the undone rectangle's id");
        run(&mut panel.app(), "select.set", json!({"ids": [b]}));
        settle(&mut panel);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(url_and_note(&panel, b).0.as_deref(), Some(""), "Enter leaves the new rectangle without a URL");
    }

    /// Redo drops an unfinished note, though the object keeps its id and the step Redo restores leaves its note as it
    /// was: a click elsewhere leaves that note.
    #[test]
    fn redo_drops_an_unfinished_note() {
        let (mut app, a, _) = twins();
        run(&mut app, "attributes.set", json!({"ids": [a], "url": "https://example.com/redone"}));
        run(&mut app, "edit.undo", json!({}));
        run(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "edit.redo", json!({}));
        run(&mut panel.app(), "select.set", json!({"ids": [a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("same note"), "the Note field shows the object's note");
        let at = below(&panel);
        panel.click_at(at);
        let (url, note) = url_and_note(&panel, a);
        assert_eq!(
            (url.as_deref(), note.as_deref()),
            (Some("https://example.com/redone"), Some("same note")),
            "Redo restores the URL and a click elsewhere keeps the note"
        );
    }

    /// The same objects selected in another order keep an unfinished note, and a click elsewhere gives it to both.
    #[test]
    fn an_unfinished_note_stays_when_the_same_objects_are_selected_in_another_order() {
        let (mut app, a, b) = twins();
        run(&mut app, "select.set", json!({"ids": [a, b]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "select.set", json!({"ids": [b, a]}));
        settle(&mut panel);
        assert_eq!(panel.value("Note").as_deref(), Some("typed note"), "the Note field keeps the unfinished note");
        let at = below(&panel);
        panel.click_at(at);
        let notes = (url_and_note(&panel, a).1, url_and_note(&panel, b).1);
        assert_eq!((notes.0.as_deref(), notes.1.as_deref()), (Some("typed note"), Some("typed note")), "both objects take the note");
    }

    /// Selecting a part of a symbol instance drops an unfinished note: a selected part takes no note, so selecting the
    /// instance again and clicking elsewhere leaves the instance's note.
    #[test]
    fn selecting_a_part_of_the_instance_drops_an_unfinished_note() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        let left = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let right = run(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let instance = run(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].as_u64().unwrap();
        run(&mut app, "attributes.set", json!({"ids": [instance], "note": "instance note"}));
        run(&mut app, "select.set", json!({"ids": [instance]}));
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(320.0, 480.0));
        panel.frame();
        unfinished(&mut panel, "Note", "typed note");
        run(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        settle(&mut panel);
        assert_ne!(panel.value("Note").as_deref(), Some("typed note"), "the Note field drops the unfinished note");
        run(&mut panel.app(), "select.set", json!({"ids": [instance]}));
        settle(&mut panel);
        let at = below(&panel);
        panel.click_at(at);
        assert_eq!(url_and_note(&panel, instance).1.as_deref(), Some("instance note"), "the instance keeps its note");
    }

    /// Only web and mail URLs reach the browser.
    #[test]
    fn the_browser_opens_web_and_mail_urls_only() {
        for ok in ["https://example.com/a", "HTTP://example.com", "mailto:someone@example.com"] {
            assert!(crate::browsable_url(ok).is_ok(), "{ok}");
        }
        for refused in [
            "file:///tmp/a.html",
            "javascript:void(0)",
            "ms-settings:",
            "smb://host/share",
            "x-app://run",
            "example.com",
            " https://example.com",
            "https://a\nb",
            "",
        ] {
            assert!(crate::browsable_url(refused).is_err(), "{refused}");
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        run(&mut app, "attributes.set", json!({"url": "file:///tmp/run.desktop"}));
        assert!(open_url(&mut app, &json!({})).is_err());
        assert!(open_url(&mut app, &json!({"url": "vscode://file/x"})).is_err());
        assert!(opened(&mut app).is_empty());
        open_url(&mut app, &json!({"url": "https://example.com/b"})).unwrap();
        assert_eq!(opened(&mut app), ["https://example.com/b"]);
    }

    /// The URL menu lists the newest 10 recent URLs by default, and `ui.attributesPanelOptions`
    /// sets how many it lists, from 1 to 30, kept with the UI state. A lower count hides the older
    /// URLs without forgetting them, and a count that is not a whole number from 1 to 30 is an
    /// error that changes nothing.
    #[test]
    fn panel_options_set_how_many_recent_urls_the_menu_lists() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 100, "height": 100}));
        run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        for i in 0..32 {
            run(&mut app, "attributes.set", json!({"url": format!("https://example.com/{i}")}));
        }
        assert!(menu_rows(&app).iter().any(|r| matches!(r, PanelRow::Command(c) if c.id == PANEL_OPTIONS)));
        assert_eq!((menu_urls(&app).len(), menu_urls(&app)[0].as_str()), (10, "https://example.com/31"));
        assert_eq!(app.run("ui.attributesPanelOptions", json!({"count": 1})).unwrap(), json!({"count": 1}));
        assert_eq!(menu_urls(&app), ["https://example.com/31"]);
        app.run("ui.attributesPanelOptions", json!({"count": 30.0})).unwrap();
        assert_eq!((menu_urls(&app).len(), menu_urls(&app)[29].as_str()), (30, "https://example.com/2"));
        for bad in [json!(0), json!(31), json!(2.5), json!(-1), json!("5"), Value::Null] {
            assert!(app.run("ui.attributesPanelOptions", json!({"count": bad})).is_err(), "{bad}");
        }
        assert_eq!(app.ui.attributes_panel.recent_urls, 30, "a refused count changes nothing");
        assert_eq!(app.session.recent_urls.len(), 30);
        // Kept with the UI state; UI state saved without it, or with a count out of range, lists 10.
        let back: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!(back.attributes_panel.recent_urls, 30);
        let old: crate::UiState = serde_json::from_value(json!({})).unwrap();
        assert_eq!(old.attributes_panel, PanelOptions::default());
        for saved in [json!(0), json!(99), json!(1000), json!(4.5), json!("12"), Value::Null] {
            let s: crate::UiState = serde_json::from_value(json!({"attributes_panel": {"recentUrls": saved}})).unwrap();
            assert_eq!(s.attributes_panel.shown(), 10, "{saved}");
        }
        assert_eq!(PanelOptions { recent_urls: 200 }.shown(), 10);
    }
}
