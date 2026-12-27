//! What the dialogs and panels of this crate use of the app's `dialogs::rearrange_artboards`.

use craft::ui::runtime::env::UnitKind;
use vectorcraft_doc::Unit;

/// The length unit a document unit shows as.
pub fn length_kind(unit: Unit) -> UnitKind {
    match unit {
        Unit::Picas => UnitKind::Picas,
        Unit::Inches => UnitKind::Inches,
        Unit::Millimeters => UnitKind::Millimetres,
        Unit::Centimeters => UnitKind::Centimetres,
        Unit::Pixels => UnitKind::Pixels,
        Unit::Meters => UnitKind::Metres,
        Unit::Yards => UnitKind::Yards,
        Unit::Feet | Unit::FeetInches => UnitKind::Feet,
        _ => UnitKind::Points,
    }
}
