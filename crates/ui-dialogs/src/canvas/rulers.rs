//! What the dialogs and panels of this crate use of the app's `canvas::rulers`.

pub use crate::lengths::{general_lengths, unit_kind};

use craft::ui::runtime::env::UnitKind;
use vectorcraft_doc::Unit;

/// Length fields use [`Unit::decimals`] for document units and the framework's maximum for other values of `kind`.
pub fn length_decimals(kind: UnitKind) -> usize {
    Unit::EAST_ASIAN.iter().rev().copied().find(|unit| unit_kind(*unit) == kind).map_or(*kind.decimals().end(), Unit::decimals)
}
