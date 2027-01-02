use vectorcraft_doc::Unit;

use super::*;
use crate::panels::tests_units::{cancel_dialog, confirm_dialog, set_dialog_field};
use crate::tests::panel_harness::Panel;

include!("../../tests/support/panels/transform/tests.rs");

/// The Control bar's X, Y, W and H.
fn bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    object_bar_fields(app, ui, panel_groups());
}

/// The Control bar's X, Y, W and H for the active artboard.
fn bar_artboard(app: &mut VectorcraftApp, ui: &mut Ui) {
    if let Some((i, r)) = tool_artboard(app) {
        artboard_bar_fields(app, ui, i, r);
    }
}

/// The state of panel-menu row `id`, as the panel menus' states give it.
fn row_state(app: &VectorcraftApp, id: &str) -> Option<CommandState> {
    let mut states = CommandStates::new();
    crate::panels::panel_menu_states(app, &mut states);
    states.get(&CommandRef::new(id)).cloned()
}

/// The check of panel-menu row `id`.
fn checked(app: &VectorcraftApp, id: &str) -> Option<bool> {
    row_state(app, id)?.is_checked()
}

/// Whether panel-menu row `id` is on.
fn enabled(app: &VectorcraftApp, id: &str) -> bool {
    row_state(app, id).is_some_and(|s| s.is_enabled())
}

#[test]
fn use_preview_bounds_shows_the_visual_size_and_checks_the_align_flyout() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    app.run("stroke.set", json!({"weight": 10})).unwrap();
    let mut p = panel(app);
    assert_eq!(p.value("Width"), Some(pt(100.0)));
    assert_ne!(checked(&p.app(), "ui.align.usePreviewBounds"), Some(true));
    p.app().run("ui.align.usePreviewBounds", json!({})).unwrap();
    p.frame();
    assert_eq!((p.value("Width"), p.value("Height")), (Some(pt(110.0)), Some(pt(60.0))));
    assert_eq!(checked(&p.app(), "ui.align.usePreviewBounds"), Some(true));
}

/// Measure Type by Glyph Bounds is checked while `typeGlyphBounds` is on, and the bounding box of
/// selected point type then measures its glyphs without a change to the document.
#[test]
fn measure_type_by_glyph_bounds_is_checked_and_resizes_the_box() {
    let mut app = new_app();
    app.run("text.create", json!({"x": 20, "y": 200, "size": 100, "text": "Hg"})).unwrap();
    assert_ne!(checked(&app, "ui.transform.typeGlyphBounds"), Some(true));
    let em = app.selection_box().unwrap().rect;
    let revision = app.session.active().unwrap().revision;
    set_pref(&mut app, "typeGlyphBounds", true);
    assert!(app.session.prefs.type_glyph_bounds);
    assert_eq!(checked(&app, "ui.transform.typeGlyphBounds"), Some(true));
    assert_eq!(app.session.active().unwrap().revision, revision);
    let glyphs = app.selection_box().unwrap().rect;
    assert!(glyphs.height() < em.height() - 10.0, "{glyphs:?} inside {em:?}");
    set_pref(&mut app, "typeGlyphBounds", false);
    assert_eq!(app.selection_box().unwrap().rect, em);
}

/// With the Corner Tool active and its Use Last Corner Radius on, a radius or kind set on a live
/// rectangle, linked or per corner, on a live polygon or in the Corners pop-up becomes the tool's.
/// An edit canceled with Escape does not.
#[test]
fn the_corner_tool_takes_over_the_corner_values_set_in_the_panels() {
    use craft::ui::contract::Role;
    use craft_geom::shapes::CornerKind;
    use egui::{Key, Modifiers};
    let options = |p: &Panel| p.app().session.tool_options_of("cornerTool");
    let radius = |p: &Panel| options(p)["radius"].as_f64().unwrap();
    let pick_kind = |p: &mut Panel, menu: &str| {
        p.click_role(menu, Role::COMBO_BOX);
        p.key(Key::ArrowDown, Modifiers::NONE);
        p.key(Key::Enter, Modifiers::NONE);
    };
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 5})).unwrap();
    set_pref(&mut app, "singleCornerRadius", true);
    corner_tool_with_last_radius(&mut app, true);
    let mut p = panel(app);
    p.type_into("Corner Radius", "12");
    assert_eq!(radius(&p), 12.0, "the linked field");
    p.click_role("Corner Radius", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.key(Key::Escape, Modifiers::NONE);
    p.frame();
    assert_eq!(radius(&p), 12.0, "a canceled edit");
    pick_kind(&mut p, "Corner");
    assert_eq!(options(&p)["kind"], json!(CornerKind::ALL[1]), "the linked menu");

    set_pref(&mut p.app(), "singleCornerRadius", false);
    p.frame();
    p.type_into("Top Left", "7");
    assert_eq!(radius(&p), 7.0, "one corner's field");

    p.app().run("tool.setOption", json!({"tool": "cornerTool", "key": "kind", "value": CornerKind::ALL[0]})).unwrap();
    p.app().run("shape.polygon", json!({"cx": 250, "cy": 150, "radius": 60, "sides": 5})).unwrap();
    p.frame();
    p.type_into("Corner Radius", "9");
    pick_kind(&mut p, "Corner");
    assert_eq!((radius(&p), options(&p)["kind"].clone()), (9.0, json!(CornerKind::ALL[1])), "a polygon's rows");

    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80})).unwrap();
    corner_tool_with_last_radius(&mut app, true);
    let mut p = Panel::new(app, crate::panels::corners_link);
    p.click("Corners");
    p.click("Chamfer");
    p.type_into("Radius", "11");
    assert_eq!((radius(&p), options(&p)["kind"].clone()), (11.0, json!(CornerKind::Chamfer)), "the pop-up");
}

/// A radius typed and not yet entered stays on the corners when another field's step settles it, so
/// the Corner Tool takes it over then; the typed field's own end later does not bring it back.
#[test]
fn the_corner_tool_takes_over_a_radius_another_edit_settles() {
    use craft::behavior::{EditEvent, GestureId, Mixed};
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80})).unwrap();
    corner_tool_with_last_radius(&mut app, true);
    let radius = |app: &VectorcraftApp| app.session.tool_options_of("cornerTool")["radius"].as_f64().unwrap();
    let own = radius(&app);
    let picked = crate::panels::picked_corners(&app).unwrap();
    let typed = GestureId::new(1);
    let send = |app: &mut VectorcraftApp, event: EditEvent<Option<f64>>| {
        crate::panels::apply_corner_radius(app, &event, |app, r| crate::panels::set_picked_corners(app, &picked, json!({"radius": r})));
    };
    send(&mut app, EditEvent::begin(typed, Mixed::Same(Some(0.0)), "Radius".into(), None));
    send(&mut app, EditEvent::update(typed, Some(24.0)));
    assert_eq!(radius(&app), own, "still typing");
    crate::edits::settle_other_preview(&mut app, None);
    assert_eq!(radius(&app), 24.0, "settled");
    send(&mut app, EditEvent::set(Mixed::Same(Some(24.0)), Some(7.0), "Radius".into(), None));
    send(&mut app, EditEvent::commit(typed, Mixed::Same(Some(0.0)), Some(24.0)));
    assert_eq!(radius(&app), 7.0, "the later edit is the last one");

    let typing = |app: &mut VectorcraftApp, id: u64, r: f64| {
        send(app, EditEvent::begin(GestureId::new(id), Mixed::Same(Some(0.0)), "Radius".into(), None));
        send(app, EditEvent::update(GestureId::new(id), Some(r)));
    };
    typing(&mut app, 2, 13.0);
    crate::edits::end_removed(&mut app, &[GestureId::new(2)]);
    assert_eq!(radius(&app), 13.0, "the field went away");

    typing(&mut app, 3, 21.0);
    app.session.active_mut().unwrap().history_restores += 1;
    send(&mut app, EditEvent::cancel(GestureId::new(3), CancelReason::HostChanged, None));
    assert_eq!(radius(&app), 13.0, "an older state came back under the edit");

    // One more value typed in a field that a second field has settled leaves the second one's value.
    typing(&mut app, 4, 15.0);
    typing(&mut app, 5, 30.0);
    send(&mut app, EditEvent::update(GestureId::new(4), Some(151.0)));
    assert_eq!(radius(&app), 15.0, "the first field, settled");
    crate::edits::settle_other_preview(&mut app, None);
    assert_eq!(radius(&app), 30.0, "the second field, settled");
}

/// A press on the canvas comes before the end of the field it takes the focus from, so it settles
/// that field's edit: the press already uses the typed radius, a cut corner's radius that it loads
/// outlasts the field's end, and the edit stays one undo step. A field left blank puts its corner back
/// and leaves the tool nothing, with a press or without, as a canceled edit without a press does.
#[test]
fn a_canvas_press_settles_the_radius_still_being_typed() {
    use craft::behavior::{EditEvent, GestureId, Mixed};
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let radius = |app: &VectorcraftApp| app.session.tool_options_of("cornerTool")["radius"].as_f64().unwrap();
    let typed = GestureId::new(1);
    let send = |app: &mut VectorcraftApp, event: EditEvent<Option<f64>>| {
        crate::panels::apply_corner_radius(app, &event, |app, r| app.run("object.setLiveShape", json!({"corners": [2], "radius": r})).is_ok());
    };
    // The rectangle's top-left corner is cut to 8, and `values` are typed for another corner.
    let typing = |values: &[Option<f64>]| {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80})).unwrap();
        app.run("object.setLiveShape", json!({"corners": [0], "radius": 8})).unwrap();
        corner_tool_with_last_radius(&mut app, true);
        send(&mut app, EditEvent::begin(typed, Mixed::Same(Some(0.0)), "Radius".into(), None));
        for value in values {
            send(&mut app, EditEvent::update(typed, *value));
        }
        app
    };
    let own = radius(&typing(&[]));
    assert!(own != 8.0 && own != 24.0);
    let commit = |after| EditEvent::commit(typed, Mixed::Same(Some(0.0)), after);
    let cancel = || EditEvent::cancel(typed, CancelReason::Escape, None);
    let steps = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    // The radius of the corner the field is for.
    let corner = |app: &VectorcraftApp| vectorcraft_doc::LiveCorners::of(&first_selected(app).unwrap()).unwrap().drawn_radius(2);
    let base = steps(&typing(&[]));
    for (case, values, at, cmd, end, expected, left) in [
        ("the cut corner", vec![Some(24.0)], 58.0, false, commit(Some(24.0)), 8.0, 24.0),
        ("the cut corner, then a cancel", vec![Some(24.0)], 58.0, false, cancel(), 8.0, 24.0),
        ("empty canvas with Cmd held", vec![Some(24.0)], 400.0, true, commit(Some(24.0)), 24.0, 24.0),
        ("empty canvas, then a cancel", vec![Some(24.0)], 400.0, false, cancel(), 24.0, 24.0),
        ("the cut corner after a cleared field", vec![Some(24.0), None], 58.0, false, commit(None), 8.0, 0.0),
        ("empty canvas after a cleared field", vec![Some(24.0), None], 400.0, false, commit(None), own, 0.0),
    ] {
        let mut app = typing(&values);
        let mut down = PointerEvent::new(PointerKind::Down, at, at);
        down.mods = Mods { cmd, ..Mods::default() };
        crate::canvas::dispatch(&mut app, &down, Default::default());
        send(&mut app, end);
        // A field left blank puts its corner back, with no undo step.
        let kept = usize::from(left > 0.0);
        assert_eq!((radius(&app), corner(&app), steps(&app)), (expected, left, base + kept), "{case}");
    }

    for (case, values, end) in
        [("canceled without a press", vec![Some(24.0)], cancel()), ("left blank without a press", vec![Some(24.0), None], commit(None))]
    {
        let mut app = typing(&values);
        send(&mut app, end);
        assert_eq!((radius(&app), corner(&app), steps(&app)), (own, 0.0, base), "{case}");
    }

    // A whole click on a sharp corner before the cleared field ends cuts that corner alone.
    let mut app = typing(&[Some(24.0), None]);
    for kind in [PointerKind::Down, PointerKind::Up] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 170.0, 50.0), Default::default());
    }
    send(&mut app, commit(None));
    let clicked = vectorcraft_doc::LiveCorners::of(&first_selected(&app).unwrap()).unwrap().drawn_radius(1);
    assert_eq!((clicked, corner(&app), steps(&app)), (own, 0.0, base + 1), "a click while blank");

    // Another edit that settles a cleared field keeps the radius on the corner, so the tool takes it.
    let mut app = typing(&[Some(24.0), None]);
    crate::edits::settle_other_preview(&mut app, None);
    send(&mut app, commit(None));
    assert_eq!((radius(&app), corner(&app), steps(&app)), (24.0, 24.0, base + 1), "settled while blank");
}

/// A run of the wheel over a corner kind select is still open at the press, so the tool already
/// cuts with the kind it left. With the option off the press leaves the run open.
#[test]
fn a_canvas_press_settles_the_corner_kind_still_being_picked() {
    use craft::behavior::{EditEvent, GestureId, Mixed};
    use craft_geom::shapes::CornerKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let picked = GestureId::new(1);
    for on in [true, false] {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80})).unwrap();
        app.run("object.setLiveShape", json!({"radius": 8})).unwrap();
        corner_tool_with_last_radius(&mut app, on);
        let own = app.session.tool_options_of("cornerTool")["kind"].clone();
        assert_ne!(own, json!(CornerKind::Chamfer));
        for event in [EditEvent::begin(picked, Mixed::Same(CornerKind::Round), "Corner".into(), None), EditEvent::update(picked, CornerKind::Chamfer)]
        {
            crate::panels::apply_corner_kind(&mut app, &event, |app, kind| app.run("object.setLiveShape", json!({"kind": kind})).is_ok());
        }
        crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 400.0, 400.0), Default::default());
        let expected = if on { json!(CornerKind::Chamfer) } else { own };
        assert_eq!(app.session.tool_options_of("cornerTool")["kind"], expected, "option {on}");
        assert_eq!(app.edit_scopes.contains_key(&picked), !on, "option {on}");
    }
}

/// An app with a live rectangle selected whose Corner Radius is linked.
fn linked_rectangle_app() -> VectorcraftApp {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 120, "height": 80, "radius": 10})).unwrap();
    set_pref(&mut app, "singleCornerRadius", true);
    app
}

/// An app with the Direct Selection tool chosen and corner 2 of a star selected.
fn star_corner_app() -> VectorcraftApp {
    let mut app = new_app();
    let star = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    app
}

/// A Corner select in a column of number fields is at least as wide as the Corner Radius field of its column: a live
/// rectangle's linked Corner and a live polygon's Corner, in the Transform panel and the Properties panel's Transform
/// section, and the Corner of a path's Direct-Selected corners in the Properties panel. Each still opens, and Enter
/// sets the kind highlighted in its list on the corner it reads.
#[test]
fn corner_selects_are_at_least_as_wide_as_the_corner_radius_field() {
    use craft::ui::contract::Role;
    use craft_geom::shapes::CornerKind;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::LiveCorners;
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    /// A case's name, the app it starts from, the panel it draws and the corner whose kind it reads.
    type Case = (&'static str, fn() -> VectorcraftApp, Draw, usize);
    let transform = show as Draw;
    let properties = crate::panels::properties::transform_section as Draw;
    let cases: [Case; 5] = [
        ("Transform panel, linked rectangle", linked_rectangle_app, transform, 0),
        ("Properties panel, linked rectangle", linked_rectangle_app, properties, 0),
        ("Transform panel, polygon", || polygon_app(6), transform, 0),
        ("Properties panel, polygon", || polygon_app(6), properties, 0),
        ("Properties panel, Direct-Selected corner", star_corner_app, crate::panels::properties::show, 2),
    ];
    for (case, app, draw, corner) in cases {
        let mut p = Panel::new(app(), draw);
        let select = p.rect_role("Corner", Role::COMBO_BOX);
        let field = p.rect_role("Corner Radius", Role::SPIN_BUTTON);
        assert!(
            select.width() >= field.width() - 0.5,
            "{case}: the Corner select is {} wide, the Corner Radius field {}",
            select.width(),
            field.width()
        );
        let kind = |p: &Panel| LiveCorners::of(&first_selected(&p.app()).unwrap()).unwrap().kind(corner);
        assert_eq!(kind(&p), CornerKind::ALL[0], "{case}");
        let undo = undo_depth(&p.app());
        p.click_role("Corner", Role::COMBO_BOX);
        p.key(Key::ArrowDown, Modifiers::NONE);
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(kind(&p), CornerKind::ALL[1], "{case}: Enter sets the highlighted kind");
        assert_eq!(undo_depth(&p.app()), undo + 1, "{case}: the kind is one undo step");
    }
}

/// Each Corner select paints the name of every corner kind whole, in English and in German: a live rectangle's linked
/// Corner and a live polygon's Corner, in the Transform panel and the Properties panel's Transform section, and the
/// Corner of a path's Direct-Selected corners in the Properties panel.
#[test]
fn corner_selects_paint_every_kind_whole() {
    use crate::i18n::LangExt as _;
    use craft::ui::contract::Role;
    use craft_geom::shapes::CornerKind;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::LiveCorners;
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    /// A case's name, the app it starts from, the panel it draws and the corner whose kind it reads.
    type Case = (&'static str, fn() -> VectorcraftApp, Draw, usize);
    let transform = show as Draw;
    let properties = crate::panels::properties::transform_section as Draw;
    let cases: [Case; 5] = [
        ("Transform panel, linked rectangle", linked_rectangle_app, transform, 0),
        ("Properties panel, linked rectangle", linked_rectangle_app, properties, 0),
        ("Transform panel, polygon", || polygon_app(6), transform, 0),
        ("Properties panel, polygon", || polygon_app(6), properties, 0),
        ("Properties panel, Direct-Selected corner", star_corner_app, crate::panels::properties::show, 2),
    ];
    let mut cut = Vec::new();
    for code in ["en", "de"] {
        let Some(lang) = crate::i18n::Lang::from_code(code) else { panic!("no {code} catalog") };
        crate::i18n::set_current(lang);
        let name = crate::i18n::t("Corner");
        for (case, app, draw, corner) in cases {
            let mut p = Panel::new(app(), draw);
            let kind = |p: &Panel| LiveCorners::of(&first_selected(&p.app()).unwrap()).unwrap().kind(corner);
            for (at, want) in CornerKind::ALL.iter().enumerate() {
                if at > 0 {
                    p.click_role(name, Role::COMBO_BOX);
                    p.key(Key::ArrowDown, Modifiers::NONE);
                    p.key(Key::Enter, Modifiers::NONE);
                }
                assert_eq!(kind(&p), *want, "{case}, {code}");
                let label = crate::i18n::t(crate::dialogs::corners::kind_label(*want));
                if p.elided(label) {
                    cut.push(format!("{case}, {code}: {label:?} in a select {} wide", p.rect_role(name, Role::COMBO_BOX).width()));
                }
            }
        }
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert!(cut.is_empty(), "cut short: {cut:#?}");
}

/// A corner kind set with no live rectangle selected leaves the selected polygon, the document and
/// its undo history as they are.
#[test]
fn a_rectangle_corner_kind_without_a_selected_rectangle_changes_nothing() {
    use craft_geom::shapes::CornerKind::Chamfer;
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.polygon", json!({"cx": 150, "cy": 150, "radius": 40, "sides": 6})).unwrap();
    let st = app.session.active().unwrap();
    let (before, steps) = (st.doc.clone(), st.history.undo.len());
    crate::panels::set_rectangle_kinds(&mut app, Chamfer, None);
    crate::panels::set_rectangle_kinds(&mut app, Chamfer, Some(2));
    let st = app.session.active().unwrap();
    assert!(st.doc == before, "the document changed");
    assert_eq!(st.history.undo.len(), steps);
}

/// A corner kind picked while a Shape Builder merge is computed on another thread applies the
/// merge first, and sets the kind on the live rectangles selected after it.
#[test]
fn a_rectangle_corner_kind_applies_a_merge_on_another_thread_first() {
    use craft_geom::shapes::CornerKind::Chamfer;
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let view = app.view_info();
    let at = |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
    app.session.tool_poll(view, true).unwrap();
    crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
    crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
    assert!(app.session.tool_editing());
    crate::panels::set_rectangle_kinds(&mut app, Chamfer, None);
    assert!(!app.session.tool_editing());
    let st = app.session.active().unwrap();
    let labels: Vec<_> = st.history.undo.iter().rev().take(2).map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["Live Shape", "Shape Builder"]);
    let kinds: Vec<_> = st
        .selection
        .objects
        .iter()
        .filter_map(|id| match &st.doc.node(*id)?.kind {
            NodeKind::Path { live: Some(l), .. } => match &**l {
                LiveShape::Rectangle { kinds, .. } => Some(*kinds),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(!kinds.is_empty() && kinds.iter().all(|k| *k == [Chamfer; 4]), "{kinds:?}");
}

/// #11163: in the Control bar's Transform popover each field's label stands beside its field and every field shows
/// whole inside the popover, with the Artboard tool (one artboard and two), with ruler guides selected, and with art
/// selected.
#[test]
fn the_transform_popover_shows_its_fields_whole_beside_their_labels() {
    use craft::ui::contract::Role;
    fn artboards(n: usize) -> VectorcraftApp {
        let mut app = new_app();
        for i in 1..n {
            app.run("artboard.new", json!({"x": 400.0 * i as f64, "y": 0, "width": 200, "height": 100})).unwrap();
        }
        app.run("tool.select", json!({"tool": "artboard"})).unwrap();
        app
    }
    fn guides() -> VectorcraftApp {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
        app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
        app.run("guide.select", json!({"indexes": [0, 1]})).unwrap();
        app
    }
    fn art() -> VectorcraftApp {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30})).unwrap();
        app
    }
    /// A view's name, the document that shows it, and its two fields by name with the label painted beside each.
    type Case = (&'static str, fn() -> VectorcraftApp, [(&'static str, &'static str); 2]);
    let cases: [Case; 4] = [
        ("one artboard", || artboards(1), [("Width", "W"), ("Height", "H")]),
        ("two artboards", || artboards(2), [("Width", "W"), ("Height", "H")]),
        ("guides", guides, [("X", "X"), ("Y", "Y")]),
        ("art", art, [("Width", "W"), ("Height", "H")]),
    ];
    for (view, make, fields) in cases {
        let mut p = Panel::new(make(), link);
        p.click("Transform");
        assert!(p.app().ui.transform_panel.popover, "{view}: the link opens the popover");
        let popover = p.rect_role("Transform", Role::DIALOG);
        let rects = fields.map(|(name, _)| p.rect_role(name, Role::SPIN_BUTTON));
        for ((name, label), field) in fields.into_iter().zip(rects) {
            assert!(popover.contains_rect(field), "{view}: {name} {field:?} shows whole inside the popover {popover:?}");
            let seen = p.seen_rect_role(name, Role::SPIN_BUTTON);
            assert_eq!(seen, Some(field), "{view}: no clip cuts {name} {field:?}");
            let labels: Vec<_> =
                p.painted(label).into_iter().zip(p.painted_clips(label)).filter(|(l, clip)| clip.contains_rect(*l)).map(|(l, _)| l).collect();
            assert!(
                labels.iter().any(|l| popover.contains_rect(*l) && field.y_range().contains(l.center().y) && l.right() <= field.left()),
                "{view}: the label {label} {labels:?} stands beside {name} {field:?}"
            );
        }
        assert!(!rects[0].intersects(rects[1]), "{view}: {} and {} do not overlap", fields[0].0, fields[1].0);
    }
}

/// The wheel over an unfocused Control bar field leaves the object or artboard unchanged.
#[test]
fn the_wheel_over_an_unfocused_control_bar_field_changes_nothing() {
    let mut object = new_app();
    object.run("shape.rectangle", json!({"x": 80, "y": 90, "width": 100, "height": 50})).unwrap();
    let mut artboard = new_app();
    artboard.run("tool.select", json!({"tool": "artboard"})).unwrap();
    for (app, draw, width) in [(object, bar as Draw, 100.0), (artboard, bar_artboard, 300.0)] {
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        p.frame();
        let depth = undo_depth(&p.app());
        let at = p.rect("Width").center();
        p.frame_with(vec![egui::Event::PointerMoved(at)]);
        p.wheel_on("Width", 2);
        p.end_wheel();
        assert_eq!(p.value("Width"), Some(pt(width)));
        assert_eq!(undo_depth(&p.app()), depth);
    }
}

/// An interaction that follows an artboard's X gesture with no frame between them counts from the live ruler origin.
#[test]
fn a_new_interaction_after_an_artboard_x_gesture_reads_the_live_origin() {
    let mut app = new_app();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    let zero = app.ruler_origin();
    let mut p = panel(app);
    let at = p.rect("X position").center();
    p.frame_with(vec![egui::Event::PointerMoved(at)]);
    p.wheel_on("X position", 2);

    let mut app = p.app();
    assert!(app.session.in_interaction());
    assert_eq!(artboard_zero(&app), zero);
    assert_ne!(app.ruler_origin(), zero);
    // Replace the interaction between frames so the panel never sees an idle pass.
    app.session.commit_interaction().unwrap();
    app.session.begin_interaction("Another edit").unwrap();
    assert_eq!(artboard_zero(&app), app.ruler_origin());
}

/// #1597: with only ruler guides selected the panel shows their X or Y, and nothing of the art.
#[test]
fn selected_guides_show_their_position() {
    let mut app = new_app();
    app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert_eq!(selected_guides(&app), Some((Some(120.0), None)));
    let mut p = panel(app);
    assert_eq!(p.value("X"), Some(pt(120.0)));
    assert!(p.enabled("X") && !p.enabled("Y"));
    p.app().run("guide.select", json!({"indexes": [0, 1]})).unwrap();
    p.frame();
    assert_eq!((p.value("X"), p.value("Y")), (Some(pt(120.0)), Some(pt(45.0))));
    // The field's edit: the vertical guide moves, the horizontal one stays.
    p.app().run("guide.move", json!({"dx": 30})).unwrap();
    assert_eq!(selected_guides(&p.app()), Some((Some(150.0), Some(45.0))));
    // Art selected with them: the art's box, as before.
    p.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30})).unwrap();
    assert_eq!(selected_guides(&p.app()), None);
}

/// With only ruler guides selected, the Transform panel and the Properties panel show a Rotate field at 0°. A typed
/// 30 turns the guide in one undo step to a ruler guide at 30°, still selected and running edge to edge, and the field
/// shows 0° again; a typed -30 turns it back level.
#[test]
fn a_selected_guide_turns_to_a_typed_angle() {
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        assert!(p.enabled("Rotate"), "{name}: a guide that can be edited can be turned");
        assert_eq!(degrees(&p, "Rotate"), Some(0.0), "{name}: a ruler guide stands at 0°");
        let depth = undo_depth(&p.app());
        p.type_into("Rotate", "360");
        assert_eq!(selected_guides(&p.app()), Some((None, Some(45.0))), "{name}: a whole turn leaves the selected guide in place");
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides().len(), 1, "{name}: the guide stays a ruler guide");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: a whole turn adds no undo step");
        p.type_into("Rotate", "30");
        assert_eq!(undo_depth(&p.app()), depth + 1, "{name}: one undo step");
        {
            let app = p.app();
            let st = app.session.active().unwrap();
            let [g] = &st.doc.ruler_guides()[..] else { panic!("{name}: the guide stays one ruler guide") };
            assert!(g.slant().is_some_and(|a| (a - 30.0).abs() < 1e-6), "{name}: the guide runs at 30°: {g:?}");
            assert!(st.selection.objects.is_empty() && st.selection.guides.len() == 1, "{name}: the guide stays selected");
            assert_eq!(st.doc.guide_span(g), None, "{name}: a canvas guide still runs edge to edge");
        }
        p.frame();
        assert_eq!(degrees(&p, "Rotate"), Some(0.0), "{name}: the field turns the guides by what is typed");
        assert_eq!(selected_guides(&p.app()), Some((None, None)), "{name}: an angled guide has no X or Y");
        p.type_into("Rotate", "-30");
        let app = p.app();
        let [g] = &app.session.active().unwrap().doc.ruler_guides()[..] else { panic!("{name}: one ruler guide") };
        assert!(!g.vertical && g.slant().is_none(), "{name}: typing -30 turns the guide level again: {g:?}");
    }
    // Transform Pattern Only leaves guides as they are, so the field is off; Transform Both turns them again.
    let mut app = new_app();
    app.run("guide.add", json!({"vertical": true, "pos": 60})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    app.run("ui.transform.patternOnly", json!({})).unwrap();
    let mut p = panel(app);
    assert!(p.shows("Rotate") && !p.enabled("Rotate"), "Transform Pattern Only turns no guide");
    p.app().run("ui.transform.both", json!({})).unwrap();
    p.frame();
    assert!(p.enabled("Rotate"), "Transform Both turns the guides");
}

/// Escape in a guide Rotate field drops its typed angle and leaves another interaction's preview running.
#[test]
fn canceling_a_guide_rotate_edit_keeps_another_preview_running() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        let depth = undo_depth(&p.app());
        p.click_role("Rotate", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("30");
        p.app().begin_interaction("Rotate").unwrap();
        p.app().session.preview("guide.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let position = selected_guides(&p.app());
        assert_ne!(position, Some((Some(100.0), None)), "{name}: the other interaction moves the guide");
        assert!(p.app().session.in_interaction(), "{name}: the other interaction is running");
        p.key(Key::Escape, Modifiers::NONE);
        assert!(p.app().session.in_interaction(), "{name}: Escape leaves the other interaction running");
        assert_eq!(selected_guides(&p.app()), position, "{name}: Escape preserves the other preview");
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides().len(), 1, "{name}: the guide stays a ruler guide");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: Escape adds no undo step");
        assert_eq!(degrees(&p, "Rotate"), Some(0.0), "{name}: Escape drops the typed angle");
    }
}

/// Enter in a guide Rotate field refuses its typed angle while another interaction is previewing.
#[test]
fn committing_a_guide_rotate_edit_keeps_another_preview_running() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        let depth = undo_depth(&p.app());
        p.click_role("Rotate", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("30");
        p.app().begin_interaction("Rotate").unwrap();
        p.app().session.preview("guide.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let position = selected_guides(&p.app());
        assert_ne!(position, Some((Some(100.0), None)), "{name}: the other interaction moves the guide");
        p.key(Key::Enter, Modifiers::NONE);
        assert!(p.app().session.in_interaction(), "{name}: Enter leaves the other interaction running");
        assert_eq!(selected_guides(&p.app()), position, "{name}: Enter preserves the other preview");
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides().len(), 1, "{name}: the guide stays a ruler guide");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: Enter adds no undo step");
        assert_eq!(p.app().ui.status, "Finish the active edit first.", "{name}: Enter shows the refusal");
    }
}

/// Undo and Redo drop an unfinished guide Rotate value even when the same guide is selected again.
#[test]
fn a_history_restore_during_a_guide_rotate_edit_drops_the_value() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, draw) in [("Transform", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", crate::panels::properties::show)] {
        let mut app = new_app();
        app.run("guide.add", json!({"vertical": false, "pos": 45})).unwrap();
        app.run("guide.select", json!({"indexes": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        let depth = undo_depth(&p.app());
        let position = selected_guides(&p.app());
        let guides = p.app().session.active().unwrap().selection.guides.clone();
        let restores = p.app().session.active().unwrap().history_restores;
        p.click_role("Rotate", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("30");
        p.app().run("edit.undo", json!({})).unwrap();
        p.app().run("edit.redo", json!({})).unwrap();
        assert!(p.app().session.active().unwrap().history_restores > restores, "{name}: history restores the document");
        assert_eq!(p.app().session.active().unwrap().selection.guides, guides, "{name}: the same guide is selected again");
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides().len(), 1, "{name}: the guide stays a ruler guide");
        assert_eq!(selected_guides(&p.app()), position, "{name}: the guide keeps its position");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
        assert_eq!(degrees(&p, "Rotate"), Some(0.0), "{name}: history drops the typed angle");
    }
}

/// A panel's drawing function.
type Draw = fn(&mut VectorcraftApp, &mut Ui);

/// The panel's and the Control bar's X, Y, W and H drawers, by name.
fn size_drawers() -> [(&'static str, Draw); 2] {
    [("Transform", show), ("Control bar", bar)]
}

/// Types an expression into W, which waits for Enter or blur before it applies.
fn type_width_draft(p: &mut Panel) {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    p.click_role("Width", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("50+10");
}

/// The width of object `id` in the active document, to a millionth of a point.
fn width_of(p: &Panel, id: vectorcraft_doc::NodeId) -> f64 {
    let width = p.app().session.active().unwrap().doc.bounds_of(&[id], false).unwrap().width();
    (width * 1e6).round() / 1e6
}

/// A W value typed for one selection and not yet committed does not apply to the next one, in the panel and the
/// Control bar: Enter after the selection changes leaves both objects as they were and adds no undo step. A value
/// typed for the new selection applies to it, and a value typed and committed for one selection applies to it.
#[test]
fn a_selection_change_during_a_size_edit_drops_the_value() {
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    for (name, draw) in size_drawers() {
        let mut app = new_app();
        let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let (a, b) = (rect(0), rect(150));
        app.run("select.set", json!({"ids": [a.0]})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        type_width_draft(&mut p);
        p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        let depth = undo_depth(&p.app());
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!((width_of(&p, a), width_of(&p, b)), (100.0, 100.0), "{name}: the dropped value resizes neither object");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
        p.type_into("Width", "110");
        assert_eq!((width_of(&p, a), width_of(&p, b)), (100.0, 110.0), "{name}: a value typed for the new selection applies to it");
        type_width_draft(&mut p);
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(width_of(&p, b), 60.0, "{name}: a value committed for the same selection applies");
    }
}

/// Adding a ruler guide to the selection drops a pending X value.
#[test]
fn adding_a_guide_during_a_position_edit_drops_the_value() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    for (name, draw) in size_drawers() {
        let mut app = new_app();
        let rect = app.run("shape.rectangle", json!({"x": 0, "y": 10, "width": 100, "height": 50})).unwrap();
        let id = NodeId(rect["id"].as_u64().unwrap());
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        let bounds = |p: &Panel| p.app().session.active().unwrap().doc.bounds_of(&[id], false).unwrap();
        let before = bounds(&p);
        p.click_role("X position", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("50+10");
        assert_eq!(bounds(&p), before, "{name}: the expression waits for Enter");
        let guide = p.app().run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
        p.frame();
        p.app().run("guide.select", json!({"indexes": [guide["index"]], "toggle": true})).unwrap();
        let depth = undo_depth(&p.app());
        {
            let app = p.app();
            let selection = &app.session.active().unwrap().selection;
            assert_eq!(selection.objects.as_slice(), &[id], "{name}: the rectangle stays selected");
            assert_eq!(selection.guides.len(), 1, "{name}: the guide joins the selection");
        }
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(bounds(&p), before, "{name}: the rectangle keeps its position");
        assert_eq!(p.app().session.active().unwrap().doc.ruler_guides()[0].pos, 120.0, "{name}: the guide keeps its position");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
    }
}

/// Selecting the whole symbol instance drops a pending W value typed for one of its parts.
#[test]
fn selecting_the_whole_symbol_during_a_size_edit_drops_the_value() {
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    for (name, draw) in size_drawers() {
        let mut app = new_app();
        let mut rect = |x| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let (a, b) = (rect(0), rect(150));
        let id = app.run("symbol.new", json!({"name": "Pair", "ids": [a, b], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
        app.run("symbol.instance.selectPart", json!({"id": id, "path": [0]})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        let width = width_of(&p, NodeId(id));
        type_width_draft(&mut p);
        assert!(p.app().session.active().unwrap().selection.symbol_part.is_some(), "{name}: a symbol part is selected");
        p.app().run("select.set", json!({"ids": [id]})).unwrap();
        let depth = undo_depth(&p.app());
        {
            let app = p.app();
            let selection = &app.session.active().unwrap().selection;
            assert_eq!(selection.objects.as_slice(), &[NodeId(id)], "{name}: the instance stays selected");
            assert!(selection.symbol_part.is_none(), "{name}: the whole instance is selected");
        }
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(width_of(&p, NodeId(id)), width, "{name}: the instance keeps its width");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
    }
}

/// A W value typed in one document and not yet committed does not apply to the next document brought to the front,
/// in the panel and the Control bar, even where that document's selection has the same size and node id.
#[test]
fn a_document_change_during_a_size_edit_drops_the_value() {
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    for (name, draw) in size_drawers() {
        let mut app = new_app();
        let rect = json!({"x": 0, "y": 10, "width": 100, "height": 50});
        let a = NodeId(app.run("shape.rectangle", rect.clone()).unwrap()["id"].as_u64().unwrap());
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        type_width_draft(&mut p);
        p.app().run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let b = NodeId(p.app().run("shape.rectangle", rect.clone()).unwrap()["id"].as_u64().unwrap());
        assert_eq!(a, b, "{name}: the second document's rectangle has the first one's node id");
        let depth = undo_depth(&p.app());
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(width_of(&p, b), 100.0, "{name}: the dropped value leaves the second document's rectangle");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
        p.type_into("Width", "110");
        assert_eq!(width_of(&p, b), 110.0, "{name}: a value typed in the second document applies to it");
    }
}

/// Dropping a pending W value whose preview ended leaves running the interaction another caller opened since.
#[test]
fn a_target_change_during_a_size_edit_keeps_another_preview_open() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, draw) in size_drawers() {
        let mut app = new_app();
        let rect = app.run("shape.rectangle", json!({"x": 0, "y": 10, "width": 100, "height": 50})).unwrap();
        app.run("select.set", json!({"ids": [rect["id"]]})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        p.click_role("Width", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("60");
        let depth = {
            let mut app = p.app();
            assert!(app.session.in_interaction(), "{name}: the typed number previews");
            app.session.cancel_interaction().unwrap();
            app.session.begin_interaction("Rotate").unwrap();
            app.session.preview("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
            let st = app.session.active_mut().unwrap();
            st.history_restores += 1;
            st.revision += 1;
            undo_depth(&app)
        };
        p.frame();
        assert!(p.app().session.in_interaction(), "{name}: the rotation preview stays open");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: dropping the value adds no undo step");
    }
}

/// With the Artboard tool, a W value typed for one artboard and not yet committed does not apply to another artboard,
/// in the panel and the Control bar, when the other artboard becomes active, a reorder puts it at the active number or
/// the artboard selection takes it in; a value typed for that artboard applies to it.
#[test]
fn an_artboard_change_during_a_size_edit_drops_the_value() {
    use egui::{Key, Modifiers};
    // How the other artboard comes under the fields, and its number afterward.
    let switches: [(&str, Value, usize); 2] =
        [("tool.setOption", json!({"tool": "artboard", "values": {"active": 1}}), 1), ("artboard.reorder", json!({"index": 0, "to": 1}), 0)];
    for (name, draw) in [("Transform", show as Draw), ("Control bar", bar_artboard)] {
        for (cmd, params, at) in &switches {
            let mut app = new_app();
            app.run("artboard.new", json!({"x": 400, "y": 0, "width": 300, "height": 300})).unwrap();
            app.run("tool.select", json!({"tool": "artboard"})).unwrap();
            app.run("tool.setOption", json!({"tool": "artboard", "values": {"active": 0}})).unwrap();
            let other = app.session.active().unwrap().doc.artboards[1].id;
            let mut p = Panel::new(app, draw);
            p.room(egui::vec2(1600.0, 400.0));
            let width = |p: &Panel, id: u32| p.app().session.active().unwrap().doc.artboards.iter().find(|a| a.id == id).unwrap().rect.width();
            type_width_draft(&mut p);
            let first = p.app().session.active().unwrap().doc.artboards[0].id;
            p.app().run(cmd, params.clone()).unwrap();
            let active = tool_artboard(&p.app()).map(|(i, _)| i);
            assert_eq!(active, Some(*at), "{name}, {cmd}: the active number");
            assert_eq!(p.app().session.active().unwrap().doc.artboards[*at].id, other, "{name}, {cmd}: the other artboard is active");
            let depth = undo_depth(&p.app());
            p.frame();
            p.key(Key::Enter, Modifiers::NONE);
            assert_eq!((width(&p, first), width(&p, other)), (300.0, 300.0), "{name}, {cmd}: the dropped value resizes neither artboard");
            assert_eq!(undo_depth(&p.app()), depth, "{name}, {cmd}: the dropped value adds no undo step");
            p.type_into("Width", "110");
            assert_eq!((width(&p, first), width(&p, other)), (300.0, 110.0), "{name}, {cmd}: a value typed for the active artboard applies to it");
        }
        // Selecting another artboard beside the active one adds it to the artboards a new size goes to.
        let mut app = new_app();
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 300, "height": 300})).unwrap();
        app.run("tool.select", json!({"tool": "artboard"})).unwrap();
        app.run("tool.setOption", json!({"tool": "artboard", "values": {"active": 0, "selected": [0]}})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        let widths = |p: &Panel| p.app().session.active().unwrap().doc.artboards.iter().map(|a| a.rect.width()).collect::<Vec<_>>();
        type_width_draft(&mut p);
        p.app().run("tool.setOption", json!({"tool": "artboard", "values": {"selected": [0, 1]}})).unwrap();
        assert_eq!(tool_artboard(&p.app()).map(|(i, _)| i), Some(0), "{name}: the first artboard stays active");
        let depth = undo_depth(&p.app());
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(widths(&p), [300.0, 300.0], "{name}: a wider artboard selection drops the value");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped value adds no undo step");
        p.type_into("Width", "110");
        assert_eq!(widths(&p), [110.0, 110.0], "{name}: a value typed for both artboards resizes both");
        // With both artboards selected at the same Y, Y moves the active one alone: a new active artboard drops it.
        let mut app = new_app();
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 300, "height": 300})).unwrap();
        app.run("tool.select", json!({"tool": "artboard"})).unwrap();
        app.run("tool.setOption", json!({"tool": "artboard", "values": {"active": 0, "selected": [0, 1]}})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 400.0));
        let tops = |p: &Panel| p.app().session.active().unwrap().doc.artboards.iter().map(|a| a.rect.y0).collect::<Vec<_>>();
        p.click_role("Y position", craft::ui::contract::Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("200+50");
        p.app().run("tool.setOption", json!({"tool": "artboard", "values": {"selected": [1, 0]}})).unwrap();
        assert_eq!(tool_artboard(&p.app()).map(|(i, _)| i), Some(1), "{name}: the second artboard is active");
        assert_eq!(crate::panels::artboards::tool_selection(&p.app(), 2), [0, 1], "{name}: both artboards stay selected");
        let depth = undo_depth(&p.app());
        p.frame();
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tops(&p), [0.0, 0.0], "{name}: a new active artboard drops the Y value");
        assert_eq!(undo_depth(&p.app()), depth, "{name}: the dropped Y value adds no undo step");
    }
}

/// The positions of the anchors of path `id` in the active document.
fn anchor_places(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> Vec<Point> {
    app.session.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect()
}

/// #14536: in the Transform panel, the Properties panel and the Control bar, W scales a level segment and H an upright
/// one about the reference point, in one undo step. The segment is a whole line, or a directly selected segment of a longer
/// path or its two anchors, and the path's other anchors stay. The field of the side the segment lacks changes nothing.
#[test]
fn the_size_fields_scale_a_straight_segment_along_the_side_it_has() {
    let properties: Draw = crate::panels::properties::transform_section;
    let places = size_drawers().into_iter().chain([("Properties", properties)]);
    let picks = ["line", "anchors", "segment"];
    let cases = places.flat_map(|place| picks.into_iter().flat_map(move |pick| [false, true].map(move |upright| (place, pick, upright))));
    for ((name, draw), pick, upright) in cases {
        for (refi, linked) in [(0, false), (4, true), (8, false)] {
            let case = format!("{name}, {pick}, upright {upright}, reference {refi}, linked {linked}");
            let mut app = new_app();
            set_pref(&mut app, "constrainProportions", linked);
            let (from, to) =
                if upright { (Point::new(150.0, 100.0), Point::new(150.0, 200.0)) } else { (Point::new(50.0, 100.0), Point::new(150.0, 100.0)) };
            let id = if pick == "line" {
                app.run("shape.line", json!({"x1": from.x, "y1": from.y, "x2": to.x, "y2": to.y})).unwrap()["id"].as_u64().unwrap()
            } else {
                let corners = [[50, 100], [150, 100], [150, 200], [30, 250]].map(|[x, y]| json!({"x": x, "y": y}));
                let id = app.run("path.create", json!({"anchors": corners, "closed": false})).unwrap()["id"].as_u64().unwrap();
                let first = usize::from(upright);
                if pick == "segment" {
                    app.run("select.segments", json!({"id": id, "segments": [[0, first]]})).unwrap();
                } else {
                    app.run("select.anchors", json!({"id": id, "anchors": [[0, first], [0, first + 1]]})).unwrap();
                }
                id
            };
            let id = vectorcraft_doc::NodeId(id);
            app.ui.transform_panel.reference_point = refi;
            let mut p = Panel::new(app, draw);
            // The Control bar spans the window.
            p.room(egui::vec2(1600.0, 600.0));
            let before = anchor_places(&p.app(), id);
            let depth = undo_depth(&p.app());
            let (field, lacking) = if upright { ("Height", "Width") } else { ("Width", "Height") };
            assert_eq!((p.value(field), p.value(lacking)), (Some(pt(100.0)), Some(pt(0.0))), "{case}");
            p.type_into(lacking, "40");
            assert_eq!(anchor_places(&p.app(), id), before, "{case}: {lacking} has nothing to scale");
            assert_eq!(undo_depth(&p.app()), depth, "{case}: {lacking} adds no undo step");
            p.type_into(field, "150");
            // The reference point's place along the segment.
            let at = [0.0, 0.5, 1.0][refi % 3];
            let kept = from.lerp(to, at);
            let want: Vec<Point> = before.iter().map(|p| if *p == from || *p == to { kept + (*p - kept) * 1.5 } else { *p }).collect();
            let got = anchor_places(&p.app(), id);
            assert!(got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| a.distance(*b) < 1e-6), "{case}: {got:?}, not {want:?}");
            assert_eq!(p.value(field), Some(pt(150.0)), "{case}");
            assert_eq!(undo_depth(&p.app()), depth + 1, "{case}: one undo step");
            p.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(anchor_places(&p.app(), id), before, "{case}: undo");
        }
    }
}

/// The Keep Bounding Box Square to the Page button beside the flips of the Transform and Properties panels
/// turns the preference on and off, follows a change made elsewhere, and leaves the art and the undo steps alone.
#[test]
fn the_square_box_button_shows_and_sets_the_preference() {
    let name = "Keep Bounding Box Square to the Page";
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::show] {
        let mut p = Panel::new(turned_triangle(30.0), draw);
        let state = |p: &Panel| {
            let app = p.app();
            let st = app.session.active().unwrap();
            (st.doc.clone(), st.history.undo.len())
        };
        let before = state(&p);
        assert!(!p.selected(name), "off by default");
        for on in [true, false] {
            p.click(name);
            p.frame();
            assert_eq!((p.app().session.prefs.bounding_box_stays_square, p.selected(name)), (on, on));
            let turned = p.app().selection_box().unwrap().angle;
            assert!((turned - if on { 0.0 } else { 30.0 }).abs() < 1e-6, "on {on}: the box stands at {turned}°");
        }
        set_pref(&mut p.app(), "boundingBoxStaysSquare", true);
        p.frame();
        assert!(p.selected(name), "it follows the preference");
        assert!(state(&p) == before, "no edit and no undo step");
    }
}

/// Without a key object, the Transform Each check box of the Transform and Properties panels shows off for two objects and
/// not for one, also while the preference is on. A click makes the topmost object the key object and turns the preference
/// on, and a recorded action plays both back. Turning it off keeps the key object.
#[test]
fn the_transform_each_check_box_makes_the_topmost_object_the_key() {
    use craft::behavior::Mixed;
    const BOX: &str = "Transform Each";
    let two = || {
        let mut app = new_app();
        let ids = [10, 60].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 30, "height": 10})).unwrap()["id"].clone());
        app.run("select.set", json!({ "ids": ids })).unwrap();
        (app, ids)
    };
    let key = |app: &VectorcraftApp| app.session.active().unwrap().selection.key.map(|id| json!(id.0));
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::show] {
        for preference in [false, true] {
            let (mut app, ids) = two();
            app.run("prefs.set", json!({"key": "transformKeyObjectEach", "value": preference})).unwrap();
            let steps = undo_depth(&app);
            let mut p = Panel::new(app, draw);
            p.frame();
            assert_eq!(p.toggled(BOX), Some(Mixed::Same(false)), "a drag acts on the whole selection, preference {preference}");
            let start = p.app().session.journal.len();
            p.click(BOX);
            p.frame();
            assert_eq!((key(&p.app()), p.toggled(BOX)), (Some(ids[1].clone()), Some(Mixed::Same(true))));
            assert!(p.app().session.prefs.transform_key_object_each);
            let recorded = p.app().session.journal_for_action(start);
            let expected = [("select.key".to_owned(), json!({"id": ids[1]})), ("object.transformEachByKey".to_owned(), json!({"on": true}))];
            assert_eq!(recorded, expected);

            let (mut played, _) = two();
            for (id, params) in recorded {
                played.replay(&id, params).unwrap();
            }
            assert_eq!((key(&played), played.session.prefs.transform_key_object_each), (Some(ids[1].clone()), true));

            p.click(BOX);
            p.frame();
            assert_eq!((key(&p.app()), p.toggled(BOX)), (Some(ids[1].clone()), Some(Mixed::Same(false))), "the key object stays");
            assert_eq!(undo_depth(&p.app()), steps, "no undo step");
            p.app().run("select.set", json!({"ids": [ids[0]]})).unwrap();
            p.frame();
            assert!(!p.shows(BOX), "one object");
        }
    }
}

/// The Transform Each check box of the Transform and Properties panels turns the preference on and off while a key object
/// is set, follows the Control bar's switch, and leaves the art and the undo steps alone.
#[test]
fn the_transform_each_check_box_shows_with_a_key_object() {
    use craft::behavior::Mixed;
    const BOX: &str = "Transform Each";
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::show] {
        let mut app = new_app();
        let ids = [10, 60].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 30, "height": 10})).unwrap()["id"].clone());
        app.run("select.set", json!({ "ids": ids })).unwrap();
        let mut p = Panel::new(app, draw);
        p.frame();
        p.app().run("select.key", json!({"id": ids[0]})).unwrap();
        p.frame();
        let state = |p: &Panel| {
            let app = p.app();
            (app.session.active().unwrap().doc.clone(), undo_depth(&app))
        };
        let before = state(&p);
        assert_eq!(p.toggled(BOX), Some(Mixed::Same(false)), "off by default");
        for on in [true, false] {
            let start = p.app().session.journal.len();
            p.click(BOX);
            p.frame();
            assert_eq!((p.app().session.prefs.transform_key_object_each, p.toggled(BOX)), (on, Some(Mixed::Same(on))));
            let step = ("object.transformEachByKey".to_owned(), json!({ "on": on }));
            assert_eq!(p.app().session.journal_for_action(start), [step], "a recorded action keeps the click");
        }
        p.app().run("object.transformEachByKey", json!({"on": true})).unwrap();
        p.frame();
        assert_eq!(p.toggled(BOX), Some(Mixed::Same(true)), "it follows the Control bar's switch");
        assert!(state(&p) == before, "no edit and no undo step");
        p.app().run("select.key", json!({})).unwrap();
        p.frame();
        assert!(p.app().session.prefs.transform_key_object_each);
        assert_eq!(p.toggled(BOX), Some(Mixed::Same(false)), "the key object is let go");
    }
}

/// The panel's flip buttons mirror a turned selection along the page's axes about the reference point of
/// the box square to the page, which X and Y show, with its bounding box still turned and after Reset
/// Bounding Box. A turned box flips with the selection.
#[test]
fn the_flips_of_a_turned_selection_follow_the_page() {
    for (reset, angle) in [(false, -30.0), (true, 0.0)] {
        for (button, left_right) in [("Flip Horizontal", true), ("Flip Vertical", false)] {
            for reference in [0, 4] {
                let case = format!("{button}, reset {reset}, reference point {reference}");
                let mut app = turned_triangle(30.0);
                if reset {
                    app.run("object.resetBoundingBox", json!({})).unwrap();
                }
                app.ui.transform_panel.reference_point = reference;
                let id = app.session.active().unwrap().selection.objects[0];
                let at = app.selection_page_box().unwrap().reference_point(reference);
                let mirrored = |p: Point| if left_right { Point::new(2.0 * at.x - p.x, p.y) } else { Point::new(p.x, 2.0 * at.y - p.y) };
                let want: Vec<Point> = anchor_places(&app, id).into_iter().map(mirrored).collect();
                let mut p = panel(app);
                p.click(button);
                let got = anchor_places(&p.app(), id);
                let same = got.len() == want.len() && want.iter().all(|w| got.iter().any(|g| g.distance(*w) < 1e-6));
                assert!(same, "{case}: {got:?}, want {want:?}");
                let turned = p.app().selection_box().unwrap().angle;
                assert!((turned - angle).abs() < 1e-6, "{case}: the box stands at {turned}°");
            }
        }
    }
}

/// `basis` on the flip commands: `"box"` mirrors along the turned bounding box about its reference point, so
/// the box keeps its angle and that point stays; none and null are the page; another value is an error that
/// changes nothing.
#[test]
fn the_flip_commands_take_a_basis() {
    for flip in [FLIP_HORIZONTAL, FLIP_VERTICAL] {
        let turned = || {
            let mut app = turned_triangle(30.0);
            app.ui.transform_panel.reference_point = 0;
            app
        };
        for params in [json!({}), json!({"basis": null}), json!({"basis": "page"})] {
            let mut app = turned();
            app.run(flip, params.clone()).unwrap();
            let angle = app.selection_box().unwrap().angle;
            assert!((angle + 30.0).abs() < 1e-6, "{flip} {params}: the box stands at {angle}°");
        }
        let mut app = turned();
        let before = app.selection_box().unwrap();
        app.run(flip, json!({"basis": "box"})).unwrap();
        let after = app.selection_box().unwrap();
        assert!((after.angle - 30.0).abs() < 1e-6, "{flip}: {after:?}");
        // The box's top-left corner is now its top-right one (left-right) or its bottom-left one.
        let corner = if flip == FLIP_HORIZONTAL { 2 } else { 6 };
        assert!(after.reference_point(corner).distance(before.reference_point(0)) < 1e-6, "{flip}: {before:?} became {after:?}");
        // The same while the canvas shows the box square to the page.
        let mut app = turned();
        set_pref(&mut app, "boundingBoxStaysSquare", true);
        app.run(flip, json!({"basis": "box"})).unwrap();
        set_pref(&mut app, "boundingBoxStaysSquare", false);
        assert_eq!(app.selection_box(), Some(after), "{flip} with the box kept square");

        let mut app = turned();
        let (before, depth) = (app.session.active().unwrap().revision, undo_depth(&app));
        assert!(app.run(flip, json!({"basis": "turned"})).is_err(), "{flip} with an unknown basis");
        assert_eq!((app.session.active().unwrap().revision, undo_depth(&app)), (before, depth), "{flip} with an unknown basis");
    }
}

#[test]
fn panel_percentage_scaling_uses_the_panel_reference_and_one_undo_step() {
    let mut app = new_app();
    app.adopt_context(&crate::testing::ui_context());
    assert!(!enabled(&app, SCALE_PERCENTAGE));
    app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 100, "height": 50})).unwrap();
    app.ui.transform_panel.reference_point = 2;
    assert!(enabled(&app, SCALE_PERCENTAGE));
    assert!(menu_rows(&app).iter().any(|row| matches!(row, PanelRow::Command(c) if *c == CommandRef::new(SCALE_PERCENTAGE))));
    let before = app.selection_box().unwrap().rect;
    app.run(SCALE_PERCENTAGE, json!({})).unwrap();
    set_dialog_field(&mut app, "sx", json!(150));
    confirm_dialog(&mut app);
    assert_eq!(app.selection_box().unwrap().rect, Rect::new(-30.0, 30.0, 120.0, 105.0));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.selection_box().unwrap().rect, before);
}

#[test]
fn percentage_scaling_requires_a_window_and_selection() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 100, "height": 50})).unwrap();
    let before = app.selection_box().unwrap().rect;
    assert!(app.run(SCALE_PERCENTAGE, json!({})).is_err());
    assert!(app.object_dialogs.transform.is_none());
    assert_eq!(app.selection_box().unwrap().rect, before);

    app.adopt_context(&crate::testing::ui_context());
    app.run("select.none", json!({})).unwrap();
    assert!(app.run(SCALE_PERCENTAGE, json!({})).is_err());
    assert!(app.object_dialogs.transform.is_none());
    app.run("select.all", json!({})).unwrap();
    assert_eq!(app.run(SCALE_PERCENTAGE, json!({})).unwrap(), json!({"dialog": "object.scale"}));
    cancel_dialog(&mut app);
    assert_eq!(app.selection_box().unwrap().rect, before);
}

#[test]
fn percentage_scaling_cancel_restores_the_preview() {
    let mut app = new_app();
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 100, "height": 50})).unwrap();
    let before = app.selection_box().unwrap().rect;
    app.run(SCALE_PERCENTAGE, json!({})).unwrap();
    set_dialog_field(&mut app, "sx", json!(150));
    crate::dialogs::transform::pump(&mut app, &ctx);
    assert!(app.selection_box().unwrap().rect.width() > before.width());
    cancel_dialog(&mut app);
    assert_eq!(app.selection_box().unwrap().rect, before);
    assert!(app.object_dialogs.transform.is_none());
}

#[test]
fn percentage_scaling_uses_the_reference_point_before_the_replaced_preview() {
    let mut app = new_app();
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 100, "height": 50})).unwrap();
    app.ui.transform_panel.reference_point = 2;
    let original = app.selection_box().unwrap().rect;

    crate::dialogs::transform::open(&mut app, crate::dialogs::transform::Kind::Move, &Value::Null);
    set_dialog_field(&mut app, "dx", json!(40));
    crate::dialogs::transform::pump(&mut app, &ctx);
    assert_eq!(app.selection_box().unwrap().rect.x0, original.x0 + 40.0);

    app.run(SCALE_PERCENTAGE, json!({})).unwrap();
    assert_eq!(app.selection_box().unwrap().rect, original);
    set_dialog_field(&mut app, "sx", json!(150));
    confirm_dialog(&mut app);
    let scaled = app.selection_box().unwrap().rect;
    assert_eq!(scaled.x1, original.x1, "the original top-right reference stays fixed");
    assert_eq!(scaled.width(), 1.5 * original.width());
}

/// Scale by Percentage of a turned selection scales along the page's axes about the reference point of
/// the box square to the page, which X and Y show.
#[test]
fn percentage_scaling_of_a_turned_selection_keeps_the_page_reference_point() {
    let mut app = new_app();
    app.adopt_context(&crate::testing::ui_context());
    app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 100, "height": 50})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    app.ui.transform_panel.reference_point = 0;
    let before = app.selection_page_box().unwrap().rect;
    app.run(SCALE_PERCENTAGE, json!({})).unwrap();
    set_dialog_field(&mut app, "uniform", json!(false));
    set_dialog_field(&mut app, "sx", json!(200));
    confirm_dialog(&mut app);
    let after = app.selection_page_box().unwrap().rect;
    assert!((after.x0 - before.x0).abs() < 1e-6 && (after.y0 - before.y0).abs() < 1e-6, "{before:?} became {after:?}");
    assert!((after.width() - 2.0 * before.width()).abs() < 1e-6, "{before:?} became {after:?}");
    assert!((after.height() - before.height()).abs() < 1e-6, "{before:?} became {after:?}");
}

/// The icon that draws the mirror line flip command `cmd` used on the page for the selected path:
/// `dc-flip-left-right` when it mirrored the path left to right, `dc-flip-top-bottom` top to bottom. The flip is undone
/// afterwards.
fn mirror_icon(app: &mut VectorcraftApp, cmd: &str) -> IconId {
    let anchors = |app: &VectorcraftApp| -> Vec<Point> {
        let n = first_selected(app).unwrap();
        let Some(path) = n.path_data() else { panic!("a path") };
        path.subpaths[0].anchors.iter().map(|a| a.p).collect()
    };
    let before = anchors(app);
    app.run(cmd, json!({})).unwrap();
    let after = anchors(app);
    app.run("edit.undo", json!({})).unwrap();
    let (xs, ys) = (before.iter().map(|p| p.x), before.iter().map(|p| p.y));
    let (x2, y2) = (
        xs.clone().fold(f64::INFINITY, f64::min) + xs.fold(f64::NEG_INFINITY, f64::max),
        ys.clone().fold(f64::INFINITY, f64::min) + ys.fold(f64::NEG_INFINITY, f64::max),
    );
    let same = |mirrored: Vec<Point>| mirrored.iter().all(|m| after.iter().any(|a| (*a - *m).hypot() < 1e-6));
    if same(before.iter().map(|p| Point::new(x2 - p.x, p.y)).collect()) {
        IconId::new("dc-flip-left-right")
    } else if same(before.iter().map(|p| Point::new(p.x, y2 - p.y)).collect()) {
        IconId::new("dc-flip-top-bottom")
    } else {
        panic!("{cmd} mirrored {before:?} to {after:?}, neither left-right nor top-bottom")
    }
}

/// A triangle turned by `angle` degrees, selected.
fn turned_triangle(angle: f64) -> VectorcraftApp {
    let mut app = new_app();
    app.run("path.create", json!({"d": "M100 40 L200 40 L100 90 Z"})).unwrap();
    app.run("object.rotate", json!({"angle": angle})).unwrap();
    app
}

/// #11207: each flip button of the Transform and Properties panels shows the icon of the mirror it makes
/// on the page, whatever the angle of the selection's bounding box.
#[test]
fn flip_icons_show_the_mirror_on_the_page() {
    for angle in [0.0, 30.0, -90.0] {
        let mut app = turned_triangle(angle);
        for (cmd, icon) in FLIP_BUTTONS {
            assert_eq!(IconId::new(icon), mirror_icon(&mut app, cmd), "{cmd} at {angle}°");
        }
    }
}

/// The Transform Object Only, Transform Pattern Only and Transform Both commands, one checked: a new
/// X typed in the panel (or the Control bar) moves the pattern-filled rectangle and leaves its
/// tiles, moves its tiles alone, or moves both. Until one is chosen the panels do as General ›
/// Transform Pattern Tiles says; a choice overrides it, and resetting the preferences returns to it.
#[test]
fn the_menu_chooses_whether_the_object_its_pattern_or_both_transform() {
    let checked_modes = |app: &VectorcraftApp| -> Vec<usize> { (0..3).filter(|i| checked(app, PATTERN_MODES[*i]) == Some(true)).collect() };
    let modes = ["object", "pattern", "both"];
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), bar] {
        for general in [false, true] {
            for pick in [None, Some(0), Some(1), Some(2)] {
                let case = format!("General › Transform Pattern Tiles {general}, menu choice {pick:?}");
                let (mut app, id) = pattern_app();
                app.run("prefs.set", json!({"key": "transformPatternTiles", "value": general})).unwrap();
                let following = if general { 2 } else { 0 };
                assert_eq!(checked_modes(&app), [following], "{case}: before a choice");
                if let Some(item) = pick {
                    app.run(PATTERN_MODES[item], json!({})).unwrap();
                }
                let item = pick.unwrap_or(following);
                assert_eq!(app.session.prefs.transform_panel_patterns, pick.map_or("default", |i| modes[i]), "{case}");
                assert_eq!(checked_modes(&app), [item], "{case}");
                // The centre reference point: X 150 becomes 170.
                let mut p = Panel::new(app, draw);
                p.type_into("X position", "170");
                let mut guard = p.app();
                let app = &mut *guard;
                let x0 = app.selection_box().unwrap().rect.x0;
                assert_eq!(x0, if item == 1 { 100.0 } else { 120.0 }, "{case}: the object");
                assert_eq!(tiles(app, id), [1.0, 0.0, 0.0, 1.0, if item == 0 { 0.0 } else { 20.0 }, 0.0], "{case}: the tiles");
                // Reset (the General category): the choice follows General › Transform Pattern Tiles again.
                app.run("prefs.reset", json!({"category": "General"})).unwrap();
                assert_eq!(app.session.prefs.transform_panel_patterns, "default", "{case}: reset");
                let following = if app.session.prefs.transform_pattern_tiles { 2 } else { 0 };
                assert_eq!(checked_modes(app), [following], "{case}: reset");
            }
        }
    }
}

/// Use Registration Point for Symbol: with one symbol instance selected, the panel and the Control
/// bar show and set X and Y at its symbol's registration point (here the top-left one) instead of
/// the reference point (the center), and the locator takes no pick of its own.
#[test]
fn use_registration_point_for_symbol_measures_an_instance_from_its_registration_point() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), bar] {
        let mut app = new_app();
        app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
        let id = app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut p = Panel::new(app, draw);
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(140.0)), Some(pt(70.0))), "the centre");
        assert_ne!(checked(&p.app(), "ui.transform.registrationPoint"), Some(true));
        p.app().run("ui.transform.registrationPoint", json!({})).unwrap();
        assert!(p.app().session.prefs.use_registration_point_for_symbol);
        assert_eq!(checked(&p.app(), "ui.transform.registrationPoint"), Some(true));
        p.frame();
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(100.0)), Some(pt(50.0))), "the top-left");
        // The locator takes no pick while the registration point decides the reference.
        let chosen = p.app().ui.transform_panel.reference_point;
        p.click("Bottom right");
        assert_eq!(p.app().ui.transform_panel.reference_point, chosen, "the locator kept its choice");
        p.type_into("X position", "30");
        assert_eq!(p.app().selection_box().unwrap().rect, Rect::new(30.0, 50.0, 110.0, 90.0));
        // Any other selection: the reference point.
        p.app().run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        p.frame();
        assert_eq!(p.value("X position"), Some(pt(210.0)), "the centre");
    }
}

/// The Control bar's X, Y, W and H use the reference point the Transform panel's locator chose:
/// X and Y show that point of the selection's box and a new X or Y moves it there, a new W or H
/// keeps it in place, and choosing another point changes what the fields show without editing the
/// art. Each field edit is one undo step.
#[test]
fn the_control_bar_fields_use_the_shared_reference_point() {
    // The reference point (top-left, center, bottom-right): X/Y shown for the rectangle at
    // (10, 20), 100 × 50; the box after X becomes `new_x`, and after W becomes 200 and H 100.
    let cases = [
        (0usize, (10.0, 20.0), "30", Rect::new(30.0, 20.0, 130.0, 70.0), Rect::new(30.0, 20.0, 230.0, 120.0)),
        (4, (60.0, 45.0), "80", Rect::new(30.0, 20.0, 130.0, 70.0), Rect::new(-20.0, -5.0, 180.0, 95.0)),
        (8, (110.0, 70.0), "130", Rect::new(30.0, 20.0, 130.0, 70.0), Rect::new(-70.0, -30.0, 130.0, 70.0)),
    ];
    let revision = |p: &Panel| p.app().session.active().unwrap().revision;
    let steps = |p: &Panel| p.app().session.active().unwrap().history.undo.len();
    for (refi, (x, y), new_x, moved, sized) in cases {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 100, "height": 50})).unwrap();
        app.ui.transform_panel.reference_point = refi;
        let mut p = Panel::new(app, bar);
        // The Control bar spans the window.
        p.room(egui::vec2(1600.0, 200.0));
        let (before, undo) = (revision(&p), steps(&p));
        assert_eq!((p.value("X position"), p.value("Y position")), (Some(pt(x)), Some(pt(y))), "reference {refi}");
        assert_eq!(revision(&p), before, "reference {refi}: choosing the point leaves the art");
        p.type_into("X position", new_x);
        assert_eq!(p.app().selection_box().unwrap().rect, moved, "reference {refi}: X");
        // A typed value previews as it is typed (contract: a plain number applies as typed); the edit is one step.
        assert_eq!(steps(&p), undo + 1, "reference {refi}: one undo step");
        p.type_into("Width", "200");
        p.type_into("Height", "100");
        assert_eq!(p.app().selection_box().unwrap().rect, sized, "reference {refi}: W and H");
        p.app().run("edit.undo", json!({})).unwrap();
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(p.app().selection_box().unwrap().rect, moved, "reference {refi}: undo");
    }
}

/// W stepped down to 0 with the Down arrow, or typed as 0, goes back up, in the Transform panel, the Properties panel
/// and the Control bar, with the constrain link off and on.
#[test]
fn a_width_stepped_or_typed_to_zero_goes_back_up() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let draws: [(&str, Draw); 3] = [("Transform", show), ("Properties", crate::panels::properties::show), ("Control bar", bar)];
    for (place, draw) in draws {
        for (linked, typed) in [(false, false), (true, false), (false, true), (true, true)] {
            let case = format!("{place}, linked {linked}, typed {typed}");
            let mut app = new_app();
            app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 2, "height": 10})).unwrap();
            set_pref(&mut app, "usePreviewBounds", false);
            set_pref(&mut app, "constrainProportions", linked);
            let mut p = Panel::new(app, draw);
            p.room(egui::vec2(1600.0, 900.0));
            let size = |p: &Panel| p.app().selection_page_box().unwrap().rect.size();
            if typed {
                p.type_into("Width", "0");
            }
            p.click_role("Width", Role::SPIN_BUTTON);
            for _ in 0..4 {
                if size(&p).width < 0.01 {
                    break;
                }
                p.key(Key::ArrowDown, Modifiers::NONE);
            }
            let small = size(&p);
            assert!(small.width > 0.0 && small.width < 0.01, "{case}: {small:?}");
            for _ in 0..3 {
                p.key(Key::ArrowUp, Modifiers::NONE);
            }
            let grown = size(&p);
            assert!(grown.width > 1.0, "{case}: {grown:?}");
            let height = if linked { 5.0 * grown.width } else { 10.0 };
            assert!((grown.height - height).abs() < 1e-6, "{case}: {grown:?}");
        }
    }
}

/// The length typed for a line that lies along an axis, whose box has no other side, is the line's new length. The field
/// of the side it does not have shows 0.
#[test]
fn a_length_typed_for_a_flat_line_is_its_new_length() {
    for (place, draw) in [("Transform", show as Draw), ("Control bar", bar)] {
        for (typed, other, end) in [("Width", "Height", [200, 100]), ("Height", "Width", [100, 200])] {
            let case = format!("{place}, {typed}");
            let mut app = new_app();
            app.run("shape.line", json!({"x1": 100, "y1": 100, "x2": end[0], "y2": end[1]})).unwrap();
            set_pref(&mut app, "usePreviewBounds", false);
            set_pref(&mut app, "constrainProportions", false);
            let mut p = Panel::new(app, draw);
            p.room(egui::vec2(1600.0, 900.0));
            p.type_into(typed, "150");
            let after = p.app().selection_page_box().unwrap().rect;
            let (long, short) = if typed == "Width" { (after.width(), after.height()) } else { (after.height(), after.width()) };
            assert!((long - 150.0).abs() < 1e-6 && short.abs() < 1e-9, "{case}: {after:?}");
            assert_eq!(p.value(other), Some(pt(0.0)), "{case}");
        }
    }
}

#[test]
fn a_size_preview_keeps_its_reference_only_for_its_own_interaction() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 80, "height": 40})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let original = app.selection_page_box().unwrap();
    let reference = |index| PanelReference { index, point: original.reference_point(index), shift: Vec2::ZERO, projected: false };
    let intent = Intent { proportional: false, copy: false };

    set_size_live(&mut app, reference(0), "width", 110.0, intent, Live::Dragging);
    set_size_live(&mut app, reference(8), "width", 120.0, intent, Live::Dragging);
    let in_progress = app.selection_page_box().unwrap();
    assert!(in_progress.reference_point(0).distance(original.reference_point(0)) < 1e-6);
    app.session.cancel_interaction().unwrap();

    app.session.begin_interaction("Another edit").unwrap();
    set_size_live(&mut app, reference(8), "width", 130.0, intent, Live::Released);
    let after = app.selection_page_box().unwrap();
    assert!(after.reference_point(8).distance(original.reference_point(8)) < 1e-6);
    assert!((after.rect.width() - 130.0).abs() < 1e-6);
}

/// A field's own rollback keeps typing in the same gesture. Shear also treats zero as a cleared preview.
#[test]
fn rotate_and_shear_accept_replacement_after_clearing_their_preview() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for (name, command, axis) in
        [("Rotate", "object.rotate", "horizontal"), ("Shear", "object.shear", "horizontal"), ("Vertical Shear", "object.shear", "vertical")]
    {
        for zero in [false, true] {
            if zero && name == "Rotate" {
                continue;
            }
            let app = shear_app();
            let original = app.session.doc().unwrap().doc.clone();
            let depth = undo_depth(&app);
            let mut p = panel(app);
            p.click_role(name, Role::SPIN_BUTTON);
            p.key(Key::A, Modifiers::COMMAND);
            p.type_text("25");
            let gesture = *p.app().edit_previews.keys().next().unwrap();
            let first = p.app().selection_box().unwrap();
            let params = |angle| {
                if name == "Rotate" {
                    json!({"angle": angle, "absolute": true, "origin": [150, 70]})
                } else {
                    json!({"angle": angle, "axis": axis, "origin": [150, 70]})
                }
            };
            let mut expected_first = shear_app();
            expected_first.run(command, params(25)).unwrap();
            assert_eq!(first, expected_first.selection_box().unwrap(), "{name}: 25 previews before clearing");
            assert_ne!(*p.app().session.doc().unwrap().doc, *original, "{name}: 25 previews");
            assert_eq!(undo_depth(&p.app()), depth);
            p.key(Key::A, Modifiers::COMMAND);
            p.key(Key::Backspace, Modifiers::NONE);
            if zero {
                p.type_text("0");
            }
            assert_eq!(*p.app().session.doc().unwrap().doc, *original, "{name}: clear restores immediately");
            assert_eq!(undo_depth(&p.app()), depth);
            p.frame();
            if zero {
                p.key(Key::A, Modifiers::COMMAND);
            }
            p.type_text("40");
            let replacement = p.app().selection_box().unwrap();
            assert_ne!(replacement, first, "{name}: replacement changes the preview before Enter");
            let mut expected = shear_app();
            expected.run(command, params(40)).unwrap();
            assert_eq!(replacement, expected.selection_box().unwrap(), "{name}: replacement uses the original artwork");
            assert!(p.app().session.in_interaction());
            assert!(p.app().edit_previews.contains_key(&gesture), "{name}: replacement keeps the gesture");
            assert_eq!(undo_depth(&p.app()), depth);
            p.key(Key::Enter, Modifiers::NONE);
            assert_eq!(p.app().selection_box().unwrap(), replacement);
            assert_eq!(undo_depth(&p.app()), depth + 1);
            assert!(!p.app().session.in_interaction());
            p.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(*p.app().session.doc().unwrap().doc, *original, "{name}: one Undo restores the original");
        }
    }
}

/// The Align to Pixel Grid checkbox turns the selected paths' pixel-aligned property on, shows a
/// dash when they differ (a click then turns it on for both), turns it off when it is on for all,
/// and is unavailable with type selected.
#[test]
fn align_to_pixel_grid_shows_and_sets_the_property() {
    const BOX: &str = "Align to Pixel Grid";
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 60.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let aligned = |app: &VectorcraftApp, id: u64| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().extras().pixel_aligned;
    let mut p = panel(app);
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| (s.0, s.1)), Some((Some(false), true)));
    assert!(p.enabled(BOX));
    p.click(BOX);
    {
        let app = p.app();
        assert!(aligned(&app, a) && aligned(&app, b));
    }
    let x0 = p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().geometric_bounds().unwrap().x0;
    // The default 1 pt stroke is odd and centered: the edges go to half points.
    assert_eq!(x0, 10.5);
    p.app().run("object.setPixelAligned", json!({"ids": [b], "on": false})).unwrap();
    p.frame();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.0), Some(None));
    p.click(BOX);
    {
        let app = p.app();
        assert!(aligned(&app, a) && aligned(&app, b));
    }
    p.click(BOX);
    {
        let app = p.app();
        assert!(!aligned(&app, a) && !aligned(&app, b));
    }
    let t = p.app().run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    p.app().run("select.set", json!({"ids": [a, t]})).unwrap();
    p.frame();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.1), Some(false));
    assert!(!p.enabled(BOX));
    // A path inside a compound path snaps with the compound path, so it cannot be aligned alone.
    p.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    let c = p.app().run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.1), Some(true));
    let member = p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(c)).unwrap().children().unwrap()[0].id.0;
    p.app().run("select.set", json!({"ids": [member]})).unwrap();
    assert_eq!(pixel_aligned_state(&p.app()).map(|s| s.1), Some(false));
}

/// The Align to Pixel Grid state measured from scratch in one pass over the selection, with the ids
/// a click sends: what [`pixel_aligned_shown`] and [`pixel_aligned_ids`] are compared with.
fn full_pixel_aligned_state(app: &VectorcraftApp) -> Option<(Option<bool>, bool, Vec<u64>)> {
    let st = app.session.active()?;
    let nodes: Vec<&Node> = st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).collect();
    let first = nodes.first()?.extras().pixel_aligned;
    let value = nodes.iter().all(|n| n.extras().pixel_aligned == first).then_some(first);
    let in_compound = |n: &Node| st.doc.parent_of(n.id).and_then(|p| st.doc.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }));
    let alignable = nodes.iter().all(|n| matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) && !in_compound(n));
    Some((value, alignable, nodes.iter().map(|n| n.id.0).collect()))
}

/// The Align to Pixel Grid state the panel shows, and the ids a click sends, equal a full measure
/// of the selection: with no document, nothing selected, mixed values, a guide, a compound path,
/// a path inside a compound path and a selection that holds both.
#[test]
fn align_to_pixel_grid_kept_state_equals_a_full_measure() {
    fn same(app: &mut VectorcraftApp, why: &str) -> Option<PixelAligned> {
        let full = full_pixel_aligned_state(app);
        let shown = pixel_aligned_shown(app);
        assert_eq!(shown, full.as_ref().map(|f| (f.0, f.1)), "{why}");
        assert_eq!(pixel_aligned_ids(app), full.map_or(vec![], |f| f.2), "{why}");
        shown
    }
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    assert_eq!(same(&mut app, "no document"), None);
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    assert_eq!(same(&mut app, "nothing selected"), None);
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 30, "height": 10})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b, g) = (rect(&mut app, 10.0), rect(&mut app, 60.0), rect(&mut app, 110.0));
    app.run("object.setPixelAligned", json!({"ids": [a], "on": true})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(same(&mut app, "mixed"), Some((None, true)));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(same(&mut app, "on"), Some((Some(true), true)));
    app.run("select.set", json!({"ids": [g]})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [g, b]})).unwrap();
    assert_eq!(same(&mut app, "a guide"), Some((Some(false), false)));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let c = app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(same(&mut app, "a compound path").map(|s| s.1), Some(true));
    let member = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(c)).unwrap().children().unwrap()[0].id.0;
    app.run("select.set", json!({"ids": [member]})).unwrap();
    assert_eq!(same(&mut app, "a path inside a compound path").map(|s| s.1), Some(false));
    app.run("select.set", json!({"ids": [c, member]})).unwrap();
    assert_eq!(same(&mut app, "a compound path and its member").map(|s| s.1), Some(false));
    app.run("select.none", json!({})).unwrap();
    assert_eq!(same(&mut app, "deselected"), None);
}

/// A frame of the panel measures the Align to Pixel Grid state once and keeps it for the document's
/// revision: later frames read it. An edit, Undo, Redo, a new selection, another document and a
/// document read back from its file measure it again.
#[test]
fn align_to_pixel_grid_state_is_measured_once_per_revision() {
    const PLANTED: Option<PixelAligned> = Some((None, false));
    fn key(app: &VectorcraftApp) -> (u64, u64) {
        app.session.active().map(|st| (st.uid, st.revision)).unwrap()
    }
    fn measured_again(app: &mut VectorcraftApp, why: &str, change: impl FnOnce(&mut VectorcraftApp)) {
        app.canvas.pixel_aligned = Some((key(app), PLANTED));
        change(app);
        let shown = pixel_aligned_shown(app);
        assert_ne!(shown, PLANTED, "{why}");
        assert_eq!(shown, pixel_aligned_state(app), "{why}");
    }
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 60, "y": 20, "width": 30, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let saved = (*app.session.active().unwrap().doc).clone();
    let mut p = panel(app);
    p.frame();
    let k = key(&p.app());
    assert_eq!(p.app().canvas.pixel_aligned, Some((k, Some((Some(false), true)))));
    // A wrong answer planted for this revision shows: the state is not measured again.
    p.app().canvas.pixel_aligned = Some((k, PLANTED));
    assert_eq!(pixel_aligned_shown(&mut p.app()), PLANTED);
    p.frame();
    assert_eq!(p.app().canvas.pixel_aligned, Some((k, PLANTED)));
    measured_again(&mut p.app(), "an edit", |app| {
        app.run("object.setPixelAligned", json!({"ids": [a], "on": true})).unwrap();
    });
    measured_again(&mut p.app(), "Undo", |app| {
        app.run("edit.undo", json!({})).unwrap();
    });
    measured_again(&mut p.app(), "Redo", |app| {
        app.run("edit.redo", json!({})).unwrap();
    });
    measured_again(&mut p.app(), "a new selection", |app| {
        app.run("select.set", json!({"ids": [a]})).unwrap();
    });
    measured_again(&mut p.app(), "a new document", |app| {
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 10})).unwrap();
    });
    measured_again(&mut p.app(), "back to the first document", |app| {
        app.session.set_active(0);
    });
    assert_eq!(pixel_aligned_shown(&mut p.app()), Some((Some(true), true)));
    measured_again(&mut p.app(), "the document read back", |app| {
        assert!(app.session.replace_document(0, saved));
    });
}

/// The command of each option check box reverses its preference, and its state follows. Scale Corners has no row in the
/// panel's menu.
#[test]
fn the_option_check_boxes_have_commands_that_reverse_them() {
    let mut app = new_app();
    for id in [SCALE_CORNERS, SCALE_STROKES] {
        for _ in 0..2 {
            let before = checked(&app, id).unwrap_or_else(|| panic!("{id} has a check"));
            let prefs = (app.session.prefs.scale_corners, app.session.prefs.scale_strokes);
            assert_eq!(before, if id == SCALE_CORNERS { prefs.0 } else { prefs.1 }, "{id}");
            app.run(id, json!({})).unwrap();
            let after = (app.session.prefs.scale_corners, app.session.prefs.scale_strokes);
            assert_eq!(after, if id == SCALE_CORNERS { (!prefs.0, prefs.1) } else { (prefs.0, !prefs.1) }, "{id}");
            assert_eq!(checked(&app, id), Some(!before), "{id}");
        }
    }
    let listed = |id: &str| menu_rows(&app).iter().any(|row| matches!(row, PanelRow::Command(command) if *command == CommandRef::new(id)));
    assert!(listed(SCALE_STROKES) && !listed(SCALE_CORNERS));
}

/// Align New Objects to Pixel Grid shows and toggles the active document's setting, follows a
/// switch to another document, and is unavailable with no document open.
#[test]
fn align_new_objects_menu_item_toggles_the_active_document() {
    const ID: &str = "ui.transform.alignNewObjects";
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    assert!(!enabled(&app, ID), "no document");
    // The command refuses with no document; the refusal is what is checked next.
    let _ = app.run(ID, json!({}));
    assert!(app.session.active().is_none());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("file.new", json!({"preset": "Web 1920×1080"})).unwrap();
    assert!(enabled(&app, ID));
    let on = |app: &VectorcraftApp, i: usize| app.session.documents()[i].doc.setup.align_new_objects_to_pixel_grid;
    assert_eq!((on(&app, 0), on(&app, 1)), (false, true));
    assert_eq!(checked(&app, ID), Some(true), "the Web document");
    app.session.set_active(0);
    assert_ne!(checked(&app, ID), Some(true), "the Letter-sized document");
    app.run(ID, json!({})).unwrap();
    assert_eq!((on(&app, 0), on(&app, 1)), (true, true));
    assert_eq!(checked(&app, ID), Some(true));
    let r = app.run("shape.rectangle", json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    assert!(app.session.active().unwrap().doc.node(id).unwrap().extras().pixel_aligned);
    app.session.set_active(1);
    app.run(ID, json!({})).unwrap();
    assert_eq!((on(&app, 0), on(&app, 1)), (true, false));
}

/// The selected live polygon's side count.
fn polygon_sides(app: &VectorcraftApp) -> u32 {
    match &first_selected(app).unwrap().kind {
        NodeKind::Path { live: Some(l), .. } => match **l {
            LiveShape::Polygon { sides, .. } => sides,
            ref k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    }
}

/// An app with a live polygon of `sides` sides selected.
fn polygon_app(sides: u32) -> VectorcraftApp {
    let mut app = new_app();
    app.run("shape.polygon", json!({"cx": 150, "cy": 150, "radius": 50, "sides": 6})).unwrap();
    if sides != 6 {
        app.run("object.setLiveShape", json!({ "sides": sides })).unwrap();
    }
    app
}

/// Polygon Properties' Sides row has a slider after its field, in the Transform panel and the Properties panel's
/// Transform section; screen readers read the side count from it.
#[test]
fn polygon_sides_slider_is_shared_by_transform_and_properties() {
    use craft::ui::contract::Role;
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), crate::panels::properties::transform_section] {
        let p = Panel::new(polygon_app(6), draw);
        assert_eq!(p.value_role("Sides", Role::SLIDER).as_deref(), Some("6"));
        assert!(p.rect_role("Sides", Role::SLIDER).left() >= p.rect_role("Sides", Role::SPIN_BUTTON).right(), "the slider follows the field");
    }
}

/// A count past the slider's 20 stays as it is while the panel is drawn, and the field and screen readers show it.
/// A click on the rail then sets a count from 3 to 20 in one undo step, and an arrow key steps it by one in one
/// undo step.
#[test]
fn polygon_sides_above_slider_range_remain_editable() {
    use craft::ui::contract::Role;
    let mut p = Panel::new(polygon_app(50), show);
    let depth = undo_depth(&p.app());
    let revision = p.app().session.active().unwrap().revision;
    p.frame();
    assert_eq!(polygon_sides(&p.app()), 50);
    assert_eq!(p.app().session.active().unwrap().revision, revision, "drawing the slider leaves the document as it is");
    assert_eq!(p.value_role("Sides", Role::SLIDER).as_deref(), Some("50"));
    assert_eq!(p.value_role("Sides", Role::SPIN_BUTTON).as_deref(), Some("50"));
    p.click_role("Sides", Role::SLIDER);
    let clicked = polygon_sides(&p.app());
    assert!((3..=20).contains(&clicked), "{clicked}");
    assert_eq!(undo_depth(&p.app()), depth + 1, "a click on the rail is one undo step");
    p.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(polygon_sides(&p.app()), clicked + 1);
    assert_eq!(undo_depth(&p.app()), depth + 2, "a key step is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(polygon_sides(&p.app()), clicked);
}

/// A drag on the Sides slider previews the side count and its release records one undo step, which Undo takes
/// back. Escape during a drag puts the polygon back, and its release then records nothing.
#[test]
fn polygon_sides_slider_drag_is_one_undo_step() {
    use craft::ui::contract::Role;
    let mut p = Panel::new(polygon_app(6), show);
    let depth = undo_depth(&p.app());
    p.drag_hold_role("Sides", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert!(p.app().session.in_interaction(), "the drag is in progress");
    let dragged = polygon_sides(&p.app());
    assert!(dragged > 6, "the drag previews the count: {dragged}");
    assert_eq!(undo_depth(&p.app()), depth);
    p.release();
    assert!(!p.app().session.in_interaction(), "the release ends the drag");
    assert_eq!(polygon_sides(&p.app()), dragged);
    assert_eq!(undo_depth(&p.app()), depth + 1, "the whole drag is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(polygon_sides(&p.app()), 6);
    p.drag_hold_role("Sides", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert!(polygon_sides(&p.app()) > 6);
    p.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!p.app().session.in_interaction(), "Escape ends the drag");
    assert_eq!(polygon_sides(&p.app()), 6, "Escape puts the count back");
    p.release();
    assert_eq!(polygon_sides(&p.app()), 6);
    assert_eq!(undo_depth(&p.app()), depth, "a canceled drag records no undo step");
}

/// The selected live polygon's corner kind and fill.
fn polygon_corner_and_fill(app: &VectorcraftApp) -> (Option<craft_geom::shapes::CornerKind>, String) {
    let n = first_selected(app).unwrap();
    (crate::panels::corner_style(app, &n).1, format!("{:?}", n.appearance.fill()))
}

/// Escape in the polygon's open Corner list puts back the kind a highlighted row previewed and records no undo
/// step. A fill set through automation while the list is open stays after Escape, as its own undo step, which Undo
/// then takes back.
#[test]
fn escape_in_the_corner_list_keeps_an_edit_made_by_automation_meanwhile() {
    use craft::automation::{ControlRequest, Reply};
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let mut p = Panel::new(polygon_app(6), show);
    let (kind, fill) = polygon_corner_and_fill(&p.app());
    let depth = undo_depth(&p.app());

    p.click_role("Corner", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    assert_ne!(polygon_corner_and_fill(&p.app()).0, kind, "the highlighted row previews its kind");
    p.key(Key::Escape, Modifiers::NONE);
    assert_eq!(polygon_corner_and_fill(&p.app()), (kind, fill.clone()), "Escape puts the kind back");
    assert_eq!(undo_depth(&p.app()), depth, "Escape records no undo step");

    p.click_role("Corner", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::NONE);
    let (req, _) = ControlRequest::new("engine.execute", json!({"command": "paint.setFill", "params": {"color": "#ff0000"}}));
    let Reply::Done(reply) = crate::control::handle(&mut p.app(), p.ctx(), &req) else { panic!("expected an immediate reply") };
    assert_eq!(reply["ok"], true, "{reply}");
    let red = polygon_corner_and_fill(&p.app()).1;
    assert_ne!(red, fill, "automation sets the fill");
    p.key(Key::Escape, Modifiers::NONE);
    assert_eq!(polygon_corner_and_fill(&p.app()), (kind, red), "Escape puts the kind back and keeps the fill");
    assert_eq!(undo_depth(&p.app()), depth + 1, "the fill is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(polygon_corner_and_fill(&p.app()), (kind, fill), "Undo takes back the fill");
}

/// A preview that turns the selection by an angle, as the Rotate dialog's does, does not set the Rotate field: while it
/// runs, the field shows the box's angle, 20° plus 45°.
#[test]
fn the_rotate_field_shows_the_boxs_angle_during_a_preview_that_turns_by_an_angle() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, _) = turned_square_and_guide();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let mut p = panel(app);
    p.click_role("Rotate", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.frame();
    {
        let mut app = p.app();
        assert_eq!(previewed_angle(&app), Some(30.0), "the field records its preview");
        app.session.preview("object.rotate", &json!({"angle": 45})).unwrap();
        // Keep the revision check satisfied so this case checks the absolute-angle guard.
        let revision = app.session.active().unwrap().revision;
        app.ui.transform_panel.rotate_preview_left.as_mut().unwrap().1 = revision;
    }
    p.frame();
    let shown = degrees(&p, "Rotate").unwrap();
    assert!((shown - 65.0).abs() < 1e-6, "the field shows the box's 65°, not the preview's 45: {shown}");
}

/// With Transform Pattern Only, a Rotate preview turns the tiles alone: while it runs, a Rotate field shows the box's
/// angle, which stays at 0°.
#[test]
fn the_rotate_field_shows_the_boxs_angle_during_a_preview_that_turns_only_the_pattern() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (app, _) = pattern_app();
    let mut p = panel(app);
    p.click_role("Rotate", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.frame();
    {
        let mut app = p.app();
        assert_eq!(previewed_angle(&app), Some(30.0), "the field records its preview");
        app.run("ui.transform.patternOnly", json!({})).unwrap();
        let params = with_pattern_switches(&app, json!({"angle": 30, "absolute": true}));
        app.session.preview("object.rotate", &params).unwrap();
        // Keep the revision check satisfied so this case checks the objects guard.
        let revision = app.session.active().unwrap().revision;
        app.ui.transform_panel.rotate_preview_left.as_mut().unwrap().1 = revision;
    }
    p.frame();
    let shown = degrees(&p, "Rotate").unwrap();
    assert!(shown.abs() < 1e-6, "the field shows the box's 0°, not the tiles' 30°: {shown}");
}

/// A running preview of another command, even one with an absolute angle, does not set the Rotate field: the field
/// shows the box's angle, the 30° the field's own preview left.
#[test]
fn the_rotate_field_shows_the_boxs_angle_during_a_preview_of_another_command() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, _) = turned_square_and_guide();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let mut p = panel(app);
    p.click_role("Rotate", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.frame();
    {
        let mut app = p.app();
        assert_eq!(previewed_angle(&app), Some(30.0), "the field records its preview");
        let st = app.session.active_mut().unwrap();
        let preview = st.interaction.as_mut().and_then(|it| it.preview.as_mut()).unwrap();
        *preview = ("object.rotateBoundingBox".to_string(), json!({"angle": 45, "absolute": true}));
    }
    p.frame();
    let shown = degrees(&p, "Rotate").unwrap();
    assert!((shown - 30.0).abs() < 1e-6, "the field shows the box's 30°, not the other command's 45: {shown}");
}

/// The Rotate field's latest preview belongs to its document: an absolute rotate preview in another document at the
/// same revision does not set the field, which shows that document's box angle.
#[test]
fn the_rotate_field_shows_the_boxs_angle_in_another_document_at_the_same_revision() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, _) = turned_square_and_guide();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let mut p = panel(app);
    p.click_role("Rotate", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("30");
    p.frame();
    {
        let mut app = p.app();
        assert_eq!(previewed_angle(&app), Some(30.0), "the field records its preview");
        let (first, revision) = app.ui.transform_panel.rotate_preview_left.unwrap();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
        app.session.begin_interaction("Rotate").unwrap();
        app.session.preview("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
        let st = app.session.active_mut().unwrap();
        assert_ne!(st.uid, first, "the new document is in front");
        st.interaction.as_mut().and_then(|it| it.preview.as_mut()).unwrap().1["angle"] = json!(77);
        st.revision = revision;
    }
    p.frame();
    let shown = degrees(&p, "Rotate").unwrap();
    assert!((shown - 45.0).abs() < 1e-6, "the field shows the second document's box at 45°, not 77: {shown}");
}

/// Right-clicks W and picks `unit` from its menu.
fn pick_size_unit(p: &mut Panel, unit: Unit) {
    p.secondary_click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
    p.click_menu_item(unit.label());
}

/// Picking a unit changes only W and H, and a screen reader hears it. A bare number typed next counts in that unit and
/// follows the link. Undo keeps the unit, and another selection shows the General unit.
#[test]
fn a_unit_picked_for_w_and_h_lasts_with_the_selection_in_the_panel_and_control_bar() {
    for (name, draw) in size_drawers() {
        let mut app = new_app();
        set_pref(&mut app, "sizeUnitMenu", true);
        set_pref(&mut app, "constrainProportions", true);
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 144, "height": 72})).unwrap();
        let mut p = Panel::new(app, draw);
        p.room(egui::vec2(1600.0, 500.0));
        let xy = (p.value("X position"), p.value("Y position"));
        let revision = p.app().session.active().unwrap().revision;
        let depth = undo_depth(&p.app());
        p.take_said();
        pick_size_unit(&mut p, Unit::Inches);
        let said = p.take_said();
        assert!(said.iter().any(|text| text.contains("Width and Height in Inches")), "{name}: {said:?}");
        assert_eq!((p.value("Width"), p.value("Height")), (Some(Unit::Inches.format(144.0)), Some(Unit::Inches.format(72.0))), "{name}");
        assert_eq!((p.value("X position"), p.value("Y position")), xy);
        assert_eq!(p.app().session.general_unit(), Unit::Points);
        assert_eq!(p.app().session.active().unwrap().revision, revision);
        assert_eq!(undo_depth(&p.app()), depth);

        p.type_into("Height", "1.5");
        let size = p.app().selection_box().unwrap().rect.size();
        assert!((size.width - 216.0).abs() < 1e-6 && (size.height - 108.0).abs() < 1e-6, "{name}: {size:?}");
        assert_eq!(p.value("Width"), Some(Unit::Inches.format(216.0)));
        p.app().run("edit.undo", json!({})).unwrap();
        p.frame();
        assert_eq!(p.value("Width"), Some(Unit::Inches.format(144.0)), "{name}: Undo keeps the unit");
        p.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 144, "height": 72})).unwrap();
        p.frame();
        assert_eq!(p.value("Width"), Some(pt(144.0)), "{name}: the new selection uses General");
    }
}

/// The panel and the bar share one choice. The app's Control bar setting picks which of the two is drawn.
#[test]
fn the_control_bar_shows_the_unit_picked_in_the_transform_panel() {
    let mut app = new_app();
    app.ui.control_bar = false;
    set_pref(&mut app, "sizeUnitMenu", true);
    app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 144, "height": 72})).unwrap();
    let mut p = Panel::new(app, |app, ui| if app.ui.control_bar { bar(app, ui) } else { show(app, ui) });
    p.room(egui::vec2(1600.0, 500.0));

    pick_size_unit(&mut p, Unit::Inches);
    p.app().ui.control_bar = true;
    p.frame();
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(144.0)));
    assert_eq!(p.value("Height"), Some(Unit::Inches.format(72.0)));
}

/// A frame without size fields ends the choice when its selection, preference, or General unit changes.
#[test]
fn a_hidden_control_bar_size_choice_expires_between_draws() {
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 144, "height": 72})).unwrap()["id"].as_u64().unwrap();
    let mut p = Panel::new(app, bar);
    p.room(egui::vec2(1600.0, 500.0));

    for (command, before, after) in [
        ("select.none", json!({}), ("select.set", json!({"ids": [id]}))),
        ("document.setUnits", json!({"units": "Millimeters"}), ("document.setUnits", json!({"units": "Points"}))),
    ] {
        pick_size_unit(&mut p, Unit::Inches);
        assert_eq!(p.value("Width"), Some(Unit::Inches.format(144.0)));
        {
            let mut app = p.app();
            app.run(command, before).unwrap();
            sync_size_units(&mut app);
            app.run(after.0, after.1).unwrap();
        }
        p.frame();
        assert_eq!(p.value("Width"), Some(pt(144.0)), "{command}");
    }

    pick_size_unit(&mut p, Unit::Inches);
    {
        let mut app = p.app();
        set_pref(&mut app, "sizeUnitMenu", false);
        sync_size_units(&mut app);
        set_pref(&mut app, "sizeUnitMenu", true);
    }
    p.frame();
    assert_eq!(p.value("Width"), Some(pt(144.0)));
}

/// The selection and the artboard each keep their own picked unit.
#[test]
fn the_selection_and_artboard_keep_separate_size_units() {
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 144, "height": 72})).unwrap();
    let mut p = panel(app);
    pick_size_unit(&mut p, Unit::Inches);
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(144.0)));

    p.app().run("tool.select", json!({"tool": "artboard"})).unwrap();
    p.frame();
    pick_size_unit(&mut p, Unit::Millimeters);
    assert_eq!(p.value("Width"), Some(Unit::Millimeters.format(300.0)));

    p.app().run("tool.select", json!({"tool": "selection"})).unwrap();
    p.frame();
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(144.0)));
    pick_size_unit(&mut p, Unit::Points);
    assert_eq!(p.value("Width"), Some(pt(144.0)));

    p.app().run("tool.select", json!({"tool": "artboard"})).unwrap();
    p.frame();
    assert_eq!(p.value("Width"), Some(Unit::Millimeters.format(300.0)));
}

/// The artboards' unit lasts while one of the selected artboards is locked, and ends when a locked one joins them.
#[test]
fn the_artboards_unit_follows_the_selected_artboards_and_not_their_locks() {
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    for x in [400, 800] {
        app.run("artboard.new", json!({"x": x, "y": 0, "width": 300, "height": 150})).unwrap();
    }
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.session.set_tool_option("selected", &json!([0, 1]));
    let mut p = panel(app);
    pick_size_unit(&mut p, Unit::Inches);
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(300.0)));

    p.app().run("artboard.setProps", json!({"index": 1, "locked": true})).unwrap();
    p.frame();
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(300.0)));

    p.app().run("artboard.setProps", json!({"index": 2, "locked": true})).unwrap();
    p.app().session.set_tool_option("selected", &json!([0, 1, 2]));
    p.frame();
    assert_eq!(p.value("Width"), Some(pt(300.0)));
}

/// Reading the document again ends the artboards' unit, although the artboards keep their ids.
#[test]
fn a_document_read_again_shows_its_artboards_in_the_general_unit() {
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    let saved = (*app.session.active().unwrap().doc).clone();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    let mut p = panel(app);
    pick_size_unit(&mut p, Unit::Inches);
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(300.0)));
    assert!(p.app().session.replace_document(0, saved));
    p.frame();
    assert_eq!(p.value("Width"), Some(pt(300.0)));
}

/// Other anchors of the same path are another selection, whose W and H show in the General unit.
#[test]
fn a_unit_picked_for_some_anchors_does_not_carry_to_others() {
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    let corners = [[50, 100], [150, 100], [150, 200], [30, 250]].map(|[x, y]| json!({"x": x, "y": y}));
    let id = app.run("path.create", json!({"anchors": corners, "closed": false})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1]]})).unwrap();
    let mut p = panel(app);
    pick_size_unit(&mut p, Unit::Inches);
    assert_eq!(p.value("Width"), Some(Unit::Inches.format(100.0)));
    p.app().run("select.anchors", json!({"id": id, "anchors": [[0, 2], [0, 3]], "mode": "set"})).unwrap();
    p.frame();
    assert_eq!(p.value("Width"), Some(pt(120.0)));
    p.app().run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    p.frame();
    assert_eq!(p.value("Width"), Some(pt(100.0)), "the first selection does not get the unit back");
}

/// Shift+F10 in the Artboard tool's H field opens the units, and a pick there leaves the artboard's size.
#[test]
fn the_artboard_tools_height_offers_units_from_the_keyboard() {
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;
    use egui::{Key, Modifiers};
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    let mut p = panel(app);
    p.access_role("Height", Role::SPIN_BUTTON, AccessActionKind::Focus);
    p.key(Key::F10, Modifiers::SHIFT);
    p.click_menu_item("Millimeters");
    assert_eq!(p.value("Height").as_deref(), Some("105.8333 mm"));
    assert_eq!(p.app().session.active().unwrap().doc.artboards[0].rect.height(), 300.0);
}

/// Picking the General unit from the menu, Feet & Inches too, ends the choice. So does another General unit: going back
/// to the first one does not bring the picked unit back.
#[test]
fn picking_the_general_unit_or_changing_it_ends_the_choice() {
    let mut app = new_app();
    set_pref(&mut app, "sizeUnitMenu", true);
    app.run("document.setUnits", json!({"units": "Feet & Inches"})).unwrap();
    assert_eq!(app.session.general_unit(), Unit::FeetInches);
    app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 1000, "height": 72})).unwrap();
    let mut p = panel(app);
    let general = p.value("Width");
    // Feet and Feet & Inches show the same text, so another unit has to show the choice.
    pick_size_unit(&mut p, Unit::Yards);
    assert_ne!(p.value("Width"), general);
    pick_size_unit(&mut p, Unit::FeetInches);
    assert_eq!(p.value("Width"), general);

    pick_size_unit(&mut p, Unit::Inches);
    assert_ne!(p.value("Width"), general);
    for units in ["Millimeters", "Feet & Inches"] {
        p.app().run("document.setUnits", json!({"units": units})).unwrap();
        p.frame();
    }
    assert_eq!(p.value("Width"), general);
}

/// With Right-Click W or H to Choose a Unit off, the default, a right click on W opens the text editing commands. Turning
/// it off ends a choice made while it was on.
#[test]
fn w_and_h_keep_their_edit_menu_with_the_unit_preference_off() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    assert!(!app.session.prefs.size_unit_menu, "off by default");
    app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 144, "height": 72})).unwrap();
    let mut p = panel(app);
    p.secondary_click_role("Width", Role::SPIN_BUTTON);
    p.frame();
    assert!(p.shows_role("Select All", Role::MENU_ITEM), "the text editing commands");
    assert!(!p.shows_role("Inches", Role::MENU_ITEM_RADIO), "no units");

    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 144, "height": 72})).unwrap();
    set_pref(&mut app, "sizeUnitMenu", true);
    let mut p = panel(app);
    pick_size_unit(&mut p, Unit::Inches);
    set_pref(&mut p.app(), "sizeUnitMenu", false);
    p.frame();
    assert_eq!(p.value("Width"), Some(pt(144.0)));
}

/// #11356: X, Y, W and H show a length with the document unit's decimals, three in points and four in millimeters, in
/// the panel, the Control bar and the Artboard tool's fields; a typed change of 0.001 mm resizes the selection.
#[test]
fn length_fields_show_the_document_units_decimals() {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100.1234})).unwrap();
    let mut p = panel(app);
    assert_eq!(p.value("Height"), Some("100.123 pt".to_owned()), "points show three decimals");
    p.app().run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    p.frame();
    assert_eq!(p.value("Width"), Some("35.2778 mm".to_owned()), "millimeters show four decimals");
    p.type_into("Width", "35.2788");
    let width = p.app().selection_box().unwrap().rect.width();
    assert!((width - 35.2788 * 72.0 / 25.4).abs() < 1e-6, "a 0.001 mm change resizes the selection: {width}");

    let mut app = new_app();
    app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    let mut p = Panel::new(app, bar);
    p.room(egui::vec2(1600.0, 200.0));
    assert_eq!(p.value("Width"), Some("35.2778 mm".to_owned()), "the Control bar");

    let mut app = new_app();
    app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    let p = panel(app);
    assert_eq!(p.value("Width"), Some("105.8333 mm".to_owned()), "the Artboard tool's fields");
}

/// With Smaller Steps for X, Y, W and H in Large Units on, the Up arrow moves the fields by 0.1 cm and by 1 mm in the
/// panel, the Control bar and the Artboard tool's fields. With it off, the default, both units step by 1. The rulers are
/// the document's: on its own ruler an artboard keeps its X wherever it moves.
#[test]
fn the_length_fields_step_by_their_units_own_step_with_the_preference_on() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let stepped = |p: &mut Panel, name: &str| {
        p.type_into(name, "5");
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::ArrowUp, Modifiers::NONE);
        p.numeric_role(name, Role::SPIN_BUTTON).and_then(|n| n.value).unwrap()
    };
    assert!(!new_app().session.prefs.transform_unit_steps, "off by default");
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    let fields: [(&str, &str, Draw); _] =
        [("the panel", "selection", show), ("the Control bar", "selection", bar), ("the Artboard tool's fields", "artboard", show)];
    for (place, tool, draw) in fields {
        for (on, units, step) in [(false, "Centimeters", 1.0), (true, "Centimeters", 0.1), (true, "Millimeters", 1.0)] {
            let mut app = new_app();
            app.run("document.setUnits", json!({"units": units})).unwrap();
            app.run("view.globalRulers", json!({"global": true})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
            app.run("tool.select", json!({"tool": tool})).unwrap();
            set_pref(&mut app, "transformUnitSteps", on);
            let mut p = Panel::new(app, draw);
            p.room(egui::vec2(1600.0, 900.0));
            for name in ["X position", "Width"] {
                let value = stepped(&mut p, name);
                assert!((value - 5.0 - step).abs() < 1e-6, "{place}, {name} in {units}, preference {on}: {value}");
            }
        }
    }
}

/// #11696: in a document measured in pixels, a W or H typed with a fraction of a pixel sizes a rectangle exactly, in the
/// panel and the Control bar, with View › Snap to Pixel off and on: Snap to Pixel moves only what the pointer draws or
/// drags.
#[test]
fn a_typed_fraction_of_a_pixel_sizes_a_rectangle_with_snap_to_pixel_off_or_on() {
    for snap in [false, true] {
        for in_bar in [false, true] {
            let mut app = new_app();
            app.run("document.setUnits", json!({"units": "Pixels"})).unwrap();
            app.ui.view.snap_to_pixel = snap;
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
            let mut p = if in_bar { Panel::new(app, bar) } else { panel(app) };
            p.room(egui::vec2(1600.0, 400.0));
            p.type_into("Width", "0.5");
            p.type_into("Height", "0.6 px");
            let size = p.app().selection_box().unwrap().rect.size();
            let at = format!("Snap to Pixel {snap}, Control bar {in_bar}");
            assert!((size.width - 0.5).abs() < 1e-9 && (size.height - 0.6).abs() < 1e-9, "{at}: {size:?}");
            assert_eq!((p.value("Width"), p.value("Height")), (Some("0.5 px".to_owned()), Some("0.6 px".to_owned())), "{at}");
        }
    }
}

#[test]
fn typing_a_page_width_reports_pixel_alignment_when_the_shape_snaps() {
    for (shape, snaps) in [("shape.rectangle", true), ("shape.ellipse", false)] {
        let mut app = new_app();
        app.run(shape, json!({"x": 100, "y": 100, "width": 11, "height": 50})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        app.run("object.setPixelAligned", json!({"on": true})).unwrap();
        app.ui.transform_panel.reference_point = 4;
        let mut p = panel(app);
        p.type_into("Width", "22");
        let app = p.app();
        assert_eq!(app.ui.status.contains("Pixel alignment takes precedence"), snaps, "{shape}: {}", app.ui.status);
        let size = app.session.selection_page_bounds().unwrap();
        assert!((size.width() - 22.0).abs() < 1e-9, "{shape}: {size:?}");
    }
}
