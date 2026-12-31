//! The panel's name lookups: what one pass over the panel costs as the swatch list grows, when the name index is built
//! again, and that the index finds what the document finds.

use super::*;
use crate::tests::panel_harness::Panel;
use egui::Event;
use vectorcraft_color::SwatchGroup;

/// An app whose document holds `n` swatches besides the defaults: `n / 2` global colors, and a tint of each in color
/// groups of ten. Every swatch and color group is selected in the panel.
fn crowded(n: usize) -> VectorcraftApp {
    let mut app = app();
    {
        let st = app.session.doc_mut().unwrap();
        let d = Arc::make_mut(&mut st.doc);
        let bases: Vec<String> = (0..n / 2).map(|i| format!("Ink {i}")).collect();
        for (i, name) in bases.iter().enumerate() {
            let color = Color::cmyk(i as f32 / n as f32, 0.5, 0.2, 0.0);
            d.swatches.push(Swatch { name: name.clone(), paint: Paint::solid(color), global: true, spot: false });
        }
        for (g, chunk) in bases.chunks(10).enumerate() {
            let swatches = chunk
                .iter()
                .map(|base| {
                    let paint = Paint::Solid { color: Color::cmyk(0.1, 0.25, 0.1, 0.0), swatch: Some(base.clone()), tint: 0.5 };
                    Swatch { name: format!("{base} 50%"), paint, global: false, spot: false }
                })
                .collect();
            d.swatch_groups.push(SwatchGroup { name: format!("Tints {g}"), swatches });
        }
    }
    let d = doc(&app);
    let mut keys: Vec<SwatchKey> = d.swatches_iter().map(|s| SwatchKey::Swatch(s.name.clone())).collect();
    keys.extend(d.swatch_groups.iter().map(|g| SwatchKey::Group(g.name.clone())));
    app.ui.swatches_panel.state.selection = Selection::new(keys.clone(), keys.last().cloned(), keys.first().cloned());
    app
}

/// One pass of the panel with the pointer moving over it, as while it is hovered.
fn hovered(panel: &mut Panel) {
    panel.frame_with(vec![Event::PointerMoved(Pos2::new(140.0, 300.0))]);
}

/// The app's name lookup work in one hovered pass over [`crowded`]`(n)`, after the panel's first passes: the panel's
/// index lookups and the document's own swatch and color group name comparisons. The browser's work is not counted.
fn lookups_in_a_pass(n: usize) -> usize {
    let mut panel = Panel::new(crowded(n), show);
    let d = doc(&panel.app());
    assert_eq!(selected(&panel.app()).len(), d.swatches_iter().count() + d.swatch_groups.len(), "every swatch and group is selected");
    index::counts::take();
    let scans = vectorcraft_doc::swatches::swatch_scans();
    hovered(&mut panel);
    index::counts::take().0 + vectorcraft_doc::swatches::swatch_scans() - scans
}

/// With every swatch selected, the app's name lookup work in one hovered pass scales with the swatch count: twice
/// the swatches, at most twice the panel index lookups and document name comparisons. The browser's work is not counted.
#[test]
fn a_hovered_pass_looks_up_names_in_proportion_to_the_swatch_count() {
    let small = lookups_in_a_pass(200);
    let large = lookups_in_a_pass(400);
    assert!(small > 0, "the app looks names up during the pass");
    assert!(large <= 2 * small, "app name lookup work in one pass: {small} with 200 swatches, {large} with 400");
}

/// The app's name lookup work in one check of a drag of every swatch of [`crowded`]`(n)` from the list, after an edit
/// of the art: the drag's rows are checked against the new undo step's state and the current one.
fn lookups_in_a_drag_check(n: usize) -> usize {
    let mut app = crowded(n);
    let names: Vec<String> = doc(&app).swatches_iter().map(|s| s.name.clone()).collect();
    let rows: Vec<&str> = names.iter().map(String::as_str).collect();
    index_of(&app);
    index::counts::take();
    let drag = rows_drag(&app, rows[0], &rows);
    assert_eq!(index::counts::take().1, 0, "starting a drag builds no index when the panel's index exists");
    let PanelDrag::Paint { rows: Some(held), .. } = &drag else { panic!("a rows drag") };
    assert_eq!(dnd::follow(&mut app, held), names, "the drag holds every swatch");
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    index::counts::take();
    let scans = vectorcraft_doc::swatches::swatch_scans();
    let kept = dnd::follow(&mut app, held);
    let (lookups, builds) = index::counts::take();
    let work = lookups + vectorcraft_doc::swatches::swatch_scans() - scans;
    assert_eq!(builds, 0, "an edit of the art alone builds no index during the drag check");
    assert_eq!(kept, names, "an edit of the art keeps every row");
    work
}

/// Checking a drag of every swatch from the list, as the panel does on every pass and after every command, does name
/// lookup work in proportion to the swatch count: twice the swatches, at most twice the work.
#[test]
fn a_drag_check_looks_up_names_in_proportion_to_the_swatch_count() {
    let small = lookups_in_a_drag_check(200);
    let large = lookups_in_a_drag_check(400);
    assert!(small > 0, "the check looks names up");
    assert!(large <= 2 * small, "name lookup work in one drag check: {small} with 200 swatches, {large} with 400");
}

/// Starting a one-row drag after a swatch edit uses the panel's index and checks the undo state without building an index.
#[test]
fn a_one_row_drag_after_a_swatch_edit_builds_no_name_index() {
    let mut app = crowded(200);
    app.run("swatch.new", json!({"name": "Fresh", "color": "#336699"})).unwrap();
    index_of(&app);
    index::counts::take();
    let drag = rows_drag(&app, "Ink 0", &["Ink 0"]);
    assert_eq!(index::counts::take().1, 0, "starting a one-row drag builds no index after a swatch edit");
    let PanelDrag::Paint { rows: Some(held), .. } = &drag else { panic!("a rows drag") };
    assert_eq!(dnd::follow(&mut app, held), ["Ink 0"], "the drag holds its row");
}

/// The name lookup work of the drags of each swatch of [`crowded`]`(n)` alone, as the Swatch Strip builds them, after an
/// edit of the swatches: the state before the edit has other swatch lists.
fn lookups_in_single_drags(n: usize) -> usize {
    let mut app = crowded(n);
    app.run("swatch.new", json!({"name": "Fresh", "color": "#336699"})).unwrap();
    let names: Vec<String> = doc(&app).swatches_iter().map(|s| s.name.clone()).collect();
    let index = index_of(&app);
    index::counts::take();
    let scans = vectorcraft_doc::swatches::swatch_scans();
    let start = DragStart::of(app.session.active().unwrap(), index).for_many();
    let drags: Vec<PanelDrag> = names.iter().map(|name| start.swatch(name)).collect();
    let (lookups, builds) = index::counts::take();
    let work = lookups + vectorcraft_doc::swatches::swatch_scans() - scans;
    let single = rows_drag(&app, "Ink 0", &["Ink 0"]);
    assert!(drags.contains(&single), "each drag is the one its row starts");
    assert_eq!(builds, 1, "only the state before the edit is indexed, and once");
    work
}

/// Building the drags of every swatch does name lookup work in proportion to the swatch count: twice the swatches, at
/// most twice the work.
#[test]
fn single_swatch_drags_look_up_names_in_proportion_to_the_swatch_count() {
    let small = lookups_in_single_drags(200);
    let large = lookups_in_single_drags(400);
    assert!(small > 0, "the drags look names up");
    assert!(large <= 2 * small, "name lookup work of the drags: {small} with 200 swatches, {large} with 400");
}

/// Highlighting a selection looks each selected name up once in the index, however many color groups the document
/// holds, and lights every selected name.
#[test]
fn highlighting_looks_each_selected_name_up_once() {
    for n in [200, 400] {
        let app = crowded(n);
        let sel = selected(&app);
        let st = app.session.active().unwrap();
        let index = index_of(&app);
        index::counts::take();
        let lit = highlighted(&st.doc, &index, &sel);
        assert_eq!(index::counts::take().0, sel.len(), "index lookups to highlight {} selected names", sel.len());
        assert_eq!(lit.len(), sel.len(), "every selected name is lit");
    }
}

/// Passes at one revision of the document build no index; after a swatch edit the panel builds one that finds the new
/// swatch, the passes that follow build none, and an edit of the art alone builds none.
#[test]
fn passes_at_one_document_revision_build_no_name_index() {
    let mut panel = Panel::new(crowded(40), show);
    index::counts::take();
    hovered(&mut panel);
    hovered(&mut panel);
    assert_eq!(index::counts::take().1, 0, "no index build at the same revision");
    panel.app().run("swatch.new", json!({"name": "Fresh", "color": "#336699"})).unwrap();
    select_rows(&mut panel.app(), &["Fresh"]);
    hovered(&mut panel);
    assert_eq!(index::counts::take().1, 1, "the edit builds one index");
    hovered(&mut panel);
    hovered(&mut panel);
    assert_eq!(index::counts::take().1, 0, "no index build at the new revision once a pass built it");
    assert_eq!(selected(&panel.app()), ["Fresh"]);
    panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    hovered(&mut panel);
    assert_eq!(index::counts::take().1, 0, "an edit of the art alone builds no index");
}

/// The menu states, which are worked out while the panel is closed too, build one index per version of the swatch
/// lists, and none without a selection.
#[test]
fn menu_states_of_a_closed_panel_build_one_name_index_per_revision() {
    let mut app = crowded(40);
    let mut states = craft::ui::runtime::commands::CommandStates::new();
    index::counts::take();
    menu_states(&app, &mut states);
    menu_states(&app, &mut states);
    assert_eq!(index::counts::take().1, 1, "one index build at one revision");
    app.run("swatch.new", json!({"name": "Fresh", "color": "#336699"})).unwrap();
    menu_states(&app, &mut states);
    menu_states(&app, &mut states);
    assert_eq!(index::counts::take().1, 1, "one index build at the new revision");
    let mut idle = crowded(40);
    idle.ui.swatches_panel.state.selection = Selection::new(vec![], None, None);
    index::counts::take();
    menu_states(&idle, &mut states);
    assert_eq!(index::counts::take().1, 0, "no index build without a selection");
}

/// Every name of `app`'s document, a few it does not hold and Registration, as the index and the document find them.
fn check_index(app: &VectorcraftApp) {
    let st = app.session.active().unwrap();
    let d = &st.doc;
    let index = SwatchIndex::new(d);
    let names = d.swatches_iter().map(|s| s.name.as_str()).chain(d.swatch_groups.iter().map(|g| g.name.as_str()));
    for name in names.chain(["Missing", REGISTRATION, "", "twin"]) {
        let at = |s: Option<&Swatch>| s.map(|s| s as *const Swatch);
        assert_eq!(at(index.swatch(d, name)), at(d.swatch(name)), "the swatch named {name:?}");
        assert_eq!(index.name_taken(d, name), d.swatch_name_taken(name), "whether {name:?} is taken");
        let groups = |found: Vec<&SwatchGroup>| found.into_iter().map(|g| g as *const SwatchGroup).collect::<Vec<_>>();
        let want = groups(d.swatch_groups.iter().filter(|g| g.name == name).collect());
        assert_eq!(groups(index.groups(d, name).collect()), want, "the color groups named {name:?}");
    }
}

/// A swatch `name` of color `hex`.
fn named(name: &str, hex: &str) -> Swatch {
    Swatch { name: name.into(), paint: Paint::solid(Color::from_hex(hex).unwrap()), global: true, spot: false }
}

/// A name that two swatches hold finds the first, as the document finds it, and groups of one name are all found; a
/// rename of the first leaves the name to the second.
#[test]
fn repeated_names_find_what_the_document_finds() {
    let mut app = app();
    {
        let d = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        d.swatches.push(named("Twin", "#aa0000"));
        d.swatch_groups.push(SwatchGroup { name: "Pair".into(), swatches: vec![named("Twin", "#0000aa"), named("Solo", "#00aa00")] });
        d.swatch_groups.push(SwatchGroup { name: "Pair".into(), swatches: vec![] });
    }
    check_index(&app);
    app.run("swatch.edit", json!({"name": "Twin", "newName": "Once"})).unwrap();
    check_index(&app);
    let index = index_of(&app);
    let d = &app.session.active().unwrap().doc;
    assert_eq!(index.swatch(d, "Twin").and_then(|s| s.paint.color()), Color::from_hex("#0000aa"), "the grouped Twin is left");
}

/// The panel lights the swatches of a selected group and deletes what it deleted before; after a rename at a new
/// revision, the selection holds the new name in place of the old one and the index finds it.
#[test]
fn the_selection_and_the_index_follow_a_rename() {
    let mut app = app();
    {
        let d = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        d.swatch_groups.push(SwatchGroup { name: "Pair".into(), swatches: vec![named("Deep Sea", "#0000aa"), named("Solo", "#00aa00")] });
    }
    select_rows(&mut app, &["Pair", "Solo"]);
    let mut panel = Panel::new(app, show);
    assert_eq!(selected(&panel.app()), ["Pair", "Solo"]);
    let (lit, kinds) = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        let index = index_of(&app);
        (highlighted(&st.doc, &index, &["Pair".into()]), deletable(&app, &["Pair".into(), "Deep Sea".into(), "[None]".into()]))
    };
    assert_eq!(lit, BTreeSet::from(["Pair".into(), "Deep Sea".into(), "Solo".into()]), "a selected group lights its swatches");
    assert_eq!(kinds, ["Pair", "Deep Sea"]);
    panel.app().run("swatch.edit", json!({"name": "Solo", "newName": "Renamed"})).unwrap();
    hovered(&mut panel);
    assert_eq!(selected(&panel.app()), ["Pair", "Renamed"], "the renamed swatch stays selected");
    check_index(&panel.app());
    let app = panel.app();
    let index = index_of(&app);
    let d = &app.session.active().unwrap().doc;
    assert!(index.swatch(d, "Solo").is_none() && index.swatch(d, "Renamed").is_some(), "the index follows the rename");
}
