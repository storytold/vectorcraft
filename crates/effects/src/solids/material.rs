//! The 3D and Materials panel's Materials › Properties: a 3D effect's Roughness and Metallic, the
//! `material` parameter.
use std::borrow::Cow;

use craft_raster3d::{linear_to_srgb, srgb_to_linear};
use serde_json::Value;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, Document, Effect, SurfaceMaterial};
use vectorcraft_three_d::Material;

use super::material_textures::{Averages, averages, unread_when_drawn};
use super::{EXTRUDE, INFLATE, Profile, ROTATE};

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

fn parse_surface(v: &Value) -> Result<SurfaceMaterial, String> {
    if !v.is_object() {
        return Err(INVALID.into());
    }
    let surface: SurfaceMaterial = serde_json::from_value(v.clone()).map_err(|_| INVALID.to_string())?;
    if !surface.valid() {
        return Err(INVALID.into());
    }
    Ok(surface)
}

/// A material applied from a library, with explicit base color or texture maps.
pub(crate) fn surface(id: &str, p: &Value) -> Option<SurfaceMaterial> {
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

/// The message for a texture that an image of `fx`'s library surface is drawn with and that can't be read from the images
/// of `doc`.
pub(super) fn unread_texture(doc: &Document, fx: &Effect) -> Option<String> {
    unread_when_drawn(Some(doc), &surface(&fx.id, &fx.params)?)
}

/// What the shaded faces of a 3D effect are built from: the effect and its shapes as they are, or as
/// its library surface shows them ([`faces`]).
pub(crate) struct Faces<'a> {
    pub(crate) fx: Cow<'a, Effect>,
    pub(crate) shapes: Cow<'a, [Profile]>,
    /// Is the surface unlit? Shading is then off in [`Self::fx`], and faces built without Shading cast
    /// no shadow: the shadow is cast with the effect's own settings.
    pub(crate) unlit: bool,
}

/// What the shaded faces of 3D effect `fx`, with the merged parameters `p`, are built from on `shapes`:
/// the shapes that [`painted`] gives, and `fx`, without Shading for an unlit surface.
pub(crate) fn faces<'a>(doc: Option<&Document>, fx: &'a Effect, p: &Value, shapes: &'a [Profile]) -> Faces<'a> {
    let (shapes, unlit) = painted(doc, &fx.id, p, shapes);
    let mut fx = Cow::Borrowed(fx);
    if unlit {
        turn_shading_off(&mut fx.to_mut().params);
    }
    Faces { fx, shapes, unlit }
}

/// The merged parameters `p` of 3D effect `id` as [`faces`] has them.
pub(crate) fn face_params<'a>(id: &str, p: &'a Value) -> Cow<'a, Value> {
    let mut p = Cow::Borrowed(p);
    if surface(id, &p).is_some_and(|surface| surface.unlit) {
        turn_shading_off(p.to_mut());
    }
    p
}

fn turn_shading_off(params: &mut Value) {
    if let Some(params) = params.as_object_mut() {
        params.insert("shade".into(), Value::Bool(false));
    }
}

/// `shapes` as the shaded faces of 3D effect `id`, with the merged parameters `p`, show them, and whether
/// their surface is unlit. A library surface ([`surface`]) colors every fill and stroke as it does in the
/// rendered image, with one color for the whole face ([`face_color`]), and its transparency multiplies
/// their opacity, which the mapped graphics share. An unlit surface takes no light, and neither do its
/// graphics. Without a library surface nothing changes. The faces hold no textures, so these are
/// VectorCraft's own rules.
pub(crate) fn painted<'a>(doc: Option<&Document>, id: &str, p: &Value, shapes: &'a [Profile]) -> (Cow<'a, [Profile]>, bool) {
    let Some(surface) = surface(id, p) else { return (Cow::Borrowed(shapes), false) };
    let averages = averages(doc, &surface);
    let mut shapes = shapes.to_vec();
    for item in shapes.iter_mut().flat_map(|shape| &mut shape.items) {
        let (paint, opacity) = match item {
            AppearanceItem::Fill(fill) => (&mut fill.paint, &mut fill.opacity),
            AppearanceItem::Stroke(stroke) => (&mut stroke.paint, &mut stroke.opacity),
        };
        if let Some(color) = face_color(&surface, &averages, paint) {
            *paint = Paint::solid(color);
        }
        *opacity *= averages.shown;
    }
    (Cow::Owned(shapes), surface.unlit)
}

/// The color of a face painted with `paint` under the library surface `surface`: its base color, or the
/// solid color of `paint` without one, times the average of its base color texture, plus the light it
/// emits. `None` keeps `paint`: nothing, a gradient or a pattern under a surface without a base color,
/// and a color that the surface does not change.
fn face_color(surface: &SurfaceMaterial, averages: &Averages, paint: &Paint) -> Option<Color> {
    let mut color = match (surface.base_color, paint) {
        (_, Paint::None) => return None,
        (Some([r, g, b, _]), _) => [r, g, b],
        (None, _) if averages.base == [1.0; 3] && surface.emissive == [0.0; 3] => return None,
        (None, Paint::Solid { color, .. }) => color.to_rgb().map(srgb_to_linear),
        (None, _) => return None,
    };
    let emitted = surface.emissive.into_iter().zip(averages.emissive).map(|(light, texture)| light * texture);
    for ((value, texture), emitted) in color.iter_mut().zip(averages.base).zip(emitted) {
        *value = linear_to_srgb((*value * texture + emitted).clamp(0.0, 1.0));
    }
    Some(Color::from_display_rgb(color))
}
