//! The 3D and Materials panel's Materials › Properties: a 3D effect's Roughness and Metallic, the
//! `material` parameter.
use serde_json::Value;
use vectorcraft_three_d::Material;

use super::{EXTRUDE, INFLATE, ROTATE};

/// The parameter that holds a 3D effect's material: an object of `roughness` and `metallic`,
/// each a number from 0 to 1.
pub const MATERIAL: &str = "material";

/// The 3D effects that take [`MATERIAL`]: the 3D and Materials panel's Extrude & Bevel, Revolve,
/// Inflate and Rotate. The 3D (Classic) effects have their own surfaces.
const TAKES_MATERIAL: [&str; 4] = [EXTRUDE, crate::REVOLVE, INFLATE, ROTATE];

const INVALID: &str = "`material` must be an object holding only `roughness` and `metallic`, each a number from 0 to 1";

/// The material `v` holds: each of `roughness` and `metallic` it gives, the default
/// ([`Material::DEFAULT`]) for each it leaves out. An error for anything else: a value that is not
/// an object, another key, or a value that is not a number from 0 to 1.
fn parse(v: &Value) -> Result<Material, String> {
    let fields = v.as_object().ok_or(INVALID)?;
    if fields.keys().any(|k| k != "roughness" && k != "metallic") {
        return Err(INVALID.into());
    }
    let number = |key: &str, default: f64| match fields.get(key) {
        None => Ok(default),
        Some(v) => v.as_f64().filter(|n| n.is_finite() && (0.0..=1.0).contains(n)).ok_or(INVALID),
    };
    let d = Material::DEFAULT;
    Material::new(number("roughness", d.roughness())?, number("metallic", d.metallic())?).ok_or_else(|| INVALID.into())
}

/// Check the material in 3D effect `id`'s parameters `p`: `material`, when given to one of the
/// effects in [`TAKES_MATERIAL`], is one [`parse`] takes. The 3D (Classic) effects refuse it as a
/// parameter they do not take.
pub(crate) fn validate(id: &str, p: &Value) -> Result<(), String> {
    match p.get(MATERIAL).filter(|_| TAKES_MATERIAL.contains(&id)) {
        Some(v) => parse(v).map(|_| ()),
        None => Ok(()),
    }
}

/// The material parameters `p` hold, for the view every 3D effect shares: a loaded `material`
/// that [`validate`] would refuse is the default. The 3D (Classic) effects do not shade with it.
pub(crate) fn read(p: &Value) -> Material {
    p.get(MATERIAL).and_then(|v| parse(v).ok()).unwrap_or_default()
}

/// The material 3D effect `id` with parameters `p` exports with: [`read`] for the effects in
/// [`TAKES_MATERIAL`], the default for the others.
pub(crate) fn of(id: &str, p: &Value) -> Material {
    if TAKES_MATERIAL.contains(&id) { read(p) } else { Material::DEFAULT }
}
