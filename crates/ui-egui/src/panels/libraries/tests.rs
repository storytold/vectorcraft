use std::cell::{Cell, RefCell};
use std::rc::Rc;

use egui::{Key, Modifiers, Pos2, pos2};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel as Harness;
use crate::tests::picks::{answer_dialog, open_dialogs, poll, scripted};

include!("../../tests/support/panels/libraries/tests.rs");

/// A point inside the panel's list below every item, in the harness's room (300 x 1600).
const BELOW: Pos2 = pos2(150.0, 1400.0);

/// The name of the row that drags what [`CARRIED`] holds.
const SOURCE: &str = "Dragged";

thread_local! {
    /// What the test's drag source carries: art off the canvas or a swatch from another panel.
    static CARRIED: RefCell<Option<PanelDrag>> = const { RefCell::new(None) };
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

/// The status bar names the graphic that art dropped on the panel became and where it is, and says
/// when the search hides it and when the library had it already.
#[test]
fn a_drop_of_art_says_where_the_art_went() {
    for (search, hidden) in [("", ""), ("Patterns", ". Clear the search to see it")] {
        let mut panel = logos();
        panel.app().ui.library_search = search.into();
        panel.frame();
        let drag = art_drag(&mut panel.app(), 50.0);
        drop_at(&mut panel, drag.clone(), BELOW);
        let names = graphics(&mut panel.app());
        let [_, _, name] = names.as_slice() else { panic!("the art is the third graphic: {names:?}") };
        assert_eq!(panel.app().ui.status, format!("Added {name} to Brand under Graphics{hidden}"));
        drop_at(&mut panel, drag, BELOW);
        assert_eq!(graphics(&mut panel.app()).len(), 3);
        assert_eq!(panel.app().ui.status, format!("Brand already has {name} under Graphics{hidden}"));
    }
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
fn foreign_gradient_and_pattern_drops_add_their_source_swatches_to_the_library() {
    use crate::panel_drag::SwatchRows;
    use vectorcraft_color::Color;

    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let make = |app: &mut VectorcraftApp, color: &str, gradient: bool| {
        if gradient {
            let stops = json!([{"offset": 0, "color": color}, {"offset": 1, "color": "#ffffff"}]);
            app.run("swatch.new", json!({"name": "Shared Gradient", "gradient": {"stops": stops}})).unwrap();
        }
        let rect = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [rect], "color": color})).unwrap();
        app.run("object.pattern.make", json!({"ids": [rect], "name": "Shared Pattern", "edit": false})).unwrap();
    };
    make(&mut app, "#ff0000", true);
    let source = app.session.active().unwrap();
    let foreign = |name: &str| PanelDrag::Paint {
        paint: source.doc.swatch(name).unwrap().paint.clone(),
        params: json!({"swatch": name}),
        rows: Some(SwatchRows {
            document: source.uid,
            reverts: source.reverts,
            grabbed: name.into(),
            names: vec![name.into()],
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        }),
        source: None,
        library: None,
    };
    let gradient = foreign("Shared Gradient");
    let pattern = foreign("Shared Pattern");
    let mut stale = gradient.clone();
    if let PanelDrag::Paint { rows: Some(rows), .. } = &mut stale {
        rows.reverts += 1;
    }

    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    make(&mut app, "#0000ff", false);
    let mut panel = Harness::new(app, with_source);
    drop_at(&mut panel, stale, BELOW);
    assert!(panel.app().session.libraries.get("Brand").unwrap().gradients.is_empty(), "a stale source doesn't add its swatch");

    drop_at(&mut panel, gradient, BELOW);
    drop_at(&mut panel, pattern, BELOW);
    let app = panel.app();
    let lib = app.session.libraries.get("Brand").unwrap();
    let [gradient] = lib.gradients.as_slice() else { panic!("expected the dragged library gradient") };
    assert_eq!(gradient.gradient.gradient.stops[0].color, Color::from_hex("#ff0000").unwrap());
    let [pattern] = lib.patterns.as_slice() else { panic!("expected the dragged library pattern") };
    let drawing = vectorcraft_format::load(&vectorcraft_format::base64_decode(&pattern.data).unwrap()).unwrap();
    let art = &drawing.pattern(&pattern.pattern).unwrap().art[0];
    assert_eq!(art.appearance.fill_paint().color(), Some(Color::from_hex("#ff0000").unwrap()));
    let st = app.session.active().unwrap();
    let art = &st.doc.pattern("Shared Pattern").unwrap().art[0];
    assert_eq!(art.appearance.fill_paint().color(), Some(Color::from_hex("#0000ff").unwrap()));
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
        let under = if want.0 == 1 { " to Brand under Text" } else { " to Brand under Graphics" };
        let status = panel.app().ui.status.clone();
        assert!(status.ends_with(under), "{status}");
    }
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

/// The panel menu's row for `size` picked, and the frames the panel then draws.
fn pick_size(panel: &mut Harness, size: ThumbnailSize) {
    let command = size.command();
    panel.app().run(&command.id, command.params.clone()).unwrap();
    panel.frame();
    panel.frame();
}

/// Small, Medium and Large Thumbnails draw a color, a color theme, a gradient, a pattern, a text item and a graphic at
/// three sizes, each smaller than the next, and a panel nobody picked a size for shows the medium one. A character
/// style's row and the rows of the list view keep their height.
#[test]
fn the_three_thumbnail_sizes_scale_every_kind() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    app.run("library.add", json!({"kind": "fillColor", "color": "#0044aa", "name": "Ocean"})).unwrap();
    app.run("swatch.newGroup", json!({"name": "Duo", "colors": ["#112233", "#445566"]})).unwrap();
    app.run("library.add", json!({"kind": "colorTheme", "colorGroup": "Duo"})).unwrap();
    let glow = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    app.run("swatch.new", json!({"name": "Glow", "gradient": glow})).unwrap();
    app.run("library.add", json!({"kind": "fillGradient", "swatch": "Glow"})).unwrap();
    let dot = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [dot]})).unwrap();
    app.run("object.pattern.make", json!({"name": "Checks", "width": 16, "height": 16})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    app.run("library.add", json!({"kind": "fillPattern", "swatch": "Checks"})).unwrap();
    let id = sale(&mut app);
    app.run("library.add", json!({"kind": "text", "ids": [id.0]})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("library.add", json!({"kind": "charStyle", "name": "Headline"})).unwrap();
    art(&mut app, 0.0, Some("Badge"));
    let mut panel = Harness::new(app, show);
    panel.frame();
    let names = ["Ocean", "Duo, R=17 G=34 B=51, R=68 G=85 B=102", "Glow", "Checks", "Sale", "Badge"];
    let widths = |panel: &Harness| names.map(|name| panel.rect(name).width());
    let row = |panel: &Harness| panel.rect("Headline").height();
    let (untouched, row_height) = (widths(&panel), row(&panel));
    let [small, medium, large] = [ThumbnailSize::Small, ThumbnailSize::Medium, ThumbnailSize::Large].map(|size| {
        pick_size(&mut panel, size);
        assert_eq!(row(&panel), row_height, "the style's row at {size:?}");
        widths(&panel)
    });
    panel.app().ui.libraries_list_view = true;
    let rows = [ThumbnailSize::Small, ThumbnailSize::Large].map(|size| {
        pick_size(&mut panel, size);
        ["Ocean", "Headline", "Badge"].map(|name| panel.rect(name).height())
    });
    assert_eq!(rows[0], rows[1], "the list view's rows");
    assert_eq!(medium, untouched, "Medium Thumbnails is the default");
    for (i, name) in names.iter().enumerate() {
        assert!(small[i] < medium[i] && medium[i] < large[i], "{name}: {} < {} < {}", small[i], medium[i], large[i]);
    }
}

/// In a panel with room for one large thumbnail the graphics stand under one another inside it, where medium ones share
/// a row.
#[test]
fn large_thumbnails_wrap_in_a_narrow_panel() {
    const ROOM: f32 = 200.0;
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let names = ["Badge", "Seal", "Crest"];
    for (x, name) in [0.0, 20.0, 40.0].into_iter().zip(names) {
        art(&mut app, x, Some(name));
    }
    let mut panel = Harness::new(app, show);
    panel.room(egui::vec2(ROOM, 1200.0));
    pick_size(&mut panel, ThumbnailSize::Medium);
    let [badge, seal, _] = names.map(|name| panel.rect(name));
    assert_eq!(badge.top(), seal.top(), "medium thumbnails share a row");
    pick_size(&mut panel, ThumbnailSize::Large);
    let [badge, seal, crest] = names.map(|name| panel.rect(name));
    assert!(badge.bottom() <= seal.top() && seal.bottom() <= crest.top(), "one column: {badge:?} {seal:?} {crest:?}");
    assert_eq!((badge.left(), badge.left()), (seal.left(), crest.left()));
    assert!(badge.width() < ROOM, "the thumbnail fits the panel: {badge:?}");
}

/// A graphic's picture is made again, with more pixels, for the large size, and is not decoded in every frame there.
#[test]
fn a_larger_thumbnail_is_decoded_at_its_size() {
    let mut app = app();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("library.add", json!({"kind": "graphic", "ids": [id], "name": "Badge"})).unwrap();
    let mut panel = Harness::new(app, show);
    let side = || super::counters::SIDE.with(std::cell::Cell::get);
    pick_size(&mut panel, ThumbnailSize::Medium);
    let medium = side();
    pick_size(&mut panel, ThumbnailSize::Large);
    assert!(medium > 0 && side() > medium, "{medium} px, then {} px", side());
    assert_eq!(decoded(&mut panel), 0, "a shown thumbnail is not decoded again");
}

/// The size is saved with the preferences and read back; an unknown saved one gives the default and is reported. The
/// command refuses a missing or unknown size and keeps the one there is.
#[test]
fn the_thumbnail_size_is_saved_and_refuses_an_unknown_one() {
    let mut app = app();
    assert_eq!(app.run(THUMBNAILS, json!({"size": "large"})).unwrap(), json!({"size": "large"}));
    for bad in [json!({}), json!({"size": null}), json!({"size": "huge"}), json!({"size": 2}), json!({"size": {"small": null}})] {
        let e = app.run(THUMBNAILS, bad.clone()).unwrap_err();
        assert!(e.contains("`size`"), "{bad}: {e}");
    }
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let load = |saved: &Value| {
        let read = crate::UiState::read_preferences(saved.to_string().as_bytes()).unwrap();
        (read.ui.libraries_thumbnails, read.unread)
    };
    assert_eq!(load(&saved), (ThumbnailSize::Large, vec![]));
    saved["libraries_thumbnails"] = json!("huge");
    assert_eq!(load(&saved), (ThumbnailSize::Medium, vec!["libraries_thumbnails".to_string()]));
}

/// The panel menu checks the size in use, and enables the sizes only while a library shows as thumbnails.
#[test]
fn the_thumbnail_sizes_are_off_in_the_list_view() {
    let mut app = app();
    let rows = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        ThumbnailSize::ALL.map(|(size, _)| {
            let command = size.command();
            assert!(menu_rows(app).iter().any(|row| matches!(row, PanelRow::Command(c) if *c == command)), "{size:?} has a row");
            let state = states.get(&command).expect("the row has a state");
            (state.is_enabled(), state.is_checked())
        })
    };
    assert_eq!(rows(&app).map(|(on, _)| on), [false; 3], "no library shows");
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    assert_eq!(rows(&app), [(true, Some(false)), (true, Some(true)), (true, Some(false))]);
    app.run(THUMBNAILS, json!({"size": "small"})).unwrap();
    app.ui.libraries_list_view = true;
    assert_eq!(rows(&app), [(false, Some(true)), (false, Some(false)), (false, Some(false))]);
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

/// `row` of the submenu `head` of `item`'s context menu picked.
fn pick_from_menu(panel: &mut Harness, item: &str, head: &str, row: &str) {
    panel.secondary_click(item);
    panel.click_menu_item(head);
    panel.frame();
    panel.click_menu_item(row);
    panel.frame();
}

/// The character styles of library `id`.
fn styles_in(panel: &Harness, id: &str) -> Vec<String> {
    panel.app().session.libraries.get(id).unwrap().char_styles.iter().map(|t| t.def.name.clone()).collect()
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

/// Place Linked needs a library folder. Edit Original of what it placed opens the library's graphic, so
/// that saving it changes the library too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn place_linked_places_a_link_whose_original_is_the_librarys_graphic() {
    let mut app = app();
    app.run("library.create", json!({"name": "Session"})).unwrap();
    art(&mut app, 10.0, Some("Badge"));
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel.secondary_click("Badge");
    assert!(panel.menu_item_enabled("Place") && !panel.menu_item_enabled("Place Linked"), "no folder to keep the file in");

    let dir = vectorcraft_testkit::TempDir::new("libraries-place-linked");
    let mut app = self::app();
    app.session.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    art(&mut app, 10.0, Some("Badge"));
    app.ui.libraries_list_view = true;
    let mut panel = Harness::new(app, show);
    panel.frame();
    panel.secondary_click("Badge");
    panel.click_menu_item("Place Linked");
    panel.frame();
    let mut app = panel.app();
    let links = app.run("links.list", json!({})).unwrap();
    let id = links["links"][0]["id"].clone();
    assert!(id.is_u64(), "{links}");
    app.run("links.editOriginal", json!({"id": id})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap();
    assert_eq!(app.run("document.save", json!({})).unwrap()["library"], "Brand");
    app.session.set_active(0);
    assert_eq!(app.run("links.list", json!({})).unwrap()["links"][0]["status"], "modified");
}

/// Edit Original's reply says that it read the library again and detached a document that is open for
/// another item, as the status bar does.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn edit_original_replies_with_the_warning_about_a_detached_document() {
    let dir = vectorcraft_testkit::TempDir::new("libraries-edit-original-warning");
    let opened = || {
        let mut app = self::app();
        app.session.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
        app
    };
    let mut app = opened();
    app.run("library.create", json!({"name": "Brand"})).unwrap();
    art(&mut app, 10.0, Some("Badge"));
    art(&mut app, 20.0, Some("Other"));
    app.run("library.use", json!({"kind": "graphic", "item": "Badge", "place": "linked"})).unwrap();
    let id = app.run("links.list", json!({})).unwrap()["links"][0]["id"].clone();
    let reply = app.run("links.editOriginal", json!({"id": id})).unwrap();
    assert!(reply["path"].is_string() && reply.get("warnings").is_none(), "{reply}");
    app.session.execute("file.close", &json!({})).unwrap();
    app.run("library.editGraphic", json!({"item": "Other"})).unwrap();

    let mut other = opened();
    for item in ["Other", "Badge"] {
        other.run("library.editGraphic", json!({"library": "Brand", "item": item})).unwrap();
        other.run("shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20})).unwrap();
        other.run("document.save", json!({})).unwrap();
    }
    app.session.set_active(0);
    let reply = app.run("links.editOriginal", json!({"id": id})).unwrap();
    let warnings = reply["warnings"].as_array().unwrap();
    assert!(warnings.len() == 1 && warnings[0].as_str().unwrap().contains("save their documents"), "{reply}");
    assert!(reply["path"].is_string() && app.ui.status.contains("save their documents"), "{}", app.ui.status);
}
