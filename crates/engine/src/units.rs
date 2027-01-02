//! Units (Preferences ▸ Units): the unit every length the UI shows and reads is in.
//!
//! General (rulers, positions, sizes, dialog distances, canvas readouts) is the active document's
//! units, so they travel with the file: Document Setup (`document.setUnits`) changes them, and
//! Preferences ▸ Units ▸ General changes them too and is also the units new documents start in (and
//! the unit shown while no document is open). Stroke (weights, dashes), Type (sizes and baseline
//! shift) and East Asian Type (leading in the Character controls) are application preferences. The
//! current workspace may set its own General, Stroke and Type units ([`UnitOverrides`]), which are
//! used in place of the document's units and those preferences while it is current; the document
//! keeps its units. Typed values with a unit ("5 mm", "12 pt", "13 Q") work in any unit.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use vectorcraft_doc::Unit;

use crate::{Result, Session};

/// The units a workspace uses in place of Preferences ▸ Units ▸ General, Stroke and Type (Window ▸
/// Workspace ▸ Workspace Options…). Each is `None` to follow its preference (General: the
/// document's units). Saved as the preference keys (`millimeters`, or `q` for Type); an unsupported
/// value reads as `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UnitOverrides {
    /// Units ▸ General.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "write_unit", deserialize_with = "read_unit")]
    pub general: Option<Unit>,
    /// Units ▸ Stroke.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "write_unit", deserialize_with = "read_unit")]
    pub stroke: Option<Unit>,
    /// Units ▸ Type.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none", serialize_with = "write_unit", deserialize_with = "read_type_unit")]
    pub type_size: Option<Unit>,
}

impl UnitOverrides {
    /// Whether every unit follows its preference.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The unit set for `m`; `None` when it follows the preference, and always for East Asian Type.
    pub fn get(&self, m: Measure) -> Option<Unit> {
        match m {
            Measure::General => self.general,
            Measure::Stroke => self.stroke,
            Measure::Type => self.type_size,
            Measure::AsianType => None,
        }
    }

    /// Set the unit `name` names for `m` (`None` follows the preference). An error, and nothing
    /// changes, for East Asian Type, or for a unit the requested measure does not offer.
    pub fn set(&mut self, m: Measure, name: Option<&str>) -> std::result::Result<(), String> {
        let slot = match m {
            Measure::General => &mut self.general,
            Measure::Stroke => &mut self.stroke,
            Measure::Type => &mut self.type_size,
            Measure::AsianType => return Err(format!("a workspace does not set the {} unit", m.name())),
        };
        *slot = if let Some(name) = name {
            let unit = if m == Measure::Type { named_type_unit(name) } else { Unit::named(name) };
            Some(unit.ok_or_else(|| format!("unknown unit `{name}`"))?)
        } else {
            None
        };
        Ok(())
    }
}

fn write_unit<S: Serializer>(unit: &Option<Unit>, s: S) -> std::result::Result<S::Ok, S::Error> {
    unit.map(Unit::key).serialize(s)
}

fn read_unit<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Unit>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().and_then(Unit::named))
}

fn read_type_unit<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Unit>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().and_then(named_type_unit))
}

/// Resolve a Type preference or workspace unit by name. Type offers the standard units and Q.
pub fn named_type_unit(name: &str) -> Option<Unit> {
    Unit::named_east_asian(name).filter(|unit| *unit != Unit::Ha)
}

/// Which Units preference a length follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    General,
    Stroke,
    Type,
    AsianType,
}

impl Measure {
    /// Its name in `prefs.list` (`measure`).
    pub fn name(self) -> &'static str {
        match self {
            Measure::General => "general",
            Measure::Stroke => "stroke",
            Measure::Type => "type",
            Measure::AsianType => "asianType",
        }
    }

    /// The preference that picks its unit.
    pub fn pref_key(self) -> &'static str {
        match self {
            Measure::General => "unitsGeneral",
            Measure::Stroke => "unitsStroke",
            Measure::Type => "unitsType",
            Measure::AsianType => "unitsAsianType",
        }
    }
}

/// The unit a Units preference value names (points when it names none).
pub(crate) fn pref_unit(value: &str) -> Unit {
    Unit::named(value).unwrap_or_default()
}

impl Session {
    /// The unit lengths of kind `m` show in and bare numbers typed for them are read in: the
    /// current workspace's ([`Session::unit_overrides`]) when it sets one, else the preference's.
    pub fn unit(&self, m: Measure) -> Unit {
        if let Some(u) = self.unit_overrides.get(m) {
            return u;
        }
        match m {
            Measure::General => self.active().map_or_else(|| self.default_units(), |d| d.doc.units),
            Measure::Stroke => pref_unit(&self.prefs.units_stroke),
            Measure::Type => named_type_unit(&self.prefs.units_type).unwrap_or_default(),
            Measure::AsianType => Unit::named_east_asian(&self.prefs.units_asian_type).unwrap_or_default(),
        }
    }

    /// The General unit: the current workspace's when it sets one, else the active document's units
    /// (Preferences ▸ Units ▸ General without one).
    pub fn general_unit(&self) -> Unit {
        self.unit(Measure::General)
    }

    /// How far an arrow key moves art, in points: the current workspace's
    /// ([`Session::keyboard_increment_override`]) when it sets one, else Preferences ▸ General ▸
    /// Keyboard Increment.
    pub fn keyboard_increment(&self) -> f64 {
        self.keyboard_increment_override.unwrap_or(self.prefs.keyboard_increment)
    }

    /// Units ▸ Type: the unit type sizes and baseline shift show in.
    pub fn type_unit(&self) -> Unit {
        self.unit(Measure::Type)
    }

    /// Units ▸ East Asian Type: the unit used by Leading in the Character controls.
    pub fn east_asian_type_unit(&self) -> Unit {
        self.unit(Measure::AsianType)
    }

    /// Preferences ▸ Units ▸ General: the units new documents start in.
    pub fn default_units(&self) -> Unit {
        pref_unit(&self.prefs.units_general)
    }

    /// Set the active document's units (one undo step, as Document Setup does; none when they
    /// already are `u`).
    pub(crate) fn set_document_units(&mut self, u: Unit) -> Result<()> {
        if self.doc()?.doc.units == u {
            return Ok(());
        }
        self.edit("Document Setup", |d, _| {
            d.units = u;
            Ok(())
        })
    }
}
