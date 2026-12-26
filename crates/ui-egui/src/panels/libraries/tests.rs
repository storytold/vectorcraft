use std::cell::{Cell, RefCell};
use std::rc::Rc;

use craft::ui::list::ThumbTarget;
use egui::{Key, Modifiers, Pos2, pos2};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel as Harness;
use crate::tests::picks::{answer_dialog, open_dialogs, poll, scripted};

/// A point inside the panel's list below every item, in the harness's room (300 x 1600).
const BELOW: Pos2 = pos2(150.0, 1400.0);

/// The name of the row that drags what [`CARRIED`] holds.
const SOURCE: &str = "Dragged";

thread_local! {
    /// What the test's drag source carries: art off the canvas or a swatch from another panel.
    static CARRIED: RefCell<Option<PanelDrag>> = const { RefCell::new(None) };
}

/// An app with a 200 x 200 document.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

/// The panel under a one-row list whose row drags what [`CARRIED`] holds when the drag starts, through the drag
/// session a real source starts. The row is always there, so the panel's rows stay where a test measured them.
fn with_source(app: &mut VectorcraftApp, ui: &mut Ui) {
    let rows = [SOURCE.to_string()];
    let _ = List::<String>::new("Source")
        .select(SelectMode::None)
        .natural_height(true)
        .drag_payload(|_: &ListDrag<String>| CARRIED.with(|carried| carried.borrow().clone()))
        .show_items(ui, &keyed(&rows, String::clone), &mut |key, _| ListRow::new(key.clone()));
    show(app, ui);
}

/// `drag` dragged from the source row and released at `at`.
fn drop_at(panel: &mut Harness, drag: PanelDrag, at: Pos2) {
    CARRIED.with(|carried| *carried.borrow_mut() = Some(drag));
    panel.frame();
    panel.drag_to(SOURCE, at, Modifiers::NONE);
    panel.frame();
}

/// A point just inside the top edge of the control named `name`.
fn top(panel: &Harness, name: &str) -> Pos2 {
    let r = panel.rect(name);
    pos2(r.center().x, r.top() + 2.0)
}

/// A point just inside the bottom edge of the control named `name`.
fn bottom(panel: &Harness, name: &str) -> Pos2 {
    let r = panel.rect(name);
    pos2(r.center().x, r.bottom() - 2.0)
}

/// A 10-point-tall rectangle at `x`, added to the library as graphic `name` when there is one →
/// its ids.
fn art(app: &mut VectorcraftApp, x: f64, name: Option<&str>) -> Vec<vectorcraft_doc::NodeId> {
    let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 10.0 + x, "height": 20})).unwrap()["id"].as_u64().unwrap();
    if let Some(name) = name {
        app.run("library.add", json!({"kind": "graphic", "ids": [id], "name": name})).unwrap();
    }
    vec![vectorcraft_doc::NodeId(id)]
}

/// New art at `x`, as the canvas drags it.
fn art_drag(app: &mut VectorcraftApp, x: f64) -> PanelDrag {
    let ids = art(app, x, None);
    let state = app.session.active().unwrap();
    PanelDrag::Art { document: state.uid, reverts: state.reverts, ids }
}

fn graphics(app: &mut VectorcraftApp) -> Vec<String> {
    let got = app.run("library.get", json!({})).unwrap();
    got["graphics"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap().to_string()).collect()
}

/// The search field filters items by name, ignoring case; groups show after the ungrouped
/// items, and a search nothing matches says so (#926).
#[test]
fn the_panel_searches_and_shows_groups() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    for (name, color) in [("Ocean Blue", "#0044aa"), ("Sun Yellow", "#ffcc00")] {
        app.run("library.add", json!({"kind": "fillColor", "color": color, "name": name})).unwrap();
    }
    let t = app.run("text.create", json!({"x": 10, "y": 80, "text": "Type"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [t]})).unwrap();
    app.run("library.add", json!({"kind": "charStyle", "name": "Headline"})).unwrap();
    app.run("library.createGroup", json!({"name": "Warm", "items": [{"kind": "fillColor", "item": "Sun Yellow"}]})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    assert!(panel.shows("Headline") && panel.shows("Warm"));
    assert!(panel.rect("Headline").top() < panel.rect("Warm").top(), "groups come after the ungrouped items");
    // "BLUE" finds the blue swatch only: the style and the group without a match are hidden.
    panel.type_into("Search", "BLUE");
    assert!(panel.shows("Ocean Blue") && !panel.shows("Headline") && !panel.shows("Warm"));
    panel.type_into("Search", "yellow");
    assert!(panel.shows("Warm") && !panel.shows("Headline"));
    panel.type_into("Search", "zzz");
    assert!(panel.shows("No results"));
}

/// A library imported from `styles` (character style names) and `groups` ([(name, its styles)])
/// → its id.
fn styled(app: &mut VectorcraftApp, styles: &[&str], groups: &[(&str, &[&str])]) -> String {
    let styles: Vec<Value> = styles.iter().enumerate().map(|(i, n)| json!({"name": n, "attrs": {"size": 8 + i}})).collect();
    let groups: Vec<Value> = groups
        .iter()
        .map(|(g, items)| json!({"name": g, "items": items.iter().map(|i| json!({"kind": "charStyle", "item": i})).collect::<Vec<_>>()}))
        .collect();
    let data = json!({"name": "Order", "charStyles": styles, "groups": groups}).to_string();
    app.run("library.import", json!({"data": data})).unwrap()["id"].as_str().unwrap().to_string()
}

fn style_order(app: &mut VectorcraftApp) -> Vec<String> {
    let got = app.run("library.get", json!({})).unwrap();
    got["charStyles"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect()
}

fn group_names(app: &mut VectorcraftApp) -> Vec<(String, Vec<String>)> {
    let got = app.run("library.get", json!({})).unwrap();
    let items = |g: &Value| g["items"].as_array().unwrap().iter().map(|i| i["item"].as_str().unwrap().to_string()).collect();
    got["groups"].as_array().unwrap().iter().map(|g| (g["name"].as_str().unwrap().to_string(), items(g))).collect()
}

/// The panel over styles A to D, D in Warm and Cool empty.
fn ordered() -> Harness {
    let mut app = app();
    styled(&mut app, &["A", "B", "C", "D"], &[("Warm", &["D"]), ("Cool", &[])]);
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel
}

/// The panel, with the drag source, over graphics Badge and Seal as rows, Seal in Logos.
fn logos() -> Harness {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    art(&mut app, 10.0, Some("Badge"));
    art(&mut app, 20.0, Some("Seal"));
    app.run("library.createGroup", json!({"name": "Logos", "items": [{"kind": "graphic", "item": "Seal"}]})).unwrap();
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, with_source);
    panel.frame();
    panel
}

fn item_onto_an_items_top_half_lands_before_it() {
    let mut panel = ordered();
    let to = top(&panel, "A");
    panel.drag_to("C", to, Modifiers::NONE);
    panel.frame();
    assert_eq!(style_order(&mut panel.app()), ["C", "A", "B", "D"]);
}

fn item_onto_a_grouped_items_bottom_half_lands_after_it_in_its_group() {
    let mut panel = ordered();
    let to = bottom(&panel, "D");
    panel.drag_to("A", to, Modifiers::NONE);
    panel.frame();
    assert_eq!(style_order(&mut panel.app()), ["B", "C", "D", "A"]);
    assert_eq!(group_names(&mut panel.app()), [("Warm".into(), vec!["D".to_string(), "A".into()]), ("Cool".into(), vec![])]);
}

fn item_onto_a_group_header_goes_into_that_group() {
    let mut panel = ordered();
    panel.drag("B", "Cool", Modifiers::NONE);
    panel.frame();
    assert_eq!(style_order(&mut panel.app()), ["A", "B", "C", "D"], "the order is kept");
    assert_eq!(group_names(&mut panel.app())[1], ("Cool".into(), vec!["B".to_string()]));
}

fn group_header_onto_a_groups_top_half_moves_the_group() {
    let mut panel = ordered();
    let to = top(&panel, "Warm");
    // The drag starts on Cool's title row (its heading), not the middle of the section, which lies in its body.
    let from = panel.rect_role("Cool", craft::ui::contract::Role::HEADING).center();
    panel.drag_between(from, to, Modifiers::NONE);
    panel.frame();
    assert_eq!(group_names(&mut panel.app()).iter().map(|(g, _)| g.as_str()).collect::<Vec<_>>(), ["Cool", "Warm"]);
}

fn item_dragged_out_of_every_group_leaves_its_group() {
    let mut app = app();
    styled(&mut app, &["A", "B", "C"], &[("Warm", &["A", "B", "C"])]);
    let mut panel = Harness::new(app, show);
    panel.frame();
    assert!(!panel.shows("Drop here to take it out of its group"), "no strip without a drag");
    // Every item is grouped: released away from the groups, C leaves its group.
    panel.drag_to("C", BELOW, Modifiers::NONE);
    panel.frame();
    assert_eq!(group_names(&mut panel.app()), [("Warm".into(), vec!["A".to_string(), "B".into()])]);
}

fn art_onto_a_graphics_top_half_is_added_before_it_ungrouped() {
    let mut panel = logos();
    let drag = art_drag(&mut panel.app(), 30.0);
    let at = top(&panel, "Badge");
    drop_at(&mut panel, drag, at);
    let names = graphics(&mut panel.app());
    assert_eq!(names.get(1..), Some(&["Badge".to_string(), "Seal".into()][..]));
    assert_eq!(group_names(&mut panel.app())[0].1.len(), 1, "only Seal is in Logos");
}

fn art_onto_a_grouped_graphics_bottom_half_is_added_after_it_in_its_group() {
    let mut panel = logos();
    let drag = art_drag(&mut panel.app(), 40.0);
    let at = bottom(&panel, "Seal");
    drop_at(&mut panel, drag, at);
    let names = graphics(&mut panel.app());
    assert_eq!(names.get(..2), Some(&["Badge".to_string(), "Seal".into()][..]));
    assert_eq!(names.len(), 3);
    assert_eq!(group_names(&mut panel.app())[0].1.len(), 2, "the new graphic is in Logos");
}

fn a_colour_onto_a_group_header_is_added_to_that_group() {
    let mut panel = logos();
    let at = panel.rect("Logos").center();
    drop_at(&mut panel, PanelDrag::paint(Paint::solid(vectorcraft_color::Color::from_hex("#0044aa").unwrap())), at);
    let got = panel.app().run("library.get", json!({})).unwrap();
    let color = got["colors"][0]["name"].as_str().unwrap().to_string();
    assert!(group_names(&mut panel.app())[0].1.contains(&color));
}

fn art_below_the_items_is_added_ungrouped_at_the_end() {
    let mut panel = logos();
    let drag = art_drag(&mut panel.app(), 50.0);
    drop_at(&mut panel, drag, BELOW);
    let got = panel.app().run("library.get", json!({})).unwrap();
    let last = got["graphics"].as_array().unwrap().last().unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(graphics(&mut panel.app()).len(), 3);
    assert!(!group_names(&mut panel.app())[0].1.contains(&last));
}

fn an_empty_library_takes_art_anywhere() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let mut panel = Harness::new(app, with_source);
    panel.frame();
    let drag = art_drag(&mut panel.app(), 0.0);
    let at = panel.rect("This library is empty").center();
    drop_at(&mut panel, drag, at);
    assert_eq!(graphics(&mut panel.app()).len(), 1);
}

#[test]
fn a_library_drop_does_not_collect_unrelated_artwork_after_a_document_switch() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let first = art_drag(&mut app, 10.0);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let second = art_drag(&mut app, 50.0);
    assert!(matches!((&first, &second), (PanelDrag::Art { ids: a, .. }, PanelDrag::Art { ids: b, .. }) if a == b));
    assert!(app.session.set_active(0));

    let mut panel = Harness::new(app, with_source);
    let from = panel.rect(SOURCE).center();
    let to = panel.rect("This library is empty").center();
    CARRIED.with(|carried| *carried.borrow_mut() = Some(first.clone()));
    panel.drag_hold_role(SOURCE, craft::ui::contract::Role::LIST_ITEM, to - from);
    assert!(craft::ui::runtime::drag::mark(panel.ctx()).is_some());
    assert!(panel.app().session.set_active(1));
    panel.frame();
    let drag = craft::ui::runtime::drag::active::<PanelDrag>(panel.ctx());
    assert_eq!(drag.as_deref(), Some(&first));
    assert!(craft::ui::runtime::drag::mark(panel.ctx()).is_none());
    panel.release();
    assert!(graphics(&mut panel.app()).is_empty(), "the library never collects the target document's same-ID artwork");

    drop_at(&mut panel, second, to);
    assert_eq!(graphics(&mut panel.app()).len(), 1, "artwork from the current document can still be added");
}

#[test]
fn a_library_drop_of_a_swatch_row_held_across_file_revert_adds_nothing() {
    use crate::panel_drag::SwatchRows;

    let mut app = app();
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let name = "Dusk";
    let gradient = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    app.run("swatch.new", json!({"name": name, "gradient": gradient})).unwrap();
    let folder = vectorcraft_testkit::TempDir::new("library-swatch-drop-revert");
    let path = folder.join("drawing.vectorcraft");
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    let gradient = json!({"stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]});
    app.run("swatch.edit", json!({"name": name, "paint": {"gradient": gradient}})).unwrap();
    let state = app.session.active().unwrap();
    let held = PanelDrag::Paint {
        paint: state.doc.swatch(name).unwrap().paint.clone(),
        params: json!({"swatch": name}),
        rows: Some(SwatchRows {
            document: state.uid,
            reverts: state.reverts,
            grabbed: name.into(),
            names: vec![name.into()],
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        }),
        library: None,
        source: None,
    };
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let state = app.session.active().unwrap();
    let membership = Membership::of("Brand", app.session.libraries.get("Brand").unwrap(), Some((state.uid, state.reverts)), None);
    assert!(membership.landing(&held, None).is_none(), "hover refuses the stale swatch row");
    let mut panel = Harness::new(app, with_source);
    panel.frame();
    let at = panel.rect("This library is empty").center();
    drop_at(&mut panel, held, at);
    assert!(panel.app().session.libraries.get("Brand").unwrap().gradients.is_empty(), "release adds no gradient");
}

#[test]
fn gradients_and_patterns_come_from_swatches_and_paint_the_selection() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let sunset = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    app.run("swatch.new", json!({"name": "Dusk", "gradient": sunset})).unwrap();
    let dot = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [dot]})).unwrap();
    app.run("object.pattern.make", json!({"name": "Checks", "width": 16, "height": 16})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, with_source);
    panel.frame();
    for name in ["Dusk", "Checks"] {
        let paint = panel.app().session.active().unwrap().doc.swatch(name).unwrap().paint.clone();
        drop_at(&mut panel, PanelDrag::Paint { paint, params: json!({"swatch": name}), rows: None, library: None, source: None }, BELOW);
    }
    {
        let app = panel.app();
        let lib = app.session.libraries.get("Brand").unwrap();
        assert_eq!((lib.gradients.len(), lib.patterns.len()), (1, 1));
    }
    for s in ["Gradients", "Dusk", "Patterns", "Checks"] {
        assert!(panel.shows(s), "{s} shows");
    }
    let id = panel.app().run("shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    let fill = |panel: &Harness| panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill_paint();
    panel.click("Dusk");
    assert!(matches!(fill(&panel), Paint::Gradient(_)), "{:?}", fill(&panel));
    panel.click("Checks");
    assert!(matches!(fill(&panel), Paint::Pattern { ref pattern, .. } if pattern == "Checks"), "{:?}", fill(&panel));
}

fn the_list_view_shows_hex_values_and_takes_drops_by_row() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    for (name, color) in [("Ocean Blue", "#0044aa"), ("Sun Yellow", "#ffcc00")] {
        app.run("library.add", json!({"kind": "fillColor", "color": color, "name": name})).unwrap();
    }
    let mut panel = Harness::new(app, show);
    panel.frame();
    // A list row's text after its name is read with the row, as its description.
    let beside = |panel: &Harness, name: &str, hex: &str| panel.description(name).is_some_and(|d| d.contains(hex));
    assert!(!panel.shows("#0044aa"), "chips by default");
    panel.app().ui.libraries_list_view = true;
    panel.frame();
    assert!(beside(&panel, "Ocean Blue", "#0044aa") && beside(&panel, "Sun Yellow", "#ffcc00"), "a colour's hex value beside its name");
    // Sun Yellow onto Ocean Blue's top half: first.
    let to = top(&panel, "Ocean Blue");
    panel.drag_to("Sun Yellow", to, Modifiers::NONE);
    panel.frame();
    let got = panel.app().run("library.get", json!({})).unwrap();
    let names: Vec<&str> = got["colors"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Sun Yellow", "Ocean Blue"]);
    panel.app().ui.libraries_list_view = false;
    panel.frame();
    assert!(!panel.shows("#0044aa"), "back to chips");
}

#[test]
fn cmyk_library_items_show_ink_values_and_apply_the_stored_color() {
    let mut app = app();
    app.run("file.new", json!({"colorMode": "cmyk"})).unwrap();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    // Original synthetic swatch values from the stock replay. An unnamed drop is keyed by its values.
    let paint = json!({"c": 18, "m": 72, "y": 27, "k": 11});
    let added = app.run("library.add", json!({"kind": "fillColor", "color": paint})).unwrap();
    let key = added["name"].as_str().unwrap();
    app.run("library.add", json!({"kind": "fillColor", "name": "Print Pink", "color": {"c": 24, "m": 64, "y": 20, "k": 9}})).unwrap();
    app.run("library.add", json!({"kind": "fillColor", "name": "Ocean Blue", "color": "#0044aa"})).unwrap();
    let id = art(&mut app, 10.0, None)[0];
    let fill = |panel: &Harness| panel.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint().color();
    let mut panel = Harness::new(app, show);
    panel.frame();

    let ink_values = "C 18% M 72% Y 27% K 11%";
    let tip = format!("{key}, {ink_values}");
    assert!(panel.shows(&tip), "the tile's accessible name includes the stored ink values");
    assert!(panel.painted(&tip).is_empty(), "the tooltip is absent before hovering");
    panel.hover(&tip);
    panel.advance(2.0);
    panel.frame();
    panel.frame();
    assert!(!panel.painted(&tip).is_empty(), "the actual tooltip shows the CMYK components");
    assert!(panel.shows("Print Pink, C 24% M 64% Y 20% K 9%"));
    assert!(panel.shows("Ocean Blue"), "RGB tile keeps its name");

    let cmyk = Color::cmyk(0.18, 0.72, 0.27, 0.11);
    assert_ne!(fill(&panel), Some(cmyk));
    panel.frame_with(vec![egui::Event::PointerGone]);
    panel.frame();
    panel.click(&tip);
    assert_eq!(fill(&panel), Some(cmyk), "the tile still applies the exact stored CMYK color");
    let library = panel.app().run("library.get", json!({})).unwrap();
    assert_eq!(library["colors"][0]["name"], key, "the displayed values do not replace the item key");

    panel.app().ui.libraries_list_view = true;
    panel.frame();
    assert!(!panel.painted(ink_values).is_empty(), "list paints the original ink values");
    assert!(panel.description(key).is_some_and(|text| text.contains(ink_values)), "the list reads the ink values with the name");
    assert!(panel.description("Print Pink").is_some_and(|text| text.contains("C 24% M 64% Y 20% K 9%")));
    assert!(panel.description("Ocean Blue").is_some_and(|text| text.contains("#0044aa")));
}

/// Dragging in the panel and dropping on it: items move before or after another of their kind
/// and into or out of groups, groups move by their headers, art and swatches are added where they
/// are dropped, and a click on a gradient or pattern paints the selection.
#[test]
fn gestures_on_the_panel_run_library_commands() {
    let rows: [(&str, fn()); 12] = [
        ("an item onto another's top half lands before it", item_onto_an_items_top_half_lands_before_it),
        ("an item onto a grouped item's bottom half lands after it, in its group", item_onto_a_grouped_items_bottom_half_lands_after_it_in_its_group),
        ("an item onto a group header goes into that group", item_onto_a_group_header_goes_into_that_group),
        ("a group header onto a group's top half moves the group", group_header_onto_a_groups_top_half_moves_the_group),
        ("an item dragged away from the groups leaves its group", item_dragged_out_of_every_group_leaves_its_group),
        ("art onto a graphic's top half is added before it", art_onto_a_graphics_top_half_is_added_before_it_ungrouped),
        (
            "art onto a grouped graphic's bottom half is added after it, in its group",
            art_onto_a_grouped_graphics_bottom_half_is_added_after_it_in_its_group,
        ),
        ("a colour onto a group header is added to that group", a_colour_onto_a_group_header_is_added_to_that_group),
        ("art below the items is added ungrouped", art_below_the_items_is_added_ungrouped_at_the_end),
        ("an empty library takes art anywhere", an_empty_library_takes_art_anywhere),
        ("gradients and patterns come from swatches and paint the selection", gradients_and_patterns_come_from_swatches_and_paint_the_selection),
        ("the list view shows hex values and takes drops by row", the_list_view_shows_hex_values_and_takes_drops_by_row),
    ];
    for (name, row) in rows {
        eprintln!("row: {name}");
        CARRIED.with(|carried| *carried.borrow_mut() = None);
        row();
    }
}

/// A spot swatch dropped on the list (as the Swatches panel drags it, with its name) is added as
/// a spot colour of that ink, at its tint (#5812).
#[test]
fn a_spot_swatch_dropped_on_the_list_stays_spot() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    app.run("swatch.new", json!({"name": "Kiss-cut", "color": "#ff00ff", "spot": true})).unwrap();
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, with_source);
    panel.frame();
    for tint in [1.0, 0.5] {
        let paint = panel.app().session.active().unwrap().doc.tint_paint("Kiss-cut", tint).unwrap();
        let drag = PanelDrag::Paint { params: crate::panels::paint_params(&paint), paint, rows: None, library: None, source: None };
        drop_at(&mut panel, drag, BELOW);
    }
    let app = panel.app();
    let lib = app.session.libraries.get("Brand").unwrap();
    let inks: Vec<_> = lib.colors.iter().map(|c| (c.spot.as_deref(), c.tint)).collect();
    assert_eq!(inks, [(Some("Kiss-cut"), 1.0), (Some("Kiss-cut"), 0.5)]);
}

/// A CMYK process swatch dropped on the panel keeps its name, and its chip's tooltip and its list
/// row show that name with its CMYK values, with no RGB hex (#11410).
#[test]
fn a_cmyk_swatch_dropped_on_the_panel_keeps_its_name() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    app.run("swatch.new", json!({"name": "Brand Teal", "color": {"c": 80, "m": 0, "y": 40, "k": 10}, "keepModel": true})).unwrap();
    let mut panel = Harness::new(app, with_source);
    panel.frame();
    // As the Swatches panel drags a swatch: its paint, with its name.
    let paint = panel.app().session.active().unwrap().doc.swatch("Brand Teal").unwrap().paint.clone();
    let drag = PanelDrag::Paint { paint, params: json!({"swatch": "Brand Teal"}), rows: None, library: None, source: None };
    drop_at(&mut panel, drag, BELOW);
    let names: Vec<String> = panel.app().session.libraries.get("Brand").unwrap().colors.iter().map(|c| c.name.clone()).collect();
    assert_eq!(names, ["Brand Teal"], "the swatch's name comes along");
    let values = "C 80% M 0% Y 40% K 10%";
    let tip = format!("Brand Teal, {values}");
    panel.hover(&tip);
    panel.advance(2.0);
    panel.frame();
    panel.frame();
    assert!(!panel.painted(&tip).is_empty(), "the chip's tooltip names the swatch with its values");
    panel.app().ui.libraries_list_view = true;
    panel.frame();
    let beside = panel.description("Brand Teal").unwrap_or_default();
    assert!(beside.contains(values) && !beside.contains('#'), "the row's values: {beside}");
    // Gray and Lab colors show their own values too, not a hex.
    panel.app().run("library.add", json!({"kind": "fillColor", "name": "Mid Gray", "color": {"gray": 40}})).unwrap();
    panel.app().run("library.add", json!({"kind": "fillColor", "name": "Plum", "color": {"l": 52, "a": 70, "b": -30}})).unwrap();
    panel.frame();
    let gray = panel.description("Mid Gray").unwrap_or_default();
    assert!(gray.contains("K 40%") && !gray.contains('#'), "the gray row's value: {gray}");
    let lab = panel.description("Plum").unwrap_or_default();
    assert!(lab.contains("L 52 a 70 b -30") && !lab.contains('#'), "the Lab row's values: {lab}");
}

/// An unnamed color's row shows the values its name was made from: a channel ending in .5 rounds
/// away from zero in both, and a channel just below zero reads 0 in both, never -0.
#[test]
fn an_unnamed_colors_row_rounds_its_values_as_its_name_does() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let mut add = |color: Value| app.run("library.add", json!({"kind": "fillColor", "color": color})).unwrap()["name"].as_str().unwrap().to_string();
    let lab = add(json!({"l": 52.5, "a": -30.5, "b": -0.4}));
    let cmyk = add(json!({"c": 12.5, "m": 0, "y": 0, "k": 0}));
    let gray = add(json!({"gray": 12.5}));
    assert_eq!([lab.as_str(), cmyk.as_str(), gray.as_str()], ["L=53 a=-31 b=0", "C=13 M=0 Y=0 K=0", "Gray K=13"]);
    let mut panel = Harness::new(app, with_source);
    panel.app().ui.libraries_list_view = true;
    panel.frame();
    for (name, values) in [(lab, "L 53 a -31 b 0"), (cmyk, "C 13% M 0% Y 0% K 0%"), (gray, "K 13%")] {
        let beside = panel.description(&name).unwrap_or_default();
        assert!(beside.contains(values), "{name}'s row: {beside}");
    }
}

/// The open dialog opened last, and the value of its field `name`.
fn last_dialog(app: &VectorcraftApp) -> (craft::ui::dialog::DialogId, Value) {
    let open = open_dialogs(app);
    let last = open.last().expect("a dialog is open");
    (last.id, last.fields.as_ref().and_then(|f| f.get("name")).cloned().unwrap_or_default())
}

/// Enter a name through the real text field, then let the held OK run its library command.
fn type_library_name(panel: &mut Harness, name: &str) {
    panel.click("Name");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text(name);
    panel.click("OK");
    panel.frame();
    panel.frame();
}

/// Every library naming action uses the same hosted form. Keyboard edits must reach its held
/// answer, just as automation's explicit field updates do.
#[test]
fn typed_library_group_and_item_names_reach_the_library_commands() {
    let mut panel = Harness::new(app(), crate::tests::picks::dialogs);
    panel.app().run(CREATE, json!({})).unwrap();
    type_library_name(&mut panel, "Brand");
    let lib = panel.app().session.libraries.current().unwrap().to_string();
    assert_eq!(panel.app().session.libraries.get(&lib).unwrap().name, "Brand");
    assert!(open_dialogs(&panel.app()).is_empty());

    panel.app().run(RENAME, json!({})).unwrap();
    type_library_name(&mut panel, "House");
    assert_eq!(panel.app().session.libraries.get(&lib).unwrap().name, "House");
    panel.app().run("library.add", json!({"kind": "fillColor", "color": "#0044aa", "name": "Blue"})).unwrap();
    ask_group_name(&mut panel.app(), &lib, None, json!([{"kind": "fillColor", "item": "Blue"}]));
    type_library_name(&mut panel, "Cool");
    assert_eq!(group_names(&mut panel.app()), [("Cool".to_string(), vec!["Blue".to_string()])]);
    ask_group_name(&mut panel.app(), &lib, Some("Cool"), Value::Null);
    type_library_name(&mut panel, "Cold");
    assert_eq!(group_names(&mut panel.app()), [("Cold".to_string(), vec!["Blue".to_string()])]);
    ask_item_name(&mut panel.app(), &lib, ItemKind::Color, "Blue");
    type_library_name(&mut panel, "Ocean");
    assert_eq!(group_names(&mut panel.app()), [("Cold".to_string(), vec!["Ocean".to_string()])]);
    assert!(open_dialogs(&panel.app()).is_empty());

    panel.app().run(RENAME, json!({})).unwrap();
    type_library_name(&mut panel, " ");
    assert!(last_dialog(&panel.app()).1.as_str().unwrap().trim().is_empty(), "the refused edit stays in the dialog");
    assert_eq!(panel.app().session.libraries.get(&lib).unwrap().name, "House");
    panel.click("Cancel");
    panel.frame();

    panel.app().run(RENAME, json!({})).unwrap();
    panel.click("Name");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("Discarded");
    panel.click("Cancel");
    panel.frame();
    assert_eq!(panel.app().session.libraries.get(&lib).unwrap().name, "House");
    assert!(open_dialogs(&panel.app()).is_empty());
}

fn group_dialogs_run_with_their_library_and_group() {
    let mut app = app();
    let lib = app.run("library.create", json!({"name": "Brand"})).unwrap()["id"].as_str().unwrap().to_string();
    app.run("library.add", json!({"kind": "fillColor", "color": "#0044aa", "name": "Blue"})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    ask_group_name(&mut panel.app(), &lib, None, json!([{"kind": "fillColor", "item": "Blue"}]));
    let (id, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Group"));
    answer_dialog(&mut panel.app(), id, &[("name", json!("Cool"))], true);
    ask_group_name(&mut panel.app(), &lib, Some("Cool"), Value::Null);
    let (id, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Cool"));
    answer_dialog(&mut panel.app(), id, &[("name", json!("Cold"))], true);
    let got = panel.app().run("library.get", json!({})).unwrap();
    assert_eq!(got["groups"], json!([{"name": "Cold", "items": [{"kind": "color", "item": "Blue"}]}]));
}

fn a_character_styles_menu_applies_adds_renames_and_deletes() {
    let mut app = app();
    let data = json!({"name": "Type", "charStyles": [{"name": "Headline", "attrs": {"size": 31.0}}], "paraStyles": [{"name": "Body", "attrs": {}}]});
    let lib = app.run("library.import", json!({"data": data.to_string()})).unwrap()["id"].as_str().unwrap().to_string();
    let mut panel = Harness::new(app, show);
    panel.frame();
    // No type selected: Apply is there but disabled.
    panel.secondary_click("Headline");
    assert!(panel.shows("Apply Character Style") && !panel.enabled("Apply Character Style"));
    panel.click("Apply Character Style");
    assert!(panel.app().session.active().unwrap().doc.char_styles.is_empty(), "disabled without type");
    panel.key(Key::Escape, Modifiers::NONE);
    // With type selected: a right-click applies nothing; Add adds the style, unapplied, in one step.
    let t = panel.app().run("text.create", json!({"x": 10, "y": 80, "text": "Type", "size": 9})).unwrap()["id"].as_u64().unwrap();
    panel.app().run("select.set", json!({"ids": [t]})).unwrap();
    panel.frame();
    let style_of = |panel: &Harness| match &panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(t)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(text) => (text.runs[0].style.size, text.runs[0].style.style_name.clone()),
        _ => panic!("not text"),
    };
    panel.secondary_click("Headline");
    assert_eq!(style_of(&panel), (9.0, None), "a right-click applies nothing");
    let undo = panel.app().session.active().unwrap().history.undo.len();
    panel.click("Add to Character Styles");
    {
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.char_styles.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Headline"]);
    }
    assert_eq!(style_of(&panel), (9.0, None), "added, not applied");
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
    // Apply applies it.
    panel.secondary_click("Headline");
    panel.click("Apply Character Style");
    assert_eq!(style_of(&panel), (31.0, Some("Headline".into())));
    // Rename…: Cancel keeps the name, OK renames.
    for (ok, want) in [(false, "Headline"), (true, "Title")] {
        panel.secondary_click("Headline");
        panel.click("Rename…");
        let (id, name) = last_dialog(&panel.app());
        assert_eq!(name, json!("Headline"), "the dialog opens with the style's name");
        if ok {
            answer_dialog(&mut panel.app(), id, &[("name", json!("Title"))], true);
        } else {
            let ctx = panel.ctx().clone();
            let dialogs = panel.app().dialogs().expect("a window");
            dialogs.with(|host| host.cancel_by_id(&ctx, id));
            crate::dialogs::host::pump(&mut panel.app(), &ctx);
        }
        panel.frame();
        assert_eq!(style_order(&mut panel.app()), [want]);
    }
    // A paragraph style's menu has no Apply or Add.
    panel.secondary_click("Body");
    assert!(panel.shows("Move to Group") && panel.shows("Delete"));
    assert!(!panel.shows("Apply Character Style") && !panel.shows("Add to Character Styles"));
    panel.key(Key::Escape, Modifiers::NONE);
    // Delete removes the character style from the library only.
    panel.secondary_click("Title");
    panel.click("Delete");
    assert!(panel.app().session.libraries.get(&lib).unwrap().char_styles.is_empty());
    assert_eq!(panel.app().session.active().unwrap().doc.char_styles.len(), 1, "the document's style stays");
}

/// A color theme shows under Color Themes in both views. Its menu and a double click add it to the
/// document's swatches as a color group, a click does not, and without a document the menu's row is
/// disabled. Rename… and Delete act on the library's theme.
#[test]
fn a_color_theme_is_added_to_the_swatches() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    app.run("swatch.newGroup", json!({"name": "Duo", "colors": ["#112233", "#445566"]})).unwrap();
    app.run("library.add", json!({"kind": "colorTheme", "colorGroup": "Duo"})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    let added = |panel: &Harness| {
        let app = panel.app();
        let groups = &app.session.active().unwrap().doc.swatch_groups;
        groups.iter().filter(|g| g.name.starts_with("Duo")).map(|g| (g.name.clone(), g.swatches.len())).collect::<Vec<_>>()
    };
    // A tile is named with its colors.
    let tile = "Duo, R=17 G=34 B=51, R=68 G=85 B=102";
    assert!(panel.shows("Color Themes") && panel.shows(tile));
    panel.click(tile);
    assert!(added(&panel).is_empty(), "a click adds nothing");
    // Away from the click's time, so the next click does not count as its second.
    panel.advance(2.0);
    panel.secondary_click(tile);
    let undo = panel.app().session.active().unwrap().history.undo.len();
    panel.click("Add to Swatches");
    assert_eq!(added(&panel), [("Duo".to_string(), 2)]);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
    for list in [false, true] {
        panel.app().ui.libraries_list_view = list;
        panel.advance(2.0);
        panel.frame();
        let before = added(&panel).len();
        if list {
            panel.click_part("Duo", ThumbTarget::First.part(), Modifiers::NONE);
            assert_eq!(added(&panel).len(), before, "a click on the row's picture adds nothing");
            panel.advance(2.0);
        }
        panel.double_click(if list { "Duo" } else { tile });
        assert_eq!(added(&panel).len(), before + 1, "a double click adds it, list view {list}");
    }
    panel.advance(2.0);
    panel.secondary_click("Duo");
    panel.click("Rename…");
    let (id, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Duo"));
    answer_dialog(&mut panel.app(), id, &[("name", json!("Pair"))], true);
    for _ in 0..2 {
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
    }
    assert!(panel.app().session.active().is_none());
    panel.frame();
    panel.secondary_click("Pair");
    assert!(panel.shows("Add to Swatches") && !panel.enabled("Add to Swatches"), "no document to add to");
    panel.click("Delete");
    assert!(panel.app().session.libraries.all()[0].1.color_themes.is_empty());
}

/// Type "Sale" at 31 pt, added to the document → its id.
fn sale(app: &mut VectorcraftApp) -> NodeId {
    NodeId(app.run("text.create", json!({"x": 10, "y": 80, "text": "Sale", "size": 31})).unwrap()["id"].as_u64().unwrap())
}

/// The characters and the first character's size of each type object in the document.
fn type_objects(panel: &Harness) -> Vec<(String, f64)> {
    let app = panel.app();
    let mut found = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found.push((t.plain_text(), t.runs[0].style.size));
        }
    });
    found
}

/// Add Content adds the selected type as text, shown under Text in both views. Its menu places a
/// copy, or the text without its styles, or puts it into the type the Type tool edits, a row that is
/// disabled otherwise. A click places nothing. Rename… and Delete act on the library's item.
#[test]
fn a_text_item_is_added_and_placed_from_the_panel() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = sale(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel.click("Add Content");
    panel.click_menu_item("Text");
    assert!(panel.shows("Text") && panel.shows("Sale"));
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    panel.frame();

    let styled = ("Sale".to_string(), 31.0);
    let plain = ("Sale".to_string(), vectorcraft_doc::CharStyle::default().size);
    assert_ne!(styled, plain);
    panel.click("Sale");
    assert!(type_objects(&panel).is_empty(), "a click places nothing");
    panel.advance(2.0);
    panel.secondary_click("Sale");
    assert!(!panel.menu_item_enabled("Place Inline"), "no type is being edited");
    panel.click_menu_item("Place Copy");
    assert_eq!(type_objects(&panel), std::slice::from_ref(&styled));
    panel.advance(2.0);
    panel.secondary_click("Sale");
    panel.click_menu_item("Place Without Styles");
    assert_eq!(type_objects(&panel), [styled, plain]);

    let into = panel.app().run("text.create", json!({"x": 10, "y": 50, "text": "Big "})).unwrap()["id"].as_u64().unwrap();
    {
        let mut app = panel.app();
        app.run("select.set", json!({"ids": [into]})).unwrap();
        app.session.select_tool("type", vectorcraft_engine::ViewInfo::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": into, "anchor": 4, "caret": 4}));
    }
    panel.advance(2.0);
    panel.frame();
    panel.secondary_click("Sale");
    assert!(panel.menu_item_enabled("Place Inline"));
    panel.click_menu_item("Place Inline");
    assert!(type_objects(&panel).iter().any(|(text, _)| text == "Big Sale"), "{:?}", type_objects(&panel));

    panel.advance(2.0);
    panel.secondary_click("Sale");
    panel.click_menu_item("Rename…");
    let (dialog, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Sale"));
    answer_dialog(&mut panel.app(), dialog, &[("name", json!("Offer"))], true);
    panel.frame();
    panel.secondary_click("Offer");
    panel.click_menu_item("Delete");
    assert!(panel.app().session.libraries.all()[0].1.texts.is_empty());
}

/// Text in the Add Content menu says in the status bar that the item lacks its object's URL.
#[test]
fn adding_type_with_a_url_from_the_panel_says_what_the_item_lacks() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = sale(&mut app);
    app.run("attributes.set", json!({"ids": [id.0], "url": "https://example.com/"})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel.click("Add Content");
    panel.click_menu_item("Text");
    assert_eq!(panel.app().session.libraries.all()[0].1.texts.len(), 1);
    let said = "The text item does not keep its object's attributes (such as a URL or note). Add it as a graphic to keep its look and settings.";
    assert_eq!(panel.app().ui.status, said);
}

/// The panel with library `Brand` holding text item `Sale`, over a new document without type.
fn with_sale() -> Harness {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = sale(&mut app);
    app.run("library.add", json!({"kind": "text", "ids": [id.0]})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel
}

/// A double click opens a text item as a document of its own in both views, placing nothing. File ›
/// Save there puts the text back into the library without asking for a file.
#[test]
fn a_double_click_edits_a_text_item_and_save_puts_it_back() {
    for list in [false, true] {
        let mut panel = with_sale();
        panel.app().ui.libraries_list_view = list;
        panel.frame();
        let open = panel.app().session.documents().len();
        panel.double_click("Sale");
        assert_eq!(panel.app().session.documents().len(), open + 1, "list view {list}");
        assert_eq!(front(&panel), ("Sale".to_string(), 1), "the item's own document is in front");
        assert_eq!(type_objects(&panel), [("Sale".to_string(), 31.0)]);

        let id = panel.app().session.active().unwrap().doc.layers[0].children().unwrap()[0].id.0;
        panel.app().run("text.setText", json!({"id": id, "text": "Offer"})).unwrap();
        let picker = scripted(&mut panel.app());
        let r = panel.app().run("file.save", json!({})).unwrap();
        assert_eq!(r["kind"], "text", "{r}");
        assert!(picker.requests().is_empty(), "no save panel");
        assert_eq!(panel.app().ui.status, "Saved Sale to its library");
        assert!(!panel.app().session.active().unwrap().is_dirty());

        // The item placed again has the new text.
        panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
        panel.advance(2.0);
        panel.frame();
        panel.secondary_click("Sale");
        panel.click_menu_item("Place Copy");
        assert_eq!(type_objects(&panel), [("Offer".to_string(), 31.0)]);
    }
}

/// Edit in a text item's menu opens the item once: a second Edit brings its document to the front.
/// It needs no open document.
#[test]
fn a_text_items_menu_edits_it() {
    let mut panel = with_sale();
    let open = panel.app().session.documents().len();
    for _ in 0..2 {
        panel.advance(2.0);
        panel.secondary_click("Sale");
        panel.click_menu_item("Edit");
        assert_eq!(panel.app().session.documents().len(), open + 1);
        assert_eq!(front(&panel), ("Sale".to_string(), 1));
        panel.app().session.set_active(0);
        panel.frame();
    }

    while panel.app().session.active().is_some() {
        panel.app().session.execute("file.close", &json!({})).unwrap();
    }
    panel.advance(2.0);
    panel.frame();
    panel.secondary_click("Sale");
    assert!(!panel.menu_item_enabled("Place Copy") && panel.menu_item_enabled("Edit"));
    panel.click_menu_item("Edit");
    assert_eq!(panel.app().session.documents().len(), 1);
    assert_eq!(front(&panel), ("Sale".to_string(), 1));
}

/// One type object dragged off the canvas is added as text, and with Ctrl or Command held at the
/// drop as a graphic; with other art it is part of a graphic. What is selected at the drop does not
/// matter.
#[test]
fn dragged_type_is_added_as_text_or_with_the_command_key_as_a_graphic() {
    for (with_art, mods, want) in [(false, Modifiers::NONE, (1, 0)), (false, Modifiers::COMMAND, (0, 1)), (true, Modifiers::NONE, (0, 1))] {
        let mut app = app();
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        let mut ids = if with_art { art(&mut app, 30.0, None) } else { vec![] };
        ids.push(sale(&mut app));
        app.run("select.none", json!({})).unwrap();
        let state = app.session.active().unwrap();
        let drag = PanelDrag::Art { document: state.uid, reverts: state.reverts, ids };
        let mut panel = Harness::new(app, with_source);
        CARRIED.with(|carried| *carried.borrow_mut() = Some(drag));
        panel.frame();
        let at = panel.rect("This library is empty").center();
        panel.drag_to(SOURCE, at, mods);
        panel.frame();
        let lib = panel.app().session.libraries.get("Brand").unwrap().clone();
        assert_eq!((lib.texts.len(), lib.graphics.len()), want, "with art {with_art}, {mods:?}");
    }
}

/// Rename… in the menu of a graphic, a gradient, a pattern and a paragraph style opens the name
/// dialog with the item's name (a graphic's name, not its id), and OK renames that item alone.
#[test]
fn a_graphic_gradient_pattern_and_paragraph_style_rename_from_their_menu() {
    let mut app = app();
    let data = json!({
        "name": "Brand",
        "graphics": [{"id": "graphic-7", "name": "Logo", "width": 10.0, "height": 10.0, "data": ""}],
        "patterns": [{"name": "Checks", "pattern": "Checks", "data": ""}],
        "paraStyles": [{"name": "Body", "attrs": {}}],
    });
    app.run("library.import", json!({"data": data.to_string()})).unwrap();
    let glow = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    app.run("swatch.new", json!({"name": "Glow", "gradient": glow})).unwrap();
    app.run("library.add", json!({"kind": "fillGradient", "swatch": "Glow"})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    let mut names = ["Glow", "Checks", "Body", "Logo"];
    for (i, new) in ["Dusk", "Tiles", "Text", "Mark"].into_iter().enumerate() {
        let old = std::mem::replace(&mut names[i], new);
        panel.secondary_click(old);
        panel.click("Rename…");
        let (id, name) = last_dialog(&panel.app());
        assert_eq!(name, json!(old), "the dialog opens with the item's name");
        answer_dialog(&mut panel.app(), id, &[("name", json!(new))], true);
        panel.frame();
        let app = panel.app();
        let lib = app.session.libraries.get("Brand").unwrap();
        assert_eq!(lib.items().map(|(.., name)| name).collect::<Vec<_>>(), names);
    }
    assert_eq!(panel.app().session.libraries.get("Brand").unwrap().graphics[0].id, "graphic-7");
}

fn the_panel_menu_creates_a_library_and_acts_on_the_current_one() {
    let mut panel = Harness::new(app(), show);
    panel.frame();
    let enabled = |panel: &Harness, id: &str| {
        let mut states = CommandStates::new();
        menu_states(&panel.app(), &mut states);
        states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled)
    };
    assert!(enabled(&panel, CREATE) && !enabled(&panel, DELETE) && !enabled(&panel, EXPORT), "nothing to act on without a library");
    panel.app().run(CREATE, json!({})).unwrap();
    let (id, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("My Library"));
    answer_dialog(&mut panel.app(), id, &[("name", json!("Brand"))], true);
    panel.frame();
    assert_eq!(panel.app().session.libraries.all().iter().map(|(_, l)| l.name.as_str()).collect::<Vec<_>>(), ["Brand"]);
    assert!(enabled(&panel, DELETE) && enabled(&panel, EXPORT));
    panel.app().run(RENAME, json!({})).unwrap();
    let (id, name) = last_dialog(&panel.app());
    assert_eq!(name, json!("Brand"), "Rename Library… opens with the library's name");
    answer_dialog(&mut panel.app(), id, &[("name", json!("House"))], true);
    assert_eq!(panel.app().session.libraries.all().iter().map(|(_, l)| l.name.as_str()).collect::<Vec<_>>(), ["House"]);
}

/// The panel menu's rows and the name dialogs: each dialog opens with its name, and OK runs its
/// command with its library, group or item.
#[test]
fn menu_rows_and_dialogs_run_library_commands() {
    let rows: [(&str, fn()); 3] = [
        ("New Group… and Rename Group… run with their library and group", group_dialogs_run_with_their_library_and_group),
        ("a character style's menu applies, adds, renames and deletes", a_character_styles_menu_applies_adds_renames_and_deletes),
        ("the panel menu creates a library and acts on the current one", the_panel_menu_creates_a_library_and_acts_on_the_current_one),
    ];
    for (name, row) in rows {
        eprintln!("row: {name}");
        row();
    }
}

#[test]
fn a_highlighted_library_becomes_current_only_once_it_is_chosen() {
    use craft::ui::contract::Role;

    let mut app = app();
    for name in ["Brand", "House"] {
        app.run("library.create", json!({"name": name})).unwrap();
    }
    let ids: Vec<String> = app.session.libraries.all().iter().map(|(id, _)| id.clone()).collect();
    app.run("library.setCurrent", json!({"library": ids[0]})).unwrap();
    let mut panel = Harness::new(app, show);
    let current = |panel: &Harness| panel.app().session.libraries.current().map(|id| id.to_string());
    assert_eq!(current(&panel).as_deref(), Some(ids[0].as_str()));
    panel.click_role("Library", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.frame();
    assert_eq!(current(&panel).as_deref(), Some(ids[0].as_str()), "a highlighted library does not become current");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert_eq!(current(&panel).as_deref(), Some(ids[0].as_str()), "Escape leaves the current library as it was");
    panel.click_role("Library", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_eq!(current(&panel).as_deref(), Some(ids[1].as_str()), "Enter makes the chosen library current");
}

/// Export Library… writes the library's file under its name and Import Library… adds it back as a
/// new library.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn libraries_are_exported_and_imported_from_the_panel_menu() {
    let dir = vectorcraft_testkit::temp_dir("libraries-panel");
    let path = dir.join("Brand.vclibrary").to_string_lossy().to_string();
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    app.run("library.add", json!({"kind": "fillColor", "color": "#0044aa", "name": "Blue"})).unwrap();
    let ctx = crate::testing::ui_context();
    let picker = scripted(&mut app);
    app.run(EXPORT, json!({})).unwrap();
    let asked: Vec<_> = picker.requests().into_iter().map(|r| r.file_name).collect();
    assert_eq!(asked, [Some("Brand.vclibrary".to_string())], "the library's name suggested");
    picker.answer_saved(&path, None);
    poll(&mut app, &ctx);
    assert_eq!(picker.written(), std::slice::from_ref(&path));
    // The file on disk, as the export left it, for Import Library… to read.
    let lib = app.session.libraries.get("Brand").unwrap();
    std::fs::write(&path, serde_json::to_vec(lib).unwrap()).unwrap();
    app.run(IMPORT, json!({})).unwrap();
    picker.answer(&[path.as_str()]);
    poll(&mut app, &ctx);
    let list = app.run("library.list", json!({})).unwrap();
    let names: Vec<&str> = list["libraries"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Brand", "Brand (2)"]);
    assert_eq!(app.ui.status, "Imported library Brand (2)");
}

/// A graphic's thumbnail shrunk for its tile keeps the color of the art beside clear pixels: the
/// clear black beside it does not darken it.
#[test]
fn a_shrunk_thumbnail_keeps_its_color_beside_clear_pixels() {
    let img = image::RgbaImage::from_fn(64, 4, |x, _| if x % 2 == 0 { image::Rgba([200, 30, 30, 255]) } else { image::Rgba([0, 0, 0, 0]) });
    let small = shrunk_thumbnail(image::DynamicImage::ImageRgba8(img), 16);
    assert_eq!(small.dimensions(), (16, 1));
    let m = |c: u8, a: u8| (u16::from(c) * u16::from(a) / 255) as u8;
    for p in small.pixels() {
        // test-lint: allow all-unguarded a pixel always has three color channels
        assert!(p[3] > 0 && [200, 30, 30].iter().zip(p.0).all(|(&want, c)| m(c, p[3]).abs_diff(m(want, p[3])) <= 1), "{p:?}");
    }
}

/// A library longer than the panel scrolls: the wheel over the items brings the last one into view, in the list view
/// and in the thumbnail view, while the footer's New Group stays in view.
#[test]
fn a_long_library_scrolls_with_the_wheel() {
    for list in [false, true] {
        let mut app = app();
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        for i in 0..400 {
            app.run("library.add", json!({"kind": "fillColor", "color": format!("#{:06x}", i * 0x9731), "name": format!("Swatch {i}")})).unwrap();
        }
        app.ui.libraries_list_view = list;
        let mut panel = Harness::new(app, show);
        panel.room(egui::vec2(300.0, 400.0));
        panel.frame();
        panel.frame();
        assert!(panel.in_view("Swatch 0"), "the first item shows (list view {list})");
        assert!(!panel.in_view("Swatch 399"), "the last item starts out of view (list view {list})");
        let at = panel.rect("Swatch 0").center();
        for _ in 0..40 {
            panel.scroll_at(at, -400.0);
        }
        panel.frame();
        assert!(panel.in_view("Swatch 399"), "the wheel scrolls the last item into view (list view {list})");
        assert!(!panel.in_view("Swatch 0"), "the first item scrolls out of view (list view {list})");
        assert!(panel.in_view("New Group"), "the footer stays in view (list view {list})");
    }
}

/// Graphic thumbnails decoded while the panel draws one frame.
fn decoded(panel: &mut Harness) -> usize {
    super::counters::DECODED.with(|c| c.set(0));
    panel.frame();
    super::counters::DECODED.with(std::cell::Cell::get)
}

/// A library of many graphics decodes their thumbnails at most 16 a frame, through the framework's
/// thumbnail store, and decodes none again once they show.
#[test]
fn graphic_thumbnails_decode_a_few_a_frame_and_once() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    for i in 0..60 {
        art(&mut app, f64::from(i), Some(&format!("Mark {i}")));
    }
    // The harness draws two frames as it opens.
    super::counters::DECODED.with(|c| c.set(0));
    let mut panel = Harness::new(app, show);
    let opening = super::counters::DECODED.with(std::cell::Cell::get);
    assert!(opening > 0 && opening <= 32, "{opening} decoded in the first two frames");
    let mut later = 0;
    for _ in 0..8 {
        later += decoded(&mut panel);
    }
    assert!(later > 0, "the rest decode in later frames");
    assert_eq!(decoded(&mut panel), 0, "a shown thumbnail is not decoded again");
}

/// An item that takes the name another one had shows its own thumbnail, also when the two are of the
/// same length.
#[test]
fn an_item_renamed_to_an_earlier_name_shows_its_own_thumbnail() {
    let (red, blue) = (
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC",
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYPgPAAEDAQAIicLsAAAAAElFTkSuQmCC",
    );
    assert_eq!(red.len(), blue.len());
    let mut app = app();
    let file = json!({"name": "Brand", "texts": [{"name": "A", "data": "AAAA", "thumbnail": red}, {"name": "B", "data": "AAAB", "thumbnail": blue}]});
    app.run("library.import", json!({"data": file.to_string()})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    assert_eq!(decoded(&mut panel), 0, "both show");
    for (item, name) in [("A", "Old"), ("B", "A")] {
        panel.app().run("library.renameItem", json!({"kind": "text", "item": item, "name": name})).unwrap();
    }
    let again: usize = (0..4).map(|_| decoded(&mut panel)).sum();
    assert!(panel.shows("Old") && panel.shows("A") && !panel.shows("B"));
    assert_eq!(again, 2, "each is decoded under its new name");
}

/// A pattern renamed to the name another pattern had shows its own thumbnail, also when the two
/// PNGs are as long as each other and end alike, as with the same comment after the pixels.
#[test]
fn a_pattern_that_takes_anothers_name_shows_its_own_thumbnail() {
    // A PNG header, which the import checks, `pixels` in place of the pixels, and a comment.
    let png = |pixels: u8| {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01".to_vec();
        bytes.extend([pixels; 24]);
        bytes.extend(b"the same comment at the end of both of the pictures");
        vectorcraft_format::base64_encode(&bytes)
    };
    assert_eq!(png(1).len(), png(2).len());
    let pattern = |name: &str, end: u8| json!({"name": name, "pattern": name, "data": "", "thumbnail": png(end)});
    let data = json!({"name": "Brand", "patterns": [pattern("Dots", 1), pattern("Checks", 2)]});
    let mut app = app();
    app.run("library.import", json!({"data": data.to_string()})).unwrap();
    let mut panel = Harness::new(app, show);
    panel.frame();
    super::counters::READ.with(|c| c.set(0));
    assert_eq!(decoded(&mut panel), 0, "both thumbnails show");
    assert_eq!(super::counters::READ.with(std::cell::Cell::get), 0, "a shown thumbnail is not read again in every frame");
    panel.app().run("library.removeItem", json!({"kind": "fillPattern", "item": "Dots"})).unwrap();
    panel.app().run("library.renameItem", json!({"kind": "fillPattern", "item": "Checks", "name": "Dots"})).unwrap();
    assert_eq!(decoded(&mut panel), 1, "the renamed pattern's picture is made, not the removed one's shown");
}

/// The kinds of the shapes the frame paints, in the order they are drawn.
type Drawn = Vec<std::mem::Discriminant<Shape>>;

/// What a stored gradient's chip paints (#12525): the kinds of its shapes in drawing order, and the
/// vertices of its last mesh (the gradient, drawn over the checkerboard).
fn chip(paint: GradientPaint) -> (Drawn, Vec<egui::epaint::Vertex>) {
    use craft::ui::display::Picture;
    use craft::ui::testing::Fixture;
    fn walk(shape: &Shape, drawn: &mut Drawn, meshes: &mut Vec<egui::Mesh>) {
        match shape {
            Shape::Vec(inner) => inner.iter().for_each(|s| walk(s, drawn, meshes)),
            Shape::Mesh(mesh) => {
                drawn.push(std::mem::discriminant(shape));
                meshes.push(egui::Mesh::clone(mesh));
            }
            _ => drawn.push(std::mem::discriminant(shape)),
        }
    }
    let mut fixture = Fixture::new(move |ui| {
        let paint = paint.clone();
        Picture::painter("", ThumbAspect::new(1, 1), move |cx, rect| Look::Gradient(&paint).paint(cx, rect)).show(ui);
    });
    fixture.frame(vec![]);
    let (mut drawn, mut meshes) = (Vec::new(), Vec::new());
    fixture.frame_shapes().iter().for_each(|s| walk(s, &mut drawn, &mut meshes));
    let vertices = meshes.pop().filter(|mesh| !mesh.indices.is_empty()).map(|mesh| mesh.vertices).unwrap_or_default();
    (drawn, vertices)
}

/// A color theme's thumbnail is its colors side by side in order, filling it, a tint shown as the tint.
#[test]
fn a_color_theme_thumbnail_shows_its_colors_in_order() {
    use craft::ui::display::Picture;
    use craft::ui::testing::Fixture;
    fn walk(shape: &Shape, found: &mut Vec<(Color32, Rect)>) {
        match shape {
            Shape::Vec(inner) => inner.iter().for_each(|s| walk(s, found)),
            Shape::Rect(r) => found.push((r.fill, r.rect)),
            _ => {}
        }
    }
    let ink = Color::rgb(0.8, 0.1, 0.4);
    let color = |color, spot: Option<&str>, tint| LibraryColor { name: String::new(), color, spot: spot.map(str::to_string), tint };
    let colors = [color(Color::rgb(0.1, 0.5, 0.2), None, 1.0), color(ink, Some("Ink"), 1.0), color(ink, Some("Ink"), 0.5)];
    let want = [colors[0].color, ink, ink.tinted(0.5)].map(|c| {
        let [r, g, b, _] = c.to_rgba8(1.0);
        Color32::from_rgb(r, g, b)
    });
    let thumbnail = Rc::new(Cell::new(Rect::NOTHING));
    let given = thumbnail.clone();
    let mut fixture = Fixture::new(move |ui| {
        let (colors, given) = (colors.clone(), given.clone());
        let paint = move |cx: &ContentPainterCx, rect: Rect| {
            given.set(rect);
            Look::Theme(&colors).paint(cx, rect);
        };
        Picture::painter("", ThumbAspect::new(1, 1), paint).show(ui);
    });
    fixture.frame(vec![]);
    let mut found = Vec::new();
    fixture.frame_shapes().iter().for_each(|s| walk(s, &mut found));
    found.retain(|(fill, _)| want.contains(fill));
    assert_eq!(found.iter().map(|(fill, _)| *fill).collect::<Vec<_>>(), want);
    for (a, b) in found.iter().zip(&found[1..]) {
        assert!((a.1.right() - b.1.left()).abs() < 0.01 && (a.1.width() - b.1.width()).abs() < 0.01, "{found:?}");
    }
    let (filled, thumbnail) = (found[0].1.union(found[1].1).union(found[2].1), thumbnail.get());
    assert!(thumbnail.is_positive(), "{thumbnail:?}");
    assert!((filled.min - thumbnail.min).length() < 0.01 && (filled.max - thumbnail.max).length() < 0.01, "{filled:?} in {thumbnail:?}");
}

/// A theme's tip shows the beginning and the end of a swatch name of more than 256 characters, which
/// a library file can hold, so names that differ after 256 characters do so in the tip.
#[test]
fn a_color_theme_tip_shortens_long_swatch_names() {
    let color = |name: String| LibraryColor { name, color: Color::rgb(0.1, 0.5, 0.2), spot: None, tint: 1.0 };
    let long = |end: &str| color(format!("{}{end}", "漢".repeat(300)));
    let short = |end: &str| format!("{}…{}{end}", "漢".repeat(128), "漢".repeat(126));
    assert_eq!(theme_value(&[long("a"), long("b"), color("Sky".into())]), format!("{}, {}, Sky", short("a"), short("b")));
    let whole = "é".repeat(256);
    assert_eq!(theme_value(&[color(whole.clone())]), whole);
}

/// The middle of the box around `vertices`.
fn middle(vertices: &[egui::epaint::Vertex]) -> Pos2 {
    let (min, max) =
        vertices.iter().fold((Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN)), |(lo, hi), v| (lo.min(v.pos), hi.max(v.pos)));
    min + (max - min) / 2.0
}

/// A stored radial gradient's chip darkens with the distance from its middle, where its White start
/// stop is, as the Swatches panel shows it (#12525): it was drawn as a strip from left to right,
/// White at the left edge.
#[test]
fn radial_gradient_chip_spreads_from_its_center() {
    let (_, vertices) = chip(GradientPaint::new(vectorcraft_color::Gradient { kind: vectorcraft_color::GradientKind::Radial, ..Default::default() }));
    assert!(!vertices.is_empty(), "the chip paints a mesh with triangles");
    let center = middle(&vertices);
    let nearest = |to: Pos2| vertices.iter().min_by(|a, b| a.pos.distance(to).total_cmp(&b.pos.distance(to))).map(|v| v.color.r());
    let left = vertices.iter().map(|v| v.pos.x).fold(f32::MAX, f32::min);
    let (mid, left_edge) = (nearest(center), nearest(pos2(left, center.y)));
    assert!(mid > left_edge, "middle {mid:?}, middle of the left edge {left_edge:?}");
    let out_of_order = vertices.iter().find_map(|a| {
        vertices
            .iter()
            .find(|b| a.pos.distance(center) + 0.5 < b.pos.distance(center) && a.color.r().saturating_add(1) < b.color.r())
            .map(|b| (a.pos, b.pos))
    });
    assert_eq!(out_of_order, None, "a nearer point is darker than a farther one");
}

/// A stored linear gradient keeps its angle on the chip: at 90 degrees its colors run from White at
/// the bottom to Black at the top and stay the same along each row (#12525).
#[test]
fn linear_gradient_chip_follows_its_angle() {
    let mut paint = GradientPaint::new(vectorcraft_color::Gradient::default());
    paint.angle = 90.0;
    let (_, vertices) = chip(paint);
    assert!(!vertices.is_empty(), "the chip paints a mesh with triangles");
    let same_row_differs = vertices.iter().any(|a| vertices.iter().any(|b| a.pos.y == b.pos.y && a.color != b.color));
    assert!(!same_row_differs, "a row changes color");
    let top = vertices.iter().min_by(|a, b| a.pos.y.total_cmp(&b.pos.y)).map(|v| v.color.r());
    let bottom = vertices.iter().max_by(|a, b| a.pos.y.total_cmp(&b.pos.y)).map(|v| v.color.r());
    assert!(bottom > top, "bottom {bottom:?}, top {top:?}");
}

/// A see-through stop puts the checkerboard under the chip, and an opaque gradient draws none.
#[test]
fn a_see_through_gradient_chip_has_the_checkerboard_under_it() {
    let opaque = GradientPaint::new(vectorcraft_color::Gradient::default());
    let mut clear = opaque.clone();
    clear.gradient.stops[0].opacity = 0.5;
    let ((opaque_drawn, opaque_mesh), (clear_drawn, clear_mesh)) = (chip(opaque), chip(clear));
    assert!(!opaque_mesh.is_empty() && !clear_mesh.is_empty(), "both chips paint the gradient's mesh");
    assert_eq!(clear_drawn.len(), opaque_drawn.len() + 1, "the see-through chip draws one shape more, its checkerboard");
    let checker = clear_drawn.iter().zip(&opaque_drawn).position(|(a, b)| a != b).unwrap_or(opaque_drawn.len());
    let gradient = clear_drawn.iter().rposition(|d| *d == std::mem::discriminant(&Shape::Mesh(Default::default())));
    assert!(gradient.is_some_and(|g| checker < g), "checkerboard drawn at {checker}, gradient at {gradient:?}");
    assert!(clear_mesh.iter().any(|v| v.color.a() < u8::MAX), "the see-through stop stays see-through");
}

/// The shared tile/list chip draws non-linear gradients across both dimensions.
#[test]
fn gradient_chips_show_the_stored_geometry() {
    use craft::ui::contract::Show as _;
    use craft::ui::display::Picture;
    use craft::ui::list::ThumbAspect;
    use craft::ui::testing::Fixture;
    use egui::Mesh;
    use vectorcraft_color::{Gradient, GradientKind};

    fn meshes<'a>(shape: &'a Shape, found: &mut Vec<&'a Mesh>) {
        match shape {
            Shape::Mesh(mesh) => found.push(mesh),
            Shape::Vec(shapes) => shapes.iter().for_each(|s| meshes(s, found)),
            _ => {}
        }
    }

    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond, GradientKind::Freeform] {
        let mut paint = GradientPaint::new(Gradient { kind, ..Default::default() });
        paint.gradient.stops[0].opacity = 0.5;
        let mut fixture = Fixture::new(move |ui| {
            let paint = paint.clone();
            Picture::painter("", ThumbAspect::new(1, 1), move |cx, rect| Look::Gradient(&paint).paint(cx, rect)).show(ui);
        });
        fixture.frame(vec![]);
        let shapes = fixture.frame_shapes();
        let mut found = Vec::new();
        shapes.iter().for_each(|s| meshes(s, &mut found));
        let mesh = found.last().expect("the gradient chip paints a mesh");
        let vertices = &mesh.vertices;
        assert!(vertices.iter().any(|v| v.color.a() < 255), "translucent stop remains translucent");
        if kind == GradientKind::Linear {
            assert!(vertices.iter().any(|a| vertices.iter().any(|b| a.pos.x != b.pos.x && a.color != b.color)));
            assert!(!vertices.iter().any(|a| vertices.iter().any(|b| a.pos.x == b.pos.x && a.color != b.color)));
        } else {
            assert!(vertices.len() > 4);
            let colors: std::collections::HashSet<_> = vertices.iter().map(|v| v.color).collect();
            assert!(colors.len() > 1, "{kind:?} should show more than one color");
            let rows_differ = vertices.iter().any(|a| vertices.iter().any(|b| b.pos.x == a.pos.x && b.pos.y != a.pos.y && b.color != a.color));
            assert!(rows_differ, "{kind:?} should vary vertically");
        }
    }
}

/// The panel over library Order's styles A to D, D in Warm and Cool empty, with a library "Client & Co"
/// beside it → the panel and Client's id.
fn beside_client() -> (Harness, String) {
    let mut app = app();
    let client = app.run("library.create", json!({"name": "Client & Co"})).unwrap()["id"].as_str().unwrap().to_string();
    styled(&mut app, &["A", "B", "C", "D"], &[("Warm", &["D"]), ("Cool", &[])]);
    let mut panel = Harness::new(app, show);
    panel.frame();
    (panel, client)
}

/// The character styles of library `id`.
fn styles_in(panel: &Harness, id: &str) -> Vec<String> {
    panel.app().session.libraries.get(id).unwrap().char_styles.iter().map(|t| t.def.name.clone()).collect()
}

/// `row` of the submenu `head` of `item`'s context menu picked.
fn pick_from_menu(panel: &mut Harness, item: &str, head: &str, row: &str) {
    panel.secondary_click(item);
    panel.click_menu_item(head);
    panel.frame();
    panel.click_menu_item(row);
    panel.frame();
}

/// Copy To and Move To in an item's menu list the other libraries, and copy or move the item to
/// the one picked. The status bar says so.
#[test]
fn an_items_menu_copies_or_moves_it_to_another_library() {
    let (mut panel, client) = beside_client();
    pick_from_menu(&mut panel, "B", "Copy To", "Client & Co");
    assert_eq!(style_order(&mut panel.app()), ["A", "B", "C", "D"], "the original stays");
    assert_eq!(styles_in(&panel, &client), ["B"]);
    assert_eq!(panel.app().ui.status, "Copied 1 item to Client & Co");
    pick_from_menu(&mut panel, "D", "Move To", "Client & Co");
    assert_eq!(style_order(&mut panel.app()), ["A", "B", "C"]);
    assert_eq!(group_names(&mut panel.app()), [("Warm".to_string(), vec![]), ("Cool".into(), vec![])]);
    assert_eq!(styles_in(&panel, &client), ["B", "D"]);
    assert_eq!(panel.app().ui.status, "Moved 1 item to Client & Co");
}

/// Two libraries of one name show the names of their files in the menus, and the row picked is the
/// library the item goes to.
#[test]
fn libraries_of_one_name_are_told_apart_in_the_menus() {
    let mut app = app();
    let ids: Vec<String> =
        (0..2).map(|_| app.run("library.create", json!({"name": "Client"})).unwrap()["id"].as_str().unwrap().to_string()).collect();
    styled(&mut app, &["A"], &[]);
    let mut panel = Harness::new(app, show);
    panel.frame();
    pick_from_menu(&mut panel, "A", "Copy To", &format!("Client ({})", ids[1]));
    assert_eq!((styles_in(&panel, &ids[0]), styles_in(&panel, &ids[1])), (vec![], vec!["A".to_string()]));
}

/// With one library there is nowhere to copy or move an item to: both rows are disabled.
#[test]
fn copy_to_and_move_to_need_another_library() {
    let mut panel = ordered();
    panel.secondary_click("A");
    assert!(!panel.menu_item_enabled("Copy To") && !panel.menu_item_enabled("Move To"));
    assert!(panel.menu_item_enabled("Move to Group"));
}

/// A Ctrl/Cmd or Shift click selects without using the item, also across the groups; a plain click
/// uses the item and selects it alone.
#[test]
fn modified_clicks_select_items_without_using_them() {
    let mut panel = ordered();
    let t = panel.app().run("text.create", json!({"x": 10, "y": 80, "text": "Type"})).unwrap()["id"].clone();
    panel.app().run("select.set", json!({"ids": [t]})).unwrap();
    panel.frame();
    let used = |panel: &Harness| panel.app().session.active().unwrap().doc.char_styles.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    let selected = |panel: &Harness| ["A", "B", "C", "D"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    panel.click_with("A", Modifiers::COMMAND);
    panel.click_with("C", Modifiers::SHIFT);
    panel.click_with("D", Modifiers::COMMAND);
    panel.frame();
    assert_eq!(selected(&panel), ["A", "B", "C", "D"]);
    panel.click_with("B", Modifiers::COMMAND);
    panel.frame();
    assert_eq!(selected(&panel), ["A", "C", "D"], "a second Ctrl/Cmd click takes an item out");
    assert!(used(&panel).is_empty(), "none is used: {:?}", used(&panel));
    panel.click("D");
    panel.frame();
    assert_eq!(selected(&panel), ["D"], "the picks in the other lists go too");
    assert_eq!(used(&panel), ["D"]);
}

/// Shift with an arrow key extends the picks of a list and keeps those of the others.
#[test]
fn a_range_from_the_keyboard_keeps_the_other_picks() {
    let mut panel = ordered();
    panel.click_with("D", Modifiers::COMMAND);
    panel.click_with("A", Modifiers::COMMAND);
    panel.key(Key::ArrowDown, Modifiers::SHIFT);
    panel.frame();
    let selected: Vec<&str> = ["A", "B", "C", "D"].into_iter().filter(|name| panel.selected(name)).collect();
    assert_eq!(selected, ["A", "B", "D"]);
}

/// The panel's list view with the colors Red, Green and Blue, and the square a click on one fills.
fn color_rows() -> (Harness, NodeId) {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    for (name, color) in [("Red", "#ff0000"), ("Green", "#00ff00"), ("Blue", "#0000ff")] {
        app.run("library.add", json!({"kind": "fillColor", "color": color, "name": name})).unwrap();
    }
    let id = art(&mut app, 10.0, None)[0];
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, show);
    panel.frame();
    (panel, id)
}

/// The fill of `id`, in hex.
fn fill_of(panel: &Harness, id: NodeId) -> Option<String> {
    panel.app().session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint().color().map(|c| c.to_hex())
}

/// The keys down at the press decide a click on a row's name and on its picture: one pressed with
/// Ctrl/Cmd or Shift only selects when the key goes up before the button, and a plain one uses the
/// item and selects it alone when the key goes down before the release.
#[test]
fn the_keys_at_the_press_decide_a_click() {
    use craft::ui::contract::Role;

    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    for on_picture in [false, true] {
        let (mut panel, id) = color_rows();
        let before = fill_of(&panel, id);
        let at = |panel: &Harness, name: &str| {
            let picture = panel.part_rect_role(name, Role::LIST_ITEM, ThumbTarget::First.part()).expect("a row has a picture");
            if on_picture { picture.center() } else { panel.rect_role(name, Role::LIST_ITEM).center() }
        };
        for name in ["Red", "Blue"] {
            let row = at(&panel, name);
            panel.click_at_changing(row, Modifiers::COMMAND, Modifiers::NONE);
            panel.frame();
        }
        assert_eq!(selected(&panel), ["Red", "Blue"], "on the picture: {on_picture}");
        assert_eq!(fill_of(&panel, id), before, "none is used, on the picture: {on_picture}");
        let row = at(&panel, "Green");
        panel.click_at_changing(row, Modifiers::NONE, Modifiers::SHIFT);
        panel.frame();
        assert_eq!(selected(&panel), ["Green"], "on the picture: {on_picture}");
        assert_eq!(fill_of(&panel, id), Some("#00ff00".to_string()), "on the picture: {on_picture}");
    }
}

/// In the list view a click on a row's picture is a click on its row: with Ctrl/Cmd or Shift it
/// selects the item, without either it uses it.
#[test]
fn a_click_on_a_rows_picture_selects_or_uses_the_item() {
    let (mut panel, id) = color_rows();
    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    let before = fill_of(&panel, id);
    panel.click_part("Red", ThumbTarget::First.part(), Modifiers::COMMAND);
    panel.click_part("Blue", ThumbTarget::First.part(), Modifiers::SHIFT);
    panel.frame();
    assert_eq!(selected(&panel), ["Red", "Green", "Blue"]);
    panel.click_part("Green", ThumbTarget::First.part(), Modifiers::COMMAND);
    panel.frame();
    assert_eq!(selected(&panel), ["Red", "Blue"]);
    panel.click_part("Blue", ThumbTarget::First.part(), Modifiers::COMMAND | Modifiers::SHIFT);
    panel.frame();
    assert_eq!(selected(&panel), ["Red", "Green", "Blue"], "the range from Green joins Red");
    assert_eq!(fill_of(&panel, id), before, "none is used");
    panel.click_part("Green", ThumbTarget::First.part(), Modifiers::NONE);
    panel.frame();
    assert_eq!(selected(&panel), ["Green"]);
    assert_eq!(fill_of(&panel, id), Some("#00ff00".to_string()));
}

/// Ctrl/Cmd+Shift adds a range to the picks and keeps its anchor, also when the range is the anchor
/// alone or the anchor was not selected: the next Shift-click selects from there.
#[test]
fn a_range_added_to_the_picks_keeps_its_anchor() {
    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    // The Ctrl/Cmd clicks, the last of which leaves Green the anchor (selected, then not), the
    // Ctrl/Cmd+Shift click and what is selected after it.
    type Row<'a> = (&'a [&'a str], &'a str, &'a [&'a str]);
    let rows: [Row<'_>; 2] = [(&["Red", "Green"], "Green", &["Red", "Green"]), (&["Red", "Green", "Green"], "Blue", &["Red", "Green", "Blue"])];
    for (list, on_picture) in [(true, true), (true, false), (false, false)] {
        let case = format!("list: {list}, on the picture: {on_picture}");
        let click = |panel: &mut Harness, name: &str, mods: Modifiers| {
            if on_picture {
                panel.click_part(name, ThumbTarget::First.part(), mods);
            } else {
                panel.click_with(name, mods);
            }
            panel.frame();
        };
        for (toggled, to, added) in rows {
            let (mut panel, _) = color_rows();
            panel.app().ui.libraries_list_view = list;
            panel.frame();
            for name in toggled {
                click(&mut panel, name, Modifiers::COMMAND);
            }
            click(&mut panel, to, Modifiers::COMMAND | Modifiers::SHIFT);
            assert_eq!(selected(&panel), added, "{case}, to {to}");
            click(&mut panel, "Blue", Modifiers::SHIFT);
            assert_eq!(selected(&panel), ["Green", "Blue"], "{case}, to {to}");
        }
    }
}

/// An item that a second Ctrl/Cmd click takes out stays the anchor with nothing left selected: the
/// next Shift-click selects from there. An anchor that a search hides is given up: a Shift-click then
/// selects from the item clicked last and, when that was hidden too, on a row's picture from the
/// first item.
#[test]
fn a_range_starts_at_the_item_last_taken_out() {
    let selected = |panel: &Harness| ["Red", "Green", "Blue"].into_iter().filter(|name| panel.selected(name)).collect::<Vec<_>>();
    // The list view, clicks on the pictures, what is searched for in between and what is selected.
    let cases: [(bool, bool, &str, &[&str]); 4] = [
        (true, true, "", &["Green", "Blue"]),
        (true, false, "", &["Green", "Blue"]),
        (false, false, "", &["Green", "Blue"]),
        (true, true, "blue", &["Red", "Green", "Blue"]),
    ];
    for (list, on_picture, search, want) in cases {
        let case = format!("list: {list}, on the picture: {on_picture}, search {search:?}");
        let (mut panel, _) = color_rows();
        panel.app().ui.libraries_list_view = list;
        panel.frame();
        let click = |panel: &mut Harness, name: &str, mods: Modifiers| {
            if on_picture {
                panel.click_part(name, ThumbTarget::First.part(), mods);
            } else {
                panel.click_with(name, mods);
            }
            panel.frame();
        };
        for _ in 0..2 {
            click(&mut panel, "Green", Modifiers::COMMAND);
        }
        assert!(selected(&panel).is_empty(), "{case}");
        for query in [search, ""] {
            panel.app().ui.library_search = query.to_string();
            panel.frame();
        }
        click(&mut panel, "Blue", Modifiers::SHIFT);
        assert_eq!(selected(&panel), want, "{case}");
    }
    // A search hides the anchor Blue and not Green, which was clicked last: a range starts at Green.
    for on_picture in [true, false] {
        let (mut panel, _) = color_rows();
        panel.click_with("Blue", Modifiers::COMMAND);
        panel.frame();
        panel.click_with("Green", Modifiers::SHIFT);
        panel.frame();
        for query in ["green", ""] {
            panel.app().ui.library_search = query.to_string();
            panel.frame();
        }
        assert_eq!(selected(&panel), ["Green"], "on the picture: {on_picture}");
        if on_picture {
            panel.click_part("Blue", ThumbTarget::First.part(), Modifiers::SHIFT);
        } else {
            panel.click_with("Blue", Modifiers::SHIFT);
        }
        panel.frame();
        assert_eq!(selected(&panel), ["Green", "Blue"], "on the picture: {on_picture}");
    }
}

/// The menu of a selected item acts on every selected one, whichever group it is in; the menu of
/// another item acts on that one.
#[test]
fn the_menu_of_a_selected_item_acts_on_the_selection() {
    let (mut panel, client) = beside_client();
    for name in ["C", "A", "D"] {
        panel.click_with(name, Modifiers::COMMAND);
    }
    panel.frame();
    pick_from_menu(&mut panel, "A", "Copy To", "Client & Co");
    assert_eq!(styles_in(&panel, &client), ["A", "C", "D"]);
    assert_eq!(panel.app().ui.status, "Copied 3 items to Client & Co");
    pick_from_menu(&mut panel, "D", "Move to Group", "Cool");
    let grouped = |items: &[&str]| items.iter().map(|i| i.to_string()).collect::<Vec<_>>();
    assert_eq!(group_names(&mut panel.app()), [("Warm".to_string(), vec![]), ("Cool".into(), grouped(&["A", "C", "D"]))]);
    pick_from_menu(&mut panel, "C", "Move To", "Client & Co");
    assert_eq!(style_order(&mut panel.app()), ["B"]);
    assert_eq!(styles_in(&panel, &client), ["A", "C", "D"], "the same styles are there already");

    let (mut panel, _) = beside_client();
    for name in ["A", "D"] {
        panel.click_with(name, Modifiers::COMMAND);
    }
    panel.frame();
    panel.secondary_click("B");
    panel.click_menu_item("Delete");
    assert_eq!(style_order(&mut panel.app()), ["A", "C", "D"], "`B` was not selected");
    for name in ["A", "D"] {
        panel.click_with(name, Modifiers::COMMAND);
    }
    panel.frame();
    panel.secondary_click("D");
    panel.click_menu_item("Delete");
    assert_eq!(style_order(&mut panel.app()), ["C"], "`B`'s menu had selected it alone");
}

/// A selected item that a search hides is no longer selected: the menu acts on what shows.
#[test]
fn hidden_items_are_not_acted_on() {
    let (mut panel, client) = beside_client();
    for name in ["A", "D"] {
        panel.click_with(name, Modifiers::COMMAND);
    }
    panel.frame();
    panel.type_into("Search", "a");
    panel.frame();
    pick_from_menu(&mut panel, "A", "Move To", "Client & Co");
    assert_eq!(style_order(&mut panel.app()), ["B", "C", "D"]);
    assert_eq!(styles_in(&panel, &client), ["A"]);
}

/// Dragging a selected item takes the selected ones of its list along, in their order: beside
/// another item, and into a group.
#[test]
fn dragging_a_selected_item_moves_the_selected_ones() {
    let mut panel = ordered();
    for name in ["A", "B"] {
        panel.click_with(name, Modifiers::COMMAND);
    }
    panel.frame();
    let to = bottom(&panel, "C");
    panel.drag_to("A", to, Modifiers::NONE);
    panel.frame();
    assert_eq!(style_order(&mut panel.app()), ["C", "A", "B", "D"]);
    panel.drag("B", "Cool", Modifiers::NONE);
    panel.frame();
    assert_eq!(group_names(&mut panel.app()), [("Warm".into(), vec!["D".to_string()]), ("Cool".into(), vec!["A".into(), "B".into()])]);
}

/// Another library shown starts with nothing selected, whatever the names of its items.
#[test]
fn a_selection_ends_with_its_library() {
    let (mut panel, client) = beside_client();
    panel.app().run("library.copyItems", json!({"items": [{"kind": "charStyle", "item": "A"}], "to": client})).unwrap();
    panel.frame();
    panel.click_with("A", Modifiers::COMMAND);
    panel.frame();
    assert!(panel.selected("A"));
    panel.app().run("library.setCurrent", json!({"library": client})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows("A") && !panel.selected("A"));
}

/// The panel on a library whose one graphic, Logo, is on the first document too.
fn with_logo() -> Harness {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    art(&mut app, 0.0, Some("Logo"));
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel
}

/// The title of the front document and how many objects its first layer holds.
fn front(panel: &Harness) -> (String, usize) {
    let app = panel.app();
    let st = app.session.active().unwrap();
    (st.title(), st.doc.layers[0].children().map_or(0, |c| c.len()))
}

/// The stored art of the library's graphic.
fn logo_data(panel: &Harness) -> String {
    panel.app().session.libraries.get("Brand").unwrap().graphics[0].data.clone()
}

#[test]
fn a_double_click_edits_a_graphic_and_save_puts_it_back() {
    let mut panel = with_logo();
    let before = logo_data(&panel);
    panel.double_click("Logo");
    assert_eq!(panel.app().session.documents().len(), 2);
    assert_eq!(front(&panel), ("Logo".to_string(), 1), "the graphic's own document is in front");
    let first = panel.app().session.documents()[0].doc.clone();
    assert_eq!(first.layers[0].children().unwrap().len(), 1, "nothing is placed in the other document");
    panel.app().run("shape.rectangle", json!({"x": 50, "y": 0, "width": 9, "height": 9})).unwrap();
    // File › Save writes the library: no file is asked for.
    let picker = scripted(&mut panel.app());
    let r = panel.app().run("file.save", json!({})).unwrap();
    assert_eq!(r["kind"], "graphic", "{r}");
    assert!(picker.requests().is_empty(), "no save panel");
    assert_ne!(logo_data(&panel), before);
    assert_eq!(panel.app().ui.status, "Saved Logo to its library");
    assert!(!panel.app().session.active().unwrap().is_dirty());
}

#[test]
fn save_waits_for_the_open_save_panel_of_a_graphics_document() {
    let mut panel = with_logo();
    let before = logo_data(&panel);
    panel.double_click("Logo");
    panel.app().run("shape.rectangle", json!({"x": 50, "y": 0, "width": 9, "height": 9})).unwrap();
    let picker = scripted(&mut panel.app());
    let _ = panel.app().run("file.saveAs", json!({}));
    assert_eq!(picker.requests().len(), 1);
    // One save of a document runs at a time: Save neither writes the library nor opens a second panel.
    let busy = panel.app().run("file.save", json!({})).unwrap_err();
    assert_eq!(busy, craft::dialogs::save::SAVE_IN_PROGRESS.english);
    assert_eq!(logo_data(&panel), before);
    assert!(panel.app().session.active().unwrap().is_dirty());
    picker.cancel();
    let ctx = panel.app().ui_ctx.clone().expect("a window context");
    poll(&mut panel.app(), &ctx);
    panel.app().run("file.save", json!({})).unwrap();
    assert_ne!(logo_data(&panel), before);
    assert_eq!(picker.requests().len(), 1);
}

/// A graphic's document in front, changed, in an app whose background writes wait for the gate, and
/// the files written.
fn gated_logo() -> (VectorcraftApp, crate::tests::background::Gate, crate::tests::background::Files) {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    art(&mut app, 0.0, Some("Logo"));
    let gate = crate::tests::background::Gate::default();
    let (files, written) = (crate::tests::background::Files::default(), gate.clone());
    let sink = files.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |path: &str, bytes: &[u8]| {
        written.wait();
        sink.lock().unwrap().push((path.to_string(), bytes.to_vec()));
        Ok(())
    }));
    crate::tests::background::threaded(&mut app);
    app.session.prefs.background_save = true;
    app.run(EDIT_GRAPHIC, json!({"item": "Logo"})).unwrap();
    app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 9, "height": 9})).unwrap();
    (app, gate, files)
}

/// The stored art of the first graphic of the library Brand.
fn brand_data(app: &VectorcraftApp) -> String {
    app.session.libraries.get("Brand").unwrap().graphics[0].data.clone()
}

/// A Save As to a given path writes in the background without a save flow. Save follows it and
/// then writes the document's new file, not the library.
#[test]
fn save_follows_a_background_save_as_of_a_graphics_document() {
    let (mut app, gate, files) = gated_logo();
    let before = brand_data(&app);
    assert_eq!(app.run("file.saveAs", json!({"path": "/docs/logo.vectorcraft"})).unwrap()["background"], true);
    assert!(app.session.active().unwrap().path.is_none(), "the file is not written yet");
    app.run("shape.rectangle", json!({"x": 80, "y": 0, "width": 9, "height": 9})).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap(), json!({"background": true, "queued": true}));
    gate.open();
    crate::background::wait_all(&mut app);
    assert_eq!(crate::tests::background::written(&files), ["/docs/logo.vectorcraft"; 2]);
    assert!(!app.session.active().unwrap().is_dirty());
    assert_eq!(brand_data(&app), before, "the library keeps the graphic as it was");
}

/// Save waits for other work on the graphic's document, such as an export. The queued save of
/// another document, which starts meanwhile and comes to the front to ask for its file, does not get
/// that Save. Its document is in front afterwards, for the answer.
#[test]
fn save_goes_to_the_graphics_document_when_a_queued_save_asks_something() {
    use crate::background::{Kind, Waits};
    let (mut app, gate, files) = gated_logo();
    let before = brand_data(&app);
    let logo = app.session.active().unwrap().uid;
    let held = gate.clone();
    crate::background::run(
        &mut app,
        true,
        "Exporting".into(),
        Some(logo),
        move |_| {
            held.wait();
            Ok(json!({}))
        },
        |_, r| r,
    )
    .unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let other = app.session.active().unwrap().uid;
    let started = std::rc::Rc::new(std::cell::Cell::new(None));
    let front = started.clone();
    crate::background::queue(&mut app, Waits::Document, Kind::Save, "Saving".into(), move |app| {
        front.set(app.session.active().map(|st| st.uid));
        Ok(json!({"pending": "fileDialog"}))
    })
    .unwrap();
    let index = app.session.documents().iter().position(|st| st.uid == logo).unwrap();
    app.session.set_active(index);
    let waited = gate.open_on_wait();
    let r = app.run("file.save", json!({})).unwrap();
    assert!(waited.get(), "Save waits for the export: {r}");
    assert_eq!(started.get(), Some(other), "the queued save ran with its document in front");
    assert_eq!(r["kind"], "graphic", "{r}");
    assert_ne!(brand_data(&app), before);
    assert_eq!(app.session.active().map(|st| st.uid), Some(other), "the document that asks is in front");
    let saved = app.session.documents().iter().find(|st| st.uid == logo).unwrap();
    assert!(!saved.is_dirty() && crate::tests::background::written(&files).is_empty());
}

#[test]
fn a_graphics_menu_edits_or_places_it() {
    let mut panel = with_logo();
    panel.secondary_click("Logo");
    panel.click("Place");
    assert_eq!(panel.app().session.documents().len(), 1, "Place opens no document");
    assert_eq!(front(&panel).1, 2, "Place adds a copy to the document");
    panel.frame();
    panel.secondary_click("Logo");
    panel.click("Edit");
    assert_eq!(panel.app().session.documents().len(), 2);
    assert_eq!(front(&panel), ("Logo".to_string(), 1));
}

/// The fonts a graphic opens without are asked about, once: not when its document is only brought
/// to the front.
#[test]
fn a_graphic_opened_without_its_fonts_asks_about_them() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = app.run("text.create", json!({"x": 10, "y": 40, "text": "Gone", "font": "Zz Missing Family"})).unwrap()["id"].clone();
    app.run("library.add", json!({"kind": "graphic", "ids": [id], "name": "Logo"})).unwrap();
    let edit = |app: &mut VectorcraftApp| apply(app, "brand", Act::Run(EDIT_GRAPHIC, json!({"item": "Logo"})));
    edit(&mut app);
    let uid = app.session.active().unwrap().uid;
    assert_eq!(app.session.documents().len(), 2, "{}", app.ui.status);
    assert_eq!(app.ui.pending_fonts, [uid]);
    app.ui.pending_fonts.clear();
    edit(&mut app);
    assert_eq!(app.session.documents().len(), 2);
    assert!(app.ui.pending_fonts.is_empty());
}

#[test]
fn group_membership_keeps_identical_keys_of_different_kinds_distinct() {
    use vectorcraft_engine::cmd::library::ItemRef;

    let lib = Library {
        groups: vec![
            LibraryGroup { name: "Colors".into(), items: vec![ItemRef { kind: ItemKind::Color, item: "Accent".into() }] },
            LibraryGroup { name: "Type".into(), items: vec![ItemRef { kind: ItemKind::CharStyle, item: "Accent".into() }] },
        ],
        ..Default::default()
    };
    let membership = Membership::of("Brand", &lib, None, None);
    assert_eq!(membership.group_of(ItemKind::Color, "Accent"), Some(0));
    assert_eq!(membership.group_of(ItemKind::CharStyle, "Accent"), Some(1));
    assert_eq!(membership.group_of(ItemKind::ParaStyle, "Accent"), None);
    assert_eq!(membership.group_of(ItemKind::Color, "Other"), None);
}
