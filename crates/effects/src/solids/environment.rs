//! The environment a 3D effect's surface reflects: the `environment`, `environmentRotation` and
//! `environmentIntensity` parameters of Extrude & Bevel, Inflate, Rotate and Revolve.
use craft_raster3d::{EnvInfo, Scene, TexInfo};
use serde_json::Value;
use vectorcraft_three_d::{Environment, EnvironmentSource};

use crate::util::text;

/// The parameter that names the environment, by [`EnvironmentSource::id`].
const ENVIRONMENT: &str = "environment";
/// The parameter that turns it about the page's vertical axis, in degrees.
const ROTATION: &str = "environmentRotation";
/// The parameter that scales its light, in percent.
const INTENSITY: &str = "environmentIntensity";

/// Every parameter of the environment.
pub(crate) const KEYS: [&str; 3] = [ENVIRONMENT, ROTATION, INTENSITY];

/// Check the environment settings in `p`: an error for an unknown environment, or a value out of
/// its range or of the wrong kind.
pub(crate) fn validate(p: &Value) -> Result<(), String> {
    if p.get(ENVIRONMENT).is_some_and(|v| v.as_str().and_then(EnvironmentSource::parse).is_none()) {
        return Err(format!("{ENVIRONMENT} must be one of {}", EnvironmentSource::ALL.map(EnvironmentSource::id).join(", ")));
    }
    for (key, min, max) in [(ROTATION, -Environment::MAX_ROTATION, Environment::MAX_ROTATION), (INTENSITY, 0.0, Environment::MAX_INTENSITY * 100.0)] {
        if p.get(key).is_some_and(|v| !v.as_f64().is_some_and(|n| (min..=max).contains(&n))) {
            return Err(format!("{key} must be a number from {min} to {max}"));
        }
    }
    Ok(())
}

/// The environment parameters `p` hold, for the view every 3D effect shares. A loaded value that
/// [`validate`] would refuse is its default.
pub(crate) fn read(p: &Value) -> Environment {
    let d = Environment::DEFAULT;
    let source = EnvironmentSource::parse(text(p, ENVIRONMENT, "")).unwrap_or(d.source());
    let number = |key: &str| p.get(key).and_then(Value::as_f64);
    let rotation = number(ROTATION).filter(|v| Environment::new(source, *v, 1.0).is_some()).unwrap_or(d.rotation());
    let intensity = number(INTENSITY).map(|v| v / 100.0).filter(|v| Environment::new(source, 0.0, *v).is_some()).unwrap_or(d.intensity());
    Environment::new(source, rotation, intensity).unwrap_or_default()
}

/// Light the rendered image of `scene` with the reflections of `environment` as the shaded faces take
/// them: the intensity scales the reflections only, they scale with Ambient Light, and the even
/// ambient light on the paint is scaled by `1 − metallic`. The scene stays as it is for the studio,
/// which a rendered image takes as even ambient light at any rotation and intensity. `None`, leaving
/// the scene as it is, when the environment could not be built.
///
/// A metallic map changes the share of the ambient light from point to point, which the renderer
/// only gives the diffuse light of an environment. With such a map on a solid whose Metallic is above
/// 0, every solid takes its ambient light from one even diffuse texel, less what its surface reflects.
pub(super) fn reflect(scene: &mut Scene, environment: Environment) -> Option<()> {
    if environment.source() == EnvironmentSource::Studio {
        return Some(());
    }
    // The solids of an effect share their textures: each is read once.
    let maps: std::collections::BTreeSet<i32> = scene.materials.iter().filter(|m| m.metallic > 0.0).map(|m| m.tex_mr).collect();
    let mapped = maps.into_iter().any(|texture| varies_metallic(scene, texture));
    scene.env = Some(add_light(scene, environment, if mapped { 1.0 } else { 0.0 })?);
    if mapped {
        scene.ambient = [0.0; 3];
    } else {
        for material in &mut scene.materials {
            material.ambient_k = 1.0 - material.metallic;
        }
    }
    Some(())
}

/// Does the packed roughness and metallic texture `texture` of `scene` scale the Metallic anywhere? Not
/// without a texture (a negative index), nor where a roughness map alone leaves the metallic channel at 1
/// or resizing a white map rounds it to just under 1, by less than half a step of an 8-bit map.
fn varies_metallic(scene: &Scene, texture: i32) -> bool {
    const WHITE: f32 = 1.0 - 0.5 / 255.0;
    let Some(info) = usize::try_from(texture).ok().and_then(|i| scene.textures.get(i)) else { return false };
    let (start, count) = (info.offset as usize, info.width as usize * info.height as usize);
    scene.texels.iter().skip(start).take(count).any(|t| t[2] < WHITE)
}

/// The light [`reflect`] gives, with its images added to the textures of `scene` and `diffuse` as its
/// even diffuse light; `None`, adding nothing, when it could not be built.
fn add_light(scene: &mut Scene, environment: Environment, diffuse: f32) -> Option<EnvInfo> {
    let [ambient, ..] = scene.ambient;
    let (textures, texels) = (&mut scene.textures, &mut scene.texels);
    let levels = environment.levels()?;
    let radiance = u32::try_from(textures.len()).ok()?;
    let mips = u32::try_from(levels.len()).ok()?;
    let total = levels.iter().map(|l| l.radiance.len()).sum::<usize>() + 1;
    let first = u32::try_from(texels.len()).ok()?;
    u32::try_from(texels.len() + total).ok()?;
    let intensity = environment.intensity() as f32;
    texels.try_reserve(total).ok()?;
    let mut offset = first;
    // Azimuths wrap round; the poles do not.
    let mut add = |width: u32, height: u32| {
        textures.push(TexInfo { offset, width, height, wrap_u: 0, wrap_v: 1 });
        offset += width * height;
    };
    for level in levels {
        add(level.width, level.height);
        texels.extend(level.radiance.iter().map(|[r, g, b]| [r * intensity, g * intensity, b * intensity, 1.0]));
    }
    add(1, 1);
    texels.push([diffuse, diffuse, diffuse, 1.0]);
    Some(EnvInfo {
        radiance,
        mips,
        irradiance: radiance + mips,
        intensity: ambient,
        rotation: -environment.rotation().to_radians() as f32,
        sun: [0.0; 3],
        key: 0.0,
        shadow: -1,
        shadow_darkness: 0.0,
        shadow_diffusion: 0.0,
    })
}
