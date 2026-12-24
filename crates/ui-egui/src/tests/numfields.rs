//! The app's own number-field rules over the framework's `NumberField`: the size codec's percentage rule, the
//! Numbers Without Units Are Points preference, and the commit of typed text before the canvas acts on a press.

use std::cell::RefCell;
use std::rc::Rc;

use craft::behavior::NumberCodec;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::runtime::env::{Env, LengthUnits, UnitKind, Units};
use craft::ui::testing::Fixture;
use craft::ui::text::NumberField;
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;

use super::scrub::window;
use crate::{VectorcraftApp, fields}; // PLAN: assumed `fields` is the module of wg.S8

/// Points per inch of the documents the fields below measure.
const PPI: f64 = 72.0;
/// How far two lengths may differ and still count as the same.
const SAME: f64 = 1e-6;

/// A length field keeping `start` points and showing `lengths`, with the codec `codec` builds from the env's units (it
/// reads the shown unit, as a length field's codec does): focus it, replace its text with `text` and press Enter. → The
/// value the field holds afterwards, in points.
fn typed(start: f64, text: &str, lengths: LengthUnits, codec: impl Fn(&Units) -> NumberCodec + 'static) -> Option<f64> {
    let value = Rc::new(RefCell::new(Some(start)));
    let shared = value.clone();
    let mut fixture = Fixture::new(move |ui| {
        let codec = codec(&Env::of(ui).units());
        NumberField::length("Width", Bind::bound(&mut *shared.borrow_mut()), lengths).codec(codec).id_salt("width").show(ui);
    });
    fixture.settle();
    let at = fixture.shown().center();
    fixture.click_at(at).idle(2).key(Key::A, Modifiers::COMMAND).type_text(text).idle(1).key(Key::Enter, Modifiers::NONE).idle(2);

    *value.borrow()
}

/// `typed` in a field that stores points and shows `shown`, reading with the size codec.
fn typed_in_size(shown: UnitKind, text: &str) -> Option<f64> {
    let lengths = LengthUnits::new(UnitKind::Points, shown, PPI);
    typed(PPI, text, lengths, move |units| fields::size_codec(units, lengths))
}

#[test]
fn a_percentage_typed_in_a_field_is_a_share_of_the_value_before_it() {
    let got = typed_in_size(UnitKind::Centimetres, "3cm*50%").expect("the field reads `3cm*50%`");
    let want = 1.5 / 2.54 * PPI;
    assert!((got - want).abs() < SAME, "{got} points, not {want}");
}

/// #11356: a size field shows a length with the document unit's decimals, four in millimeters and three in points.
#[test]
fn a_size_field_shows_the_document_units_decimals() {
    let shown = |unit: UnitKind| {
        let lengths = LengthUnits::new(UnitKind::Points, unit, PPI);
        let mut fixture = Fixture::new(move |ui| {
            fields::size_field(ui, "Width", Some(100.1234), lengths).id_salt("width").show(ui);
        });
        fixture.settle();
        fixture.texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>()
    };
    let mm = shown(UnitKind::Millimetres);
    assert!(mm.windows(2).any(|t| t == ["35.3213", "mm"]), "millimeters show four decimals: {mm:?}");
    let pt = shown(UnitKind::Points);
    assert!(pt.windows(2).any(|t| t == ["100.123", "pt"]), "points show three decimals: {pt:?}");
    for (kind, suffix) in [(UnitKind::Q, "Q"), (UnitKind::Ha, "H")] {
        let text = shown(kind);
        assert!(text.windows(2).any(|pair| pair == ["141.285", suffix]), "{kind:?} shows three decimals: {text:?}");
    }
}

/// Preferences › Units › Numbers Without Units Are Points (#394): on (the default), a bare number typed into a picas
/// field is points and a typed unit still wins; off, it is picas. Any other unit's field reads it in its own unit.
#[test]
fn bare_numbers_in_picas_fields_are_points_when_the_preference_says_so() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let mut read = |on: bool, shown: UnitKind, text: &str| {
        app.run("prefs.set", json!({"key": "numbersWithoutUnitsArePoints", "value": on})).expect("the preference is set");
        let flag = app.session.prefs.numbers_without_units_are_points;
        assert_eq!(flag, on, "the preference reads back");
        let lengths = LengthUnits::new(UnitKind::Points, shown, PPI);
        typed(PPI, text, lengths, move |units| NumberCodec::new(units.length_reader(fields::bare_points(lengths, flag)), 2)).expect(text)
    };
    let (picas, mm) = (UnitKind::Picas, UnitKind::Millimetres);
    let mm_pt = |n: f64| n / 25.4 * PPI;
    let cases = [
        (true, picas, "12", 12.0, "points in a picas field"),
        (true, picas, "2p6", 30.0, "picas and points as typed"),
        (true, picas, "1in", 72.0, "a typed unit wins"),
        (true, picas, "10+5", 15.0, "arithmetic in points too"),
        (true, picas, "10x2", 20.0, "x multiplies (#8435)"),
        (true, mm, "2 x 3", mm_pt(6.0), "x multiplies in millimetres"),
        (true, mm, "12", mm_pt(12.0), "a millimetre field keeps millimetres"),
        (false, picas, "12", 12.0 * 12.0, "off: picas"),
        (false, mm, "12", mm_pt(12.0), "off: millimetres"),
    ];
    for (on, shown, text, want, why) in cases {
        let got = read(on, shown, text);
        assert!((got - want).abs() < SAME, "{why}: `{text}` gave {got}, not {want}");
    }
}

/// Text typed into the Transform panel's W field is committed in the frame of a press elsewhere, before the canvas
/// acts on the press: a click that selects another object must not get the typed value.
#[test]
fn a_press_on_the_canvas_commits_to_the_object_being_edited() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).expect("a document");
    // The big rectangle first, so the small one drawn after it is the selection; the click below lands on the big one.
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 300})).expect("the big rectangle");
    let big = app.session.doc().map(|d| d.selection.objects.clone()).expect("a document");
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).expect("the small rectangle");
    let small = app.session.doc().map(|d| d.selection.objects.clone()).expect("a document");
    let width = |app: &VectorcraftApp, ids: &_| app.session.transform_box(ids).map(|b| b.rect.width());
    assert_eq!(width(&app, &small), Some(100.0));

    let app = Rc::new(RefCell::new(app));
    let shared = app.clone();
    let mut fixture = Fixture::new(move |ui| window(&mut shared.borrow_mut(), ui));
    // A window as large as the scrub tests', with the docked Transform panel; the fixture's own room is too small for it.
    fixture.room(egui::vec2(1600.0, 900.0)).settle();
    // The W field shows the label "W" and is named "Width"; a click on it focuses the field.
    let label = fixture.by_label("Width").expect("the Transform panel shows the W field");
    fixture.click(&label).idle(2).key(Key::A, Modifiers::COMMAND).type_text("42").idle(1);
    // A point of the big rectangle away from the small one, where the canvas shows it.
    let canvas = app.borrow().canvas_view().expect("the canvas is laid out").to_screen(craft_geom::Point::new(250.0, 200.0));
    fixture.click_at(canvas).idle(3);

    let app = app.borrow();
    assert_eq!(width(&app, &small), Some(42.0), "the typed value went to the object being edited");
    assert_eq!(width(&app, &big), Some(400.0), "the object the press selected is unchanged");
    assert_eq!(app.session.doc().ok().map(|d| d.selection.objects.clone()), Some(big), "the press selected the other object");
}

/// A Liquify Intensity typed in the Properties panel's Tool Options is set before the canvas acts on the press that
/// ends the edit: a click's dab distorts the art as it does when the intensity was set beforehand.
#[test]
fn a_press_on_the_canvas_brushes_at_the_liquify_intensity_being_typed() {
    enum EndEdit {
        CanvasPress,
        Escape,
        CloseProperties,
        HidePanels { command: &'static str, press_at: Option<egui::Pos2> },
        PeekProperties { command: &'static str, dismiss: bool, press_at: Option<egui::Pos2> },
    }

    // The rectangle's width after one Bloat click just inside its left edge.
    let dab = |stored: f64, typed: Option<&str>, end: EndEdit| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).expect("a document");
        app.session.execute("shape.rectangle", &json!({"x": 150, "y": 50, "width": 200, "height": 200})).expect("the rectangle");
        let ids = app.session.doc().map(|d| d.selection.objects.clone()).expect("a document");
        app.session.execute("select.set", &json!({"ids": []})).expect("nothing selected");
        app.select_tool("bloat");
        app.run("tool.setOption", json!({"key": "intensity", "value": stored})).expect("the intensity is set");
        app.run("window.panel", json!({"panel": "properties", "open": true})).expect("the Properties panel opens");
        let app = Rc::new(RefCell::new(app));
        let shared = app.clone();
        let mut fixture = Fixture::new(move |ui| window(&mut shared.borrow_mut(), ui));
        fixture.room(egui::vec2(1600.0, 900.0)).settle();
        if let EndEdit::PeekProperties { command, .. } = end {
            app.borrow_mut().run(command, json!({})).expect("the shell hides the panels");
            fixture.idle(2);
            assert!(fixture.by_label("Intensity").is_none(), "Properties is hidden");
            app.borrow_mut().run("window.panels.peek", json!({"side": "right"})).expect("the Properties dock peeks");
            fixture.idle(2);
            assert!(fixture.by_label("Intensity").is_some(), "the peek shows Properties");
        }
        if let Some(text) = typed {
            let label = fixture.by_label("Intensity").expect("the Properties panel shows Intensity");
            fixture.click(&label).idle(2).key(Key::A, Modifiers::COMMAND).type_text(text).idle(1);
        }
        match end {
            EndEdit::CanvasPress => {}
            EndEdit::Escape => {
                fixture.key(Key::Escape, Modifiers::NONE).idle(1);
            }
            EndEdit::CloseProperties => {
                app.borrow_mut()
                    .run("window.panel", json!({"panel": "properties", "open": false, "toggle": true}))
                    .expect("the Properties panel closes");
                // Press in the next pass, before an idle pass can discard the draft.
            }
            EndEdit::HidePanels { command, press_at } => {
                app.borrow_mut().run(command, json!({})).expect("the shell queues a visibility change");
                if press_at.is_none() {
                    // The controls find the canvas position after the shell lays it out without panels.
                    fixture.idle(2);
                }
            }
            EndEdit::PeekProperties { dismiss, press_at, .. } => {
                if dismiss {
                    app.borrow_mut().run("window.panels.peek", json!({"side": null})).expect("the shell queues the end of the peek");
                    if press_at.is_none() {
                        // Tab's reveal can change the canvas position. Measure the dismissed layout
                        // without a draft, then press there on the first pass in the actual cases.
                        fixture.idle(2);
                    }
                }
            }
        }
        let inside = match end {
            EndEdit::HidePanels { press_at: Some(at), .. } | EndEdit::PeekProperties { press_at: Some(at), .. } => at,
            _ => app.borrow().canvas_view().expect("the canvas is laid out").to_screen(craft_geom::Point::new(170.0, 150.0)),
        };
        fixture.frame(vec![
            egui::Event::PointerMoved(inside),
            egui::Event::PointerButton { pos: inside, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ]);
        match end {
            EndEdit::CloseProperties => {
                assert!(fixture.by_label("Intensity").is_none(), "closing Properties hides Intensity");
            }
            EndEdit::PeekProperties { dismiss, .. } => {
                assert_eq!(fixture.by_label("Intensity").is_none(), dismiss, "the reveal's visibility during the press");
            }
            _ => {}
        }
        fixture.release_at(inside).idle(3);
        let app = app.borrow();
        let width = app.session.transform_box(&ids).map(|b| b.rect.width()).expect("the rectangle is there");
        (width, inside)
    };
    let (weak, strong) = (dab(0.1, None, EndEdit::CanvasPress).0, dab(0.9, None, EndEdit::CanvasPress).0);
    assert!((weak - strong).abs() > SAME, "the click's dab depends on the intensity: {weak} and {strong}");
    assert_eq!(dab(0.1, Some("90"), EndEdit::CanvasPress).0, strong, "the typed intensity applies to the press that ends the edit");
    assert_eq!(dab(0.1, Some("90"), EndEdit::Escape).0, weak, "an intensity canceled with Escape does not apply");
    let weak_after_close = dab(0.1, None, EndEdit::CloseProperties).0;
    let strong_after_close = dab(0.9, None, EndEdit::CloseProperties).0;
    assert!((weak_after_close - strong_after_close).abs() > SAME, "intensity still affects the dab with Properties closed");
    assert_eq!(dab(0.1, Some("90"), EndEdit::CloseProperties).0, weak_after_close, "the dab uses the stored intensity after Properties closes");
    for command in ["window.dock", "window.panels"] {
        let (_, at) = dab(0.1, None, EndEdit::HidePanels { command, press_at: None });
        let press_now = || EndEdit::HidePanels { command, press_at: Some(at) };
        let stored = dab(0.1, None, press_now()).0;
        let strong = dab(0.9, None, press_now()).0;
        assert!((stored - strong).abs() > SAME, "{command}: the press reaches the artwork in the shell's first pass");
        assert_eq!(dab(0.1, Some("90"), press_now()).0, stored, "{command} hides the draft in the press pass");
        for dismiss in [false, true] {
            let (_, at) = dab(0.1, None, EndEdit::PeekProperties { command, dismiss, press_at: None });
            let peek = || EndEdit::PeekProperties { command, dismiss, press_at: Some(at) };
            let weak = dab(0.1, None, peek()).0;
            let strong = dab(0.9, None, peek()).0;
            assert!((weak - strong).abs() > SAME, "{command}: the press reaches the artwork, dismissed: {dismiss}");
            let want = if dismiss { weak } else { strong };
            assert_eq!(
                dab(0.1, Some("90"), peek()).0,
                want,
                "{command}: the first dab uses the draft only while Properties peeks, dismissed: {dismiss}"
            );
        }
    }
}

/// The Transform panel's W field keeps the focus after Enter commits a typed width and after Up steps it. Cmd+Z then
/// undoes that change in the document and Shift+Cmd+Z redoes it (#10824), instead of the field's own text history
/// taking the keys and leaving the document's step in place.
#[test]
fn undo_in_a_focused_field_undoes_the_committed_and_stepped_width() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).expect("a document");
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).expect("the rectangle");
    let app = Rc::new(RefCell::new(app));
    let shared = app.clone();
    let mut fixture = Fixture::new(move |ui| window(&mut shared.borrow_mut(), ui));
    fixture.room(egui::vec2(1600.0, 900.0)).settle();
    // Each key reaches the app as the host gives it: the app's keymap first, then the commands the key fired. Two
    // seconds pass before each key, so the field's text history has closed its last step, as between a person's keys.
    let press = |fixture: &mut Fixture, key: Key, modifiers: Modifiers| {
        crate::testing::fixture_input(&mut app.borrow_mut(), fixture);
        fixture.advance(2.0).idle(1).key(key, modifiers);
        for _ in 0..2 {
            crate::testing::fixture_input(&mut app.borrow_mut(), fixture);
            fixture.idle(1);
        }
    };
    let width = || {
        let app = app.borrow();
        app.session.doc().ok().and_then(|d| app.session.transform_box(&d.selection.objects)).map(|b| b.rect.width())
    };
    let label = fixture.by_label("Width").expect("the Transform panel shows the W field");
    fixture.click(&label).idle(2).key(Key::A, Modifiers::COMMAND).type_text("42").idle(1);
    press(&mut fixture, Key::Enter, Modifiers::NONE);
    assert_eq!(width(), Some(42.0), "Enter commits the typed width");
    press(&mut fixture, Key::Z, Modifiers::COMMAND);
    assert_eq!(width(), Some(100.0), "Cmd+Z undoes the typed width");
    press(&mut fixture, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(width(), Some(42.0), "Shift+Cmd+Z redoes it");
    press(&mut fixture, Key::ArrowUp, Modifiers::NONE);
    assert_eq!(width(), Some(43.0), "Up steps the width by one point");
    press(&mut fixture, Key::Z, Modifiers::COMMAND);
    assert_eq!(width(), Some(42.0), "Cmd+Z undoes the step");
}
