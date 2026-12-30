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

use crate::{VectorcraftApp, fields}; // PLAN: assumed `fields` is the module of wg.S8

include!("../tests/support/tests/numfields.rs");

/// Points per inch of the documents the fields below measure.
const PPI: f64 = 72.0;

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
