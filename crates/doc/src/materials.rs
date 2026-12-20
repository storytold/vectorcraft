use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Image channels of a physically based surface. The image's samples are stored in the document.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialMapRole {
    BaseColor,
    Roughness,
    Metallic,
    Normal,
    AmbientOcclusion,
    Height,
    Opacity,
    Emissive,
}

/// A texture image stored by content in the document's image resources.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialMap {
    pub key: String,
    /// Color images whose numeric channels are already linear (data maps are always linear).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linear: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialAlpha {
    #[default]
    Auto,
    Opaque,
    Mask,
    Blend,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialWrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}

/// The material values copied into an object's 3D effect when applying a library entry.
/// Absent base color retains the object's original paint.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SurfaceMaterial {
    pub roughness: f64,
    pub metallic: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_color: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub maps: BTreeMap<MaterialMapRole, MaterialMap>,
    /// Whether the normal map uses the DirectX convention (green is down).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub normal_y_down: bool,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    pub emissive: [f32; 3],
    pub alpha: MaterialAlpha,
    pub alpha_cutoff: f32,
    pub unlit: bool,
    pub wrap: [MaterialWrap; 2],
    pub height_scale: f32,
    pub repeat: [f32; 2],
    pub rotation: f32,
    pub offset: [f32; 2],
}

impl Default for SurfaceMaterial {
    fn default() -> Self {
        Self {
            roughness: 1.0,
            metallic: 0.0,
            base_color: None,
            maps: BTreeMap::new(),
            normal_y_down: false,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            emissive: [0.0; 3],
            alpha: MaterialAlpha::Auto,
            alpha_cutoff: 0.5,
            unlit: false,
            wrap: [MaterialWrap::Repeat; 2],
            height_scale: 1.0,
            repeat: [1.0; 2],
            rotation: 0.0,
            offset: [0.0; 2],
        }
    }
}

impl SurfaceMaterial {
    /// Map common glTF texture coordinates with scale, then counterclockwise rotation, then offset.
    pub fn map_uv(&self, [u, v]: [f32; 2]) -> [f32; 2] {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (u, v) = (u * self.repeat[0], v * self.repeat[1]);
        [cos * u - sin * v + self.offset[0], sin * u + cos * v + self.offset[1]]
    }

    /// Samples the nonempty height map's 3×3 neighborhood for tangent-space normals, using
    /// periodic neighbors on each Repeat axis and the nearest edge sample on Clamp or Mirror.
    pub fn height_neighborhood(&self, [x, y]: [u32; 2], [width, height]: [u32; 2], sample: impl Fn(i64, i64) -> f32) -> [[f32; 3]; 3] {
        let coordinate = |i: i64, extent: u32, wrap: MaterialWrap| {
            let extent = i64::from(extent);
            if wrap == MaterialWrap::Repeat { i.rem_euclid(extent) } else { i.clamp(0, extent - 1) }
        };
        let xs = [-1, 0, 1].map(|dx| coordinate(i64::from(x) + dx, width, self.wrap[0]));
        let ys = [-1, 0, 1].map(|dy| coordinate(i64::from(y) + dy, height, self.wrap[1]));
        ys.map(|y| xs.map(|x| sample(x, y)))
    }

    /// The limits apply to loaded documents as well as newly edited or imported materials.
    pub fn valid(&self) -> bool {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        (0.0..=1.0).contains(&self.roughness)
            && (0.0..=1.0).contains(&self.metallic)
            && self.base_color.is_none_or(|c| c.into_iter().all(unit))
            && self.maps.values().all(|m| !m.key.is_empty() && m.key.len() <= 1024)
            && self.normal_scale.is_finite()
            && (0.0..=8.0).contains(&self.normal_scale)
            && unit(self.occlusion_strength)
            && self.emissive.into_iter().all(|v| v.is_finite() && (0.0..=64.0).contains(&v))
            && unit(self.alpha_cutoff)
            && self.height_scale.is_finite()
            && (0.0..=8.0).contains(&self.height_scale)
            && self.repeat.into_iter().all(|v| v.is_finite() && (0.01..=100.0).contains(&v))
            && self.rotation.is_finite()
            && self.rotation.abs() <= 360.0
            && self.offset.into_iter().all(|v| v.is_finite() && v.abs() <= 100.0)
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.maps.values().map(|m| std::mem::size_of::<(MaterialMapRole, MaterialMap)>() + m.key.capacity() + 2 * std::mem::size_of::<usize>()).sum()
    }
}

/// The source of a material downloaded from a library or imported from an asset package.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialSource {
    pub provider: String,
    pub asset_id: String,
    pub url: String,
    pub licence: String,
}

/// An editable entry in the document's Materials library. Applying it copies its surface values
/// into the effect, so deleting a library entry does not remove a material already used on art.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPreset {
    pub name: String,
    pub surface: SurfaceMaterial,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MaterialSource>,
}

impl MaterialPreset {
    pub const MAX: usize = 256;
    pub const MAX_NAME_BYTES: usize = 256;

    pub fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.len() <= Self::MAX_NAME_BYTES
            && !self.name.chars().any(char::is_control)
            && self.surface.valid()
            && self.source.as_ref().is_none_or(|s| [&s.provider, &s.asset_id, &s.url, &s.licence].into_iter().all(|v| v.len() <= 2048))
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.name.capacity()
            + self.surface.heap_bytes()
            + self.source.as_ref().map_or(0, |s| s.provider.capacity() + s.asset_id.capacity() + s.url.capacity() + s.licence.capacity())
    }
}

/// The format's normal node budget also counts the entries; additionally limit the library's
/// number of materials and reject malformed or duplicate names before making it available.
pub(super) fn read_materials<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::Shared<Vec<MaterialPreset>>, D::Error> {
    use serde::de::Error as _;
    let list: Vec<MaterialPreset> = crate::node::counted_list(d)?;
    if list.len() > MaterialPreset::MAX {
        return Err(D::Error::custom("too many materials"));
    }
    let mut names = std::collections::BTreeSet::new();
    if list.iter().any(|m| !m.valid() || !names.insert(&m.name)) {
        return Err(D::Error::custom("invalid or duplicate material"));
    }
    Ok(list.into())
}

impl crate::Document {
    pub fn material(&self, name: &str) -> Option<&MaterialPreset> {
        self.materials.iter().find(|m| m.name == name)
    }
}

fn modern_three_d(effect: &crate::Effect) -> bool {
    matches!(effect.id.as_str(), "threeD.extrude" | "threeD.revolve" | "threeD.inflate" | "threeD.rotate")
}

impl crate::Appearance {
    /// Resource keys of applied library materials, including effects on individual paint rows.
    pub fn material_texture_keys(&self) -> impl Iterator<Item = &str> {
        self.effects
            .iter()
            .chain(self.items.iter().flat_map(|item| item.effects()))
            .filter(|effect| modern_three_d(effect))
            .flat_map(|effect| effect.params.get("material").and_then(|m| m.get("maps")).and_then(serde_json::Value::as_object).into_iter())
            .flat_map(|maps| maps.values())
            .filter_map(|map| map.get("key").and_then(serde_json::Value::as_str))
    }

    /// Resolve resource names when art is copied into a different document or placed namespace.
    pub fn map_material_texture_keys(&mut self, mut f: impl FnMut(&mut String)) {
        for effect in self.effects.iter_mut().chain(self.items.iter_mut().flat_map(|item| item.effects_mut())) {
            if !modern_three_d(effect) {
                continue;
            }
            if let Some(maps) = effect.params.get_mut("material").and_then(|m| m.get_mut("maps")).and_then(serde_json::Value::as_object_mut) {
                for map in maps.values_mut() {
                    if let Some(serde_json::Value::String(key)) = map.get_mut("key") {
                        f(key);
                    }
                }
            }
        }
    }
}
