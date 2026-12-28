//! Unit Converter's state and commands: a typed length that shows in every unit replaces the
//! length, From Selection reads the selection's size, Apply sets the side picked as one undo step
//! and adds none when nothing changes, Copy writes the value with or without its unit, and the
//! panel says when the length shown is an estimate.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
use serde_json::json;
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Symbol, Unit};
use vectorcraft_engine::Session;

use super::{Converter, NARROW_PANEL, Side, apply, document_now, from_selection, show};
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// An app with a selected 72 × 36 pt rectangle.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 36})).unwrap();
    app
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The selection's width and height.
fn size(app: &mut VectorcraftApp) -> (f64, f64) {
    let r = app.run("addon.units.selectionSize", json!({})).unwrap();
    (r["width"]["points"].as_f64().unwrap(), r["height"]["points"].as_f64().unwrap())
}

/// A readable length replaces the length; one too large for some unit (Q and Ha) leaves it.
#[test]
fn a_typed_length_that_shows_in_every_unit_replaces_the_length() {
    let mut st = Converter::default();
    st.typed(Some(36.0));
    assert_eq!(st.points, Some(36.0));
    // 1.7e308 pt is finite in points but not in Q and Ha.
    st.typed(Some(1.7e308));
    assert_eq!(st.points, Some(36.0), "too large to show in every unit");
    st.typed(None);
    assert_eq!(st.points, Some(36.0), "a cleared field leaves the length");
}

#[test]
fn picking_a_side_shows_that_side_of_the_size_read() {
    let mut st = Converter { size: Some((72.0, 36.0)), ..Converter::default() };
    st.pick(Side::Height);
    assert_eq!((st.side, st.points), (Side::Height, Some(36.0)));
    st.pick(Side::Width);
    assert_eq!(st.points, Some(72.0));
    // A length typed after From Selection replaces the side shown, and picking the other side and
    // back keeps it.
    st.set(100.0);
    st.pick(Side::Height);
    assert_eq!(st.points, Some(36.0));
    st.pick(Side::Width);
    assert_eq!((st.points, st.size), (Some(100.0), Some((100.0, 36.0))));
    // Before From Selection a side keeps the length typed.
    let mut st = Converter::default();
    st.set(5.0);
    st.pick(Side::Height);
    assert_eq!((st.points, st.size), (Some(5.0), None));
}

#[test]
fn copy_writes_the_value_with_or_without_its_unit() {
    let mut st = Converter { points: Some(72.0), ..Converter::default() };
    assert_eq!(st.copied(Unit::Inches).as_deref(), Some("1"));
    st.with_units = true;
    assert_eq!(st.copied(Unit::Inches).as_deref(), Some("1 in"));
    assert_eq!(st.copied(Unit::Millimeters), Some(Unit::Millimeters.format(72.0)));
    assert_eq!(Converter::default().copied(Unit::Points), None, "nothing to copy before a length");
}

/// A field keeps its focus and draft when the panel becomes too narrow for two columns.
#[test]
fn a_field_keeps_the_focus_when_the_panel_becomes_narrow() {
    let mut panel = Panel::new(app(), show);
    panel.room(egui::vec2(NARROW_PANEL + 20.0, 1600.0)).frame();
    panel.focus_role("Picas", craft::ui::contract::Role::SPIN_BUTTON);
    let focused = panel.ctx().memory(|memory| memory.focused()).expect("a field has the focus");
    // NumberField applies arithmetic expressions only on commit.
    panel.type_text("2*3");
    panel.room(egui::vec2(NARROW_PANEL - 20.0, 1600.0)).frame();
    panel.frame();
    assert_eq!(panel.ctx().memory(|memory| memory.focused()), Some(focused));
    assert_eq!(panel.app().addon_panels.units.points, None);
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    let points = panel.app().addon_panels.units.points;
    assert!(points.is_some_and(|points| near(points, 72.0)), "{points:?}");
}

/// In a narrow panel, a field's copy button puts its own unit's value on the clipboard. A copy the clipboard refuses
/// shows its error in the status line.
#[test]
fn a_fields_copy_button_copies_the_value_of_its_unit() {
    let refusing = crate::Services { clipboard: Some(Box::new(crate::tests_sysclip::write_refusing_clipboard("Older words"))), ..Default::default() };
    for (services, copied) in [(crate::tests_sysclip::fake_clipboard_services(), Some("6")), (refusing, None)] {
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(NARROW_PANEL - 20.0, 1600.0)).frame();
        panel.app().addon_panels.units.points = Some(72.0);
        panel.frame();
        panel.click("Copy Picas");
        let mut app = panel.app();
        match copied {
            Some(text) => assert_eq!(app.written_clipboard_text().as_deref(), Some(text)),
            None => assert_ne!(app.ui.status, "", "the refused copy shows its error"),
        }
    }
}

/// Apply `st` with the Transform panel's shared reference point at `reference`.
fn apply_at(app: &mut VectorcraftApp, st: &Converter, reference: usize) {
    try_apply_at(app, st, reference).unwrap();
}

/// [`apply_at`], with its result.
fn try_apply_at(app: &mut VectorcraftApp, st: &Converter, reference: usize) -> Result<(), String> {
    app.ui.transform_panel.reference_point = reference;
    apply(app, st)
}

/// The selection's bounding box.
fn bounds(app: &mut VectorcraftApp) -> craft_geom::Rect {
    app.selection_box().unwrap().rect
}

#[test]
fn from_selection_reads_the_size_and_apply_sets_the_side_picked() {
    let mut app = app();
    let mut st = Converter::default();
    from_selection(&mut app, &mut st).unwrap();
    assert_eq!((st.size, st.points), (Some((72.0, 36.0)), Some(72.0)));
    st.pick(Side::Height);
    assert_eq!(st.points, Some(36.0));
    // Apply: 1 in high, from the centre, as one undo step.
    let steps = undo_steps(&app);
    st.points = Some(72.0);
    apply_at(&mut app, &st, 4);
    let (w, h) = size(&mut app);
    assert!(near(w, 72.0) && near(h, 72.0), "{w} × {h}");
    assert_eq!(undo_steps(&app), steps + 1);
    // The same length again changes nothing and adds no step.
    apply_at(&mut app, &st, 4);
    assert_eq!(undo_steps(&app), steps + 1);
    // Without a length Apply does nothing.
    apply_at(&mut app, &Converter::default(), 4);
    assert_eq!(undo_steps(&app), steps + 1);
    // Width, kept at the left edge (reference 3).
    let x0 = bounds(&mut app).x0;
    let st = Converter { points: Some(144.0), side: Side::Width, ..Converter::default() };
    apply_at(&mut app, &st, 3);
    let b = bounds(&mut app);
    assert!(near(b.width(), 144.0) && near(b.x0, x0), "{b:?}");
    assert_eq!(undo_steps(&app), steps + 2);
}

/// Apply follows the Transform panel's W and H fields: Constrain Width and Height Proportions
/// scales the other side too, and Transform Pattern Only leaves the object's size alone.
#[test]
fn apply_follows_the_transform_panels_proportions_and_pattern_choice() {
    let mut app = app();
    app.run("prefs.set", json!({"key": "constrainProportions", "value": true})).unwrap();
    apply_at(&mut app, &Converter { points: Some(144.0), side: Side::Width, ..Converter::default() }, 4);
    let (w, h) = size(&mut app);
    assert!(near(w, 144.0) && near(h, 72.0), "{w} × {h}");
    app.run("prefs.set", json!({"key": "constrainProportions", "value": false})).unwrap();
    app.run("prefs.set", json!({"key": "transformPanelPatterns", "value": "pattern"})).unwrap();
    // The object has no pattern to transform: whether the command reports that or not, the
    // object keeps its size.
    let _ = try_apply_at(&mut app, &Converter { points: Some(10.0), side: Side::Width, ..Converter::default() }, 4);
    let (w, h) = size(&mut app);
    assert!(near(w, 144.0) && near(h, 72.0), "the object keeps its size: {w} × {h}");
    app.run("prefs.set", json!({"key": "transformPanelPatterns", "value": "both"})).unwrap();
    apply_at(&mut app, &Converter { points: Some(10.0), side: Side::Width, ..Converter::default() }, 4);
    assert!(near(size(&mut app).0, 10.0));
}

/// With Use Registration Point for Symbol on and one symbol instance selected, Apply keeps the
/// symbol's registration point (here its top-left corner) in place, as the Transform panel does,
/// instead of the shared reference point (the centre).
#[test]
fn apply_keeps_a_symbol_instances_registration_point() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("prefs.set", json!({"key": "useRegistrationPointForSymbol", "value": true})).unwrap();
    apply_at(&mut app, &Converter { points: Some(160.0), side: Side::Width, ..Converter::default() }, 4);
    assert_eq!(bounds(&mut app), craft_geom::Rect::new(100.0, 50.0, 260.0, 90.0));
}

/// The size From Selection read belongs to the selection it was read from: after the selection
/// changes, picking a side keeps the length shown instead of showing the old object's side, and
/// Apply sets that length.
#[test]
fn a_size_read_from_another_selection_is_dropped() {
    let mut app = app();
    let mut st = Converter::default();
    from_selection(&mut app, &mut st).unwrap();
    app.addon_panels.units = st;
    // Nothing changed: the size stays.
    let now = document_now(&app);
    app.addon_panels.units.follow(now);
    assert_eq!(app.addon_panels.units.size, Some((72.0, 36.0)));
    // Another object selected.
    app.run("shape.rectangle", json!({"x": 200, "y": 100, "width": 20, "height": 50})).unwrap();
    let now = document_now(&app);
    app.addon_panels.units.follow(now);
    let mut st = app.addon_panels.units.clone();
    assert_eq!((st.size, st.points), (None, Some(72.0)), "{st:?}");
    st.pick(Side::Height);
    assert_eq!(st.points, Some(72.0), "not the first object's height");
    apply_at(&mut app, &st, 4);
    let (w, h) = size(&mut app);
    assert!(near(w, 20.0) && near(h, 72.0), "{w} × {h}");
    // So does a change to the document.
    let mut st = Converter::default();
    from_selection(&mut app, &mut st).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    st.follow(document_now(&app));
    assert_eq!(st.size, None);
    // And a change to how the selection is measured (Use Preview Bounds), which leaves the
    // document as it is.
    let mut st = Converter::default();
    from_selection(&mut app, &mut st).unwrap();
    st.follow(document_now(&app));
    assert!(st.size.is_some());
    app.run("prefs.set", json!({"key": "usePreviewBounds", "value": true})).unwrap();
    st.follow(document_now(&app));
    assert_eq!(st.size, None);
}

#[test]
fn from_selection_with_nothing_selected_reports_it_and_keeps_the_length() {
    let mut app = app();
    app.run("select.none", json!({})).unwrap();
    let mut st = Converter { points: Some(10.0), estimate: Some(10.0), ..Converter::default() };
    assert!(from_selection(&mut app, &mut st).is_err());
    assert_eq!((st.points, st.approximate(), st.size), (Some(10.0), true, None), "a failed read leaves the length as it was");
}

/// A length typed over an estimate is exact, and only for the side it replaces; the estimate shown
/// stays marked after the size read is dropped.
#[test]
fn each_side_keeps_whether_it_is_an_estimate() {
    let mut st = Converter { size: Some((72.0, 36.0)), estimates: (Some(72.0), Some(36.0)), ..Converter::default() };
    assert!(!st.approximate(), "no length shown yet");
    st.pick(Side::Width);
    assert!(st.approximate());
    // A length refused: still the estimate, also when its edit ends.
    st.typed(Some(1.7e308));
    st.committed();
    assert!(st.approximate());
    // A draft that is canceled puts the estimate back.
    st.typed(Some(100.0));
    assert!(!st.approximate());
    st.typed(Some(72.0));
    st.canceled();
    assert!(st.approximate());
    // An edit that changed nothing keeps it.
    st.committed();
    assert!(st.approximate());
    // Once a length is kept, the same number as the estimate is a length of the user's own.
    st.typed(Some(100.0));
    st.committed();
    st.typed(Some(72.0));
    st.committed();
    assert!(!st.approximate());
    st.typed(Some(100.0));
    st.committed();
    st.pick(Side::Height);
    assert_eq!((st.points, st.approximate()), (Some(36.0), true));
    st.pick(Side::Width);
    assert_eq!((st.points, st.approximate()), (Some(100.0), false));
    st.pick(Side::Height);
    // The size was read at no document, so the active document drops it.
    let app = app();
    st.follow(document_now(&app));
    assert_eq!((st.size, st.points, st.approximate()), (None, Some(36.0), true), "another selection leaves the estimate shown");
    st.pick(Side::Width);
    assert!(st.approximate(), "the length shown is still the estimate");
    st.typed(Some(72.0));
    assert!(!st.approximate(), "a typed length, though the estimated width was as long");
}

/// The notice for an estimate.
const NOTICE: &str = "Bounds measurement reached its work limit. The length shown is approximate.";

/// An app whose panel shows the estimated width 72; the height, 36, is an estimate too.
fn app_with_a_marked_width() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app();
    let read_at = document_now(&app);
    let mut st = Converter { size: Some((72.0, 36.0)), estimates: (Some(72.0), Some(36.0)), read_at, ..Converter::default() };
    st.pick(Side::Width);
    app.addon_panels.units = st;
    app
}

/// Types 5 over the estimate in Points and leaves the edit under way.
fn type_over_the_estimate(p: &mut Panel) {
    p.frame();
    assert!(p.shows(NOTICE));
    p.click_role("Points", craft::ui::contract::Role::SPIN_BUTTON);
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("5");
    p.frame();
    assert_eq!(p.app().addon_panels.units.points, Some(5.0));
}

/// An edit that changes the estimate and then types its number again keeps an exact length, and the
/// notice goes when the edit ends. The other side is still an estimate.
#[test]
fn the_number_of_the_estimate_typed_again_in_one_edit_is_exact() {
    let mut p = Panel::new(app_with_a_marked_width(), show);
    type_over_the_estimate(&mut p);
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("72");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
    p.frame();
    assert_eq!(p.app().addon_panels.units.points, Some(72.0));
    assert!(!p.shows(NOTICE), "a typed length is exact");
    p.click("Height");
    p.frame();
    assert!(p.shows(NOTICE), "the height is still the estimate");
}

/// A field emptied and left blank gets the estimate back, and the notice with it.
#[test]
fn a_field_left_blank_keeps_the_estimate() {
    let mut p = Panel::new(app_with_a_marked_width(), show);
    type_over_the_estimate(&mut p);
    p.key(egui::Key::Backspace, egui::Modifiers::NONE);
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
    p.frame();
    assert_eq!(p.app().addon_panels.units.points, Some(72.0));
    assert!(p.shows(NOTICE), "nothing was entered");
}

/// An app with two objects: a selected group of turned symbol instances with more art than
/// measuring reads, and an 80 × 40 pt rectangle. Returns their ids.
fn app_with_estimated_size() -> (VectorcraftApp, u64, u64) {
    let mut doc = Document::new(400.0, 400.0);
    let corners = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let triangle = PathData::single(SubPath::polyline(&corners, true));
    // The clip limits how much geometry each placement measures; the work limit counts all of it.
    let art = (0..7_999).map(|_| Arc::new(Node::path(doc.alloc_id(), triangle.clone(), Appearance::default_art()))).collect();
    let art = Node::new(doc.alloc_id(), NodeKind::Group { children: art, clip: true });
    doc.symbols.push(Symbol { dynamic: false, name: "Triangles".into(), art: Arc::new(art) });
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    // Each size is measured on its own.
    let instances = (1..=2_001)
        .map(|i| {
            let xf = turn * Affine::scale(f64::from(i) / 2_001.0);
            Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangles".into(), xf }))
        })
        .collect();
    let group = Node::group(doc.alloc_id(), instances);
    let square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(200.0, 200.0, 280.0, 240.0)), Appearance::default_art());
    let (estimated, exact) = (group.id, square.id);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, group).unwrap();
    doc.insert(Some(layer), 1, square).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(doc, None);
    app.run("prefs.set", json!({"key": "usePreviewBounds", "value": false})).unwrap();
    app.run("select.set", json!({"ids": [estimated.0]})).unwrap();
    (app, estimated.0, exact.0)
}

/// The panel shows and announces that the size From Selection read is an estimate, also after
/// another object is selected, until a length is typed or an exact size is read.
#[test]
fn the_panel_says_when_the_length_shown_is_an_estimate() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (app, estimated, exact) = app_with_estimated_size();
    let mut p = Panel::new(app, show);
    assert!(!p.shows(NOTICE), "nothing read yet");
    p.click("From Selection");
    p.frame();
    assert!(p.app().addon_panels.units.points.is_some_and(|pt| pt > 0.0));
    assert!(p.is_live(NOTICE), "the estimate is announced");

    p.app().run("select.set", json!({"ids": [exact]})).unwrap();
    p.frame();
    assert!(p.shows(NOTICE), "the fields still show the estimate");
    p.click("From Selection");
    p.frame();
    assert_eq!(p.app().addon_panels.units.points, Some(80.0));
    assert!(!p.shows(NOTICE), "an exact size");

    p.app().run("select.set", json!({"ids": [estimated]})).unwrap();
    p.click("From Selection");
    p.frame();
    assert!(p.shows(NOTICE));
    // Escape puts the estimate back, in a field of another unit too.
    let read = p.app().addon_panels.units.points;
    p.click_role("Millimeters", craft::ui::contract::Role::SPIN_BUTTON);
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("5");
    p.frame();
    assert_ne!(p.app().addon_panels.units.points, read, "the typing shows in the other fields");
    assert!(!p.shows(NOTICE));
    p.key(egui::Key::Escape, egui::Modifiers::NONE);
    p.frame();
    assert_eq!(p.app().addon_panels.units.points, read);
    assert!(p.shows(NOTICE), "the estimate is back");
    p.type_into("Points", "50");
    p.frame();
    assert_eq!(p.app().addon_panels.units.points, Some(50.0));
    assert!(!p.shows(NOTICE), "a typed length is exact");
    p.click("Height");
    p.frame();
    assert!(p.shows(NOTICE), "the height is still the estimate");
}
