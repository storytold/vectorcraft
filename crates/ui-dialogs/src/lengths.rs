//! The document's units as the framework's length fields take them.

use craft::ui::runtime::env::{LengthUnits, UnitKind};
use vectorcraft_doc::Unit;

use crate::VectorcraftApp;

/// Pixels per inch that sizes a `Pixels` length: a pixel is a point.
const PIXELS_PER_INCH: f64 = 72.0;

/// The framework's unit for document unit `unit`.
pub fn unit_kind(unit: Unit) -> UnitKind {
    match unit {
        Unit::Points => UnitKind::Points,
        Unit::Picas => UnitKind::Picas,
        Unit::Inches => UnitKind::Inches,
        Unit::Millimeters => UnitKind::Millimetres,
        Unit::Centimeters => UnitKind::Centimetres,
        Unit::Pixels => UnitKind::Pixels,
        Unit::FeetInches => UnitKind::FeetInches,
        Unit::Feet => UnitKind::Feet,
        Unit::Yards => UnitKind::Yards,
        Unit::Meters => UnitKind::Metres,
        Unit::Q => UnitKind::Q,
        Unit::Ha => UnitKind::Ha,
    }
}

/// The unit of a bare number in a field that shows `shown` while Numbers Without Units Are Points is on: points in a
/// picas field. None where the number is in the field's own unit.
pub fn bare_unit(shown: UnitKind) -> Option<UnitKind> {
    (shown == UnitKind::Picas).then_some(UnitKind::Points)
}

/// `lengths` with `bare_points` (Numbers Without Units Are Points) applied: a bare number in a picas
/// field counts as points.
pub fn bare_points(lengths: LengthUnits, on: bool) -> LengthUnits {
    match bare_unit(lengths.shown) {
        Some(unit) if on => lengths.bare_in(unit),
        _ => lengths,
    }
}

/// Lengths stored in points and shown in `unit`, a bare number read as Numbers Without Units Are Points says.
pub fn lengths(app: &VectorcraftApp, unit: Unit) -> LengthUnits {
    bare_points(LengthUnits::new(UnitKind::Points, unit_kind(unit), PIXELS_PER_INCH), app.session().prefs.numbers_without_units_are_points)
}

/// The document's General unit as the lengths its fields show.
pub fn general_lengths(app: &VectorcraftApp) -> LengthUnits {
    lengths(app, app.session().general_unit())
}
