use std::sync::Arc;

use craft_mesh::{AlphaMode, Corner, Mesh, Part, Scene, TextureRef, Wrap};
use vectorcraft_doc::{Document, MaterialPreset, SurfaceMaterial};
use vectorcraft_render::effects::SolidMesh;

use super::{METERS_PER_POINT, Texture};
use crate::cmd::materials::gltf::{encode_scene, surface_material};

const MAX_IMAGE_BYTES: usize = 128 << 20;

fn transformed_uv(surface: &SurfaceMaterial, [u, v]: [f64; 2]) -> [f32; 2] {
    let (sin, cos) = surface.rotation.to_radians().sin_cos();
    let (u, v) = (u as f32 * surface.repeat[0], v as f32 * surface.repeat[1]);
    [cos * u + sin * v + surface.offset[0], cos * v - sin * u + surface.offset[1]]
}

fn linear(c: [f32; 4]) -> [f32; 4] {
    [craft_texture::srgb_to_linear(c[0]), craft_texture::srgb_to_linear(c[1]), craft_texture::srgb_to_linear(c[2]), c[3]]
}

/// A glTF material exported for one art surface. The ordinary artwork paint supplies color when
/// the library material has no explicit color. Opacity is the opacity of the original art.
fn library_material(
    doc: &Document,
    part: &SolidMesh,
    surface: &Arc<SurfaceMaterial>,
    name: &str,
) -> Result<(craft_mesh::Material, Vec<craft_mesh::Image>, Vec<String>), String> {
    let mut surface = surface.as_ref().clone();
    let artwork = linear(part.color);
    if surface.base_color.is_none() {
        surface.base_color = Some([artwork[0], artwork[1], artwork[2], 1.0]);
    }
    let preset = MaterialPreset { name: name.into(), surface, source: None };
    let (mut material, images, warnings) = surface_material(doc, &preset)?;
    if part.color[3] < 1.0 {
        if matches!(material.alpha_mode, AlphaMode::Mask(_)) {
            return Err("A masked material with additional object opacity cannot be exported as glTF".into());
        }
        if material.alpha_mode == AlphaMode::Opaque {
            material.base_color[3] = part.color[3];
        } else {
            material.base_color[3] *= part.color[3];
        }
        material.alpha_mode = AlphaMode::Blend;
    }
    Ok((material, images, warnings))
}

fn plain_material(part: &SolidMesh, image: Option<&Texture>, name: &str) -> (craft_mesh::Material, Vec<craft_mesh::Image>) {
    let mut material = craft_mesh::Material {
        name: name.into(),
        base_color: linear(part.color),
        roughness: part.material.roughness() as f32,
        metallic: part.material.metallic() as f32,
        double_sided: true,
        alpha_mode: if part.color[3] < 1.0 { AlphaMode::Blend } else { AlphaMode::Opaque },
        ..Default::default()
    };
    let images = if let Some(texture) = image {
        material.base_color = [1.0; 4];
        material.base_color_texture = Some(TextureRef { image: 0, wrap: [Wrap::Clamp; 2], ..Default::default() });
        if texture.opacity.is_some() {
            material.alpha_mode = AlphaMode::Blend;
        }
        vec![craft_mesh::Image {
            name: "Mapped graphic".into(),
            mime_type: Some("image/png".into()),
            data: Some(texture.png.as_ref().clone()),
            ..Default::default()
        }]
    } else {
        vec![]
    };
    (material, images)
}

fn relink_textures(material: &mut craft_mesh::Material, offset: usize) {
    for texture in [
        &mut material.base_color_texture,
        &mut material.metallic_roughness_texture,
        &mut material.normal_texture,
        &mut material.occlusion_texture,
        &mut material.emissive_texture,
    ]
    .into_iter()
    .flatten()
    {
        texture.image += offset;
        // Its mesh already holds the mapped UV coordinates, including the material transform.
        texture.transform = None;
    }
}

fn mesh(part: &SolidMesh, texture: Option<&Texture>, material: usize, tangents: bool, name: String) -> Result<Mesh, String> {
    part.mesh.check()?;
    let positions: Vec<[f64; 3]> = part.mesh.positions.iter().map(|v| v.map(|v| v * METERS_PER_POINT)).collect();
    let uvs = if let Some(surface) = part.surface.as_ref() {
        part.mesh.uvs.iter().map(|&v| transformed_uv(surface, v)).collect()
    } else {
        texture.map_or(&part.mesh.uvs, |texture| &texture.uv).iter().map(|v| v.map(|v| v as f32)).collect::<Vec<_>>()
    };
    let frames = if tangents {
        use craft_mesh_ops::glam::{Vec2, Vec3};
        let mut geometry = craft_mesh_ops::Mesh {
            // A constant change of units has no effect on the resulting tangent frame.
            positions: part.mesh.positions.iter().map(|p| Vec3::from_array(p.map(|p| p as f32))).collect(),
            normals: part.mesh.normals.iter().map(|n| Vec3::from_array(n.map(|n| n as f32))).collect(),
            uvs: uvs.iter().copied().map(Vec2::from_array).collect(),
            indices: part.mesh.triangles.iter().flatten().copied().collect(),
            ..Default::default()
        };
        geometry.compute_tangents();
        geometry.tangents.into_iter().map(|t| t.to_array().map(f64::from)).collect()
    } else {
        vec![]
    };
    Ok(Mesh {
        name: name.clone(),
        positions,
        normals: part.mesh.normals.clone(),
        tangents: frames,
        uv_sets: vec![uvs],
        parts: vec![Part {
            name,
            material: Some(material),
            has_tangents: tangents,
            corners: part.mesh.triangles.iter().flatten().copied().map(Corner::all).collect(),
            ..Default::default()
        }],
        ..Default::default()
    })
}

/// Use the shared mesh writer for assets carrying library materials. Other glTF assets keep
/// their existing writer and material grouping. Each new material is encoded at most once.
pub(super) fn export(doc: &Document, stem: &str, parts: &[SolidMesh], textures: &[Option<Texture>]) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut scene = Scene::default();
    let mut warnings = Vec::new();
    let mut bytes = 0usize;
    let mut known: Vec<(&SolidMesh, Option<&Texture>, usize)> = vec![];
    for (index, part) in parts.iter().enumerate() {
        let texture = textures.get(index).and_then(Option::as_ref);
        let name = format!("{stem} - Solid {}", index + 1);
        let material = if let Some((_, _, material)) = known.iter().find(|(prior, picture, _)| {
            prior.surface == part.surface && prior.color == part.color && prior.material == part.material && *picture == texture
        }) {
            *material
        } else {
            let (mut material, images) = if let Some(surface) = &part.surface {
                if texture.is_some() {
                    return Err("A 3D part has both a library material and mapped artwork".into());
                }
                let (material, images, notes) = library_material(doc, part, surface, &name)?;
                warnings.extend(notes);
                (material, images)
            } else {
                plain_material(part, texture, &name)
            };
            bytes = bytes.saturating_add(images.iter().map(|image| image.data.as_ref().map_or(0, Vec::len)).sum::<usize>());
            if bytes > MAX_IMAGE_BYTES {
                return Err("The 3D asset's material images exceed the export size limit".into());
            }
            relink_textures(&mut material, scene.images.len());
            let id = scene.materials.len();
            scene.materials.push(material);
            scene.images.extend(images);
            known.push((part, texture, id));
            id
        };
        let tangents = scene.materials[material].normal_texture.is_some();
        scene.meshes.push(mesh(part, texture, material, tangents, name)?);
    }
    // Every part becomes a root mesh in the same scene, with the original world coordinates.
    let meshes = std::mem::take(&mut scene.meshes);
    scene.nodes = meshes
        .iter()
        .enumerate()
        .map(|(index, mesh)| craft_mesh::Node { name: mesh.name.clone(), mesh: Some(index), ..Default::default() })
        .collect();
    scene.roots = (0..scene.nodes.len()).collect();
    scene.meshes = meshes;
    warnings.sort();
    warnings.dedup();
    Ok((encode_scene(&scene, true)?, warnings))
}
