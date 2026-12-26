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

const INVALID: &str = "`material` must hold valid surface parameters, including roughness and metallic from 0 to 1";

/// The scalar shading values of a validated surface, defaulting omitted values as before.
fn parse(v: &Value) -> Result<Material, String> {
    let surface = parse_surface(v)?;
    Material::new(surface.roughness, surface.metallic).ok_or_else(|| INVALID.into())
}

fn parse_surface(v: &Value) -> Result<vectorcraft_doc::SurfaceMaterial, String> {
    if !v.is_object() {
        return Err(INVALID.into());
    }
    let surface: vectorcraft_doc::SurfaceMaterial = serde_json::from_value(v.clone()).map_err(|_| INVALID.to_string())?;
    if !surface.valid() {
        return Err(INVALID.into());
    }
    Ok(surface)
}

/// A material applied from a library, with explicit base color or texture maps.
pub(crate) fn surface(id: &str, p: &Value) -> Option<vectorcraft_doc::SurfaceMaterial> {
    if !TAKES_MATERIAL.contains(&id) {
        return None;
    }
    let surface = parse_surface(p.get(MATERIAL)?).ok()?;
    (surface.base_color.is_some() || !surface.maps.is_empty() || surface.emissive != [0.0; 3] || surface.unlit).then_some(surface)
}

/// Check the material in 3D effect `id`'s parameters `p`: `material`, when given to one of the
/// effects in [`TAKES_MATERIAL`], is one [`parse`] takes. The 3D (Classic) effects refuse it as a
/// parameter they do not take.
pub(crate) fn validate(id: &str, p: &Value) -> Result<(), String> {
    match p.get(MATERIAL).filter(|_| TAKES_MATERIAL.contains(&id)) {
        Some(v) => {
            parse(v)?;
            if surface(id, p).is_some()
                && !matches!(p.get(super::RENDER).and_then(|r| r.get("mode")).and_then(Value::as_str), Some("rendered" | "wireframe"))
            {
                return Err("A library surface requires Rendered or Wireframe mode".into());
            }
            Ok(())
        }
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
