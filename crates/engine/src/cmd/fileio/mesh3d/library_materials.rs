//! 3D objects whose surfaces carry library materials, in every format of [`super::FORMATS_3D`]. The
//! maps are the ones the glTF material has ([`surface_material`]), and the texture coordinates of
//! each mesh already hold the material's repeat, rotation and offset. A map or value a format has
//! no place for is drawn into a picture, or left out with a warning.

use std::rc::Rc;
use std::sync::Arc;

use craft_mesh::{AlphaMode, Corner, Mesh, Part, Scene, TextureRef, Wrap};
use vectorcraft_doc::{Document, MaterialAlpha, MaterialMapRole as Role, MaterialPreset, SurfaceMaterial};
use vectorcraft_render::effects::SolidMesh;

use super::{METERS_PER_POINT, MeshFiles, Texture};
use crate::cmd::materials::gltf::{encode_scene, surface_material};

mod mtl;
mod pictures;
#[cfg(test)]
mod tests;
mod usd;

/// The most bytes the PNG pictures of one 3D object take, and the maps prepared for them; also the
/// most the pictures [`super::textures`] draws for one export take.
pub(super) const MAX_IMAGE_BYTES: usize = 128 << 20;

const TOO_LARGE: &str = "The 3D asset's material images exceed the export size limit";

fn linear(c: [f32; 4]) -> [f32; 4] {
    [craft_texture::srgb_to_linear(c[0]), craft_texture::srgb_to_linear(c[1]), craft_texture::srgb_to_linear(c[2]), c[3]]
}

/// The kind of material a file holds.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Gltf,
    Usd,
    Mtl,
}

impl Target {
    fn label(self) -> &'static str {
        match self {
            Self::Gltf => "glTF",
            Self::Usd => "USD",
            Self::Mtl => "MTL",
        }
    }
}

/// One material with its pictures, as glTF describes them.
struct Source {
    material: craft_mesh::Material,
    images: Vec<Rc<craft_mesh::Image>>,
    /// The first part with these images: a material with other factors shares them.
    first: usize,
    /// The opacity of the art over a masked material: 1 for any other material, whose own opacity
    /// includes it.
    fade: f32,
}

impl Source {
    /// The PNG picture `texture` reads.
    fn png(&self, texture: TextureRef) -> Result<&[u8], String> {
        self.images.get(texture.image).and_then(|i| i.data.as_deref()).ok_or_else(|| "A material map is missing".into())
    }
}

/// The opacity of `source` apart from its picture's alpha.
fn opacity(source: &Source) -> f32 {
    let material = &source.material;
    match material.alpha_mode {
        AlphaMode::Opaque => 1.0,
        AlphaMode::Mask(cutoff) if material.base_color_texture.is_none() && material.base_color[3] < cutoff => 0.0,
        AlphaMode::Mask(_) => source.fade,
        AlphaMode::Blend => material.base_color[3],
    }
}

/// Does a USD material of `surface` read the `role` map? MTL reads the same maps except the ambient
/// occlusion map. An unlit surface shows its base color alone, and a surface that emits no light has
/// no use for an emissive map.
pub(super) fn reads_map(surface: &SurfaceMaterial, role: Role) -> bool {
    match role {
        Role::BaseColor | Role::Opacity => true,
        Role::Emissive => !surface.unlit && surface.emissive != [0.0; 3],
        _ => !surface.unlit,
    }
}

/// The maps of library surfaces, filtered and encoded, with everything that decides their pixels.
struct Prepared {
    /// The surface with its color, factors and mapping left at their defaults ([`pixel_settings`]).
    settings: SurfaceMaterial,
    first: usize,
    material: craft_mesh::Material,
    images: Vec<Rc<craft_mesh::Image>>,
}

/// The maps of one object's library surfaces outside glTF.
struct Library {
    prepared: Vec<Prepared>,
    /// The distinct pictures of `prepared`, and the bytes they take.
    images: Vec<Rc<craft_mesh::Image>>,
    bytes: usize,
    /// The most `bytes` may be.
    limit: usize,
}

impl Library {
    fn new(limit: usize) -> Self {
        Self { prepared: vec![], images: vec![], bytes: 0, limit }
    }

    /// `images`, each shared with an equal picture held already.
    fn hold(&mut self, images: Vec<craft_mesh::Image>) -> Result<Vec<Rc<craft_mesh::Image>>, String> {
        let mut held = Vec::with_capacity(images.len());
        for image in images {
            if let Some(known) = self.images.iter().find(|i| i.data == image.data) {
                held.push(known.clone());
                continue;
            }
            self.bytes = self.bytes.saturating_add(image.data.as_ref().map_or(0, Vec::len));
            if self.bytes > self.limit {
                return Err(TOO_LARGE.into());
            }
            let image = Rc::new(image);
            self.images.push(image.clone());
            held.push(image);
        }
        Ok(held)
    }
}

/// `surface` with only what decides the pixels of its maps in [`surface_material`] and
/// [`pictures::mirrored`]: the color, the factors, the alpha cutoff and the mapping do not.
fn pixel_settings(surface: &SurfaceMaterial) -> SurfaceMaterial {
    SurfaceMaterial {
        maps: surface.maps.clone(),
        normal_y_down: surface.normal_y_down,
        alpha: surface.alpha,
        unlit: surface.unlit,
        wrap: surface.wrap,
        height_scale: surface.height_scale,
        ..Default::default()
    }
}

/// The material of `part`, the part numbered `first`, which carries the library material `surface`.
/// The ordinary artwork paint supplies color when the library material has no explicit color. Opacity
/// is the opacity of the original art. The maps come from `library` when an earlier material has them.
fn library_material(
    doc: &Document,
    (first, part): (usize, &SolidMesh),
    surface: &Arc<SurfaceMaterial>,
    target: Target,
    library: &mut Library,
    warnings: &mut Vec<String>,
) -> Result<Source, String> {
    let mut surface = surface.as_ref().clone();
    let [r, g, b, _] = linear(part.color);
    let color = surface.base_color.unwrap_or([r, g, b, 1.0]);
    if target != Target::Gltf {
        let unread: Vec<Role> = surface.maps.keys().copied().filter(|role| !reads_map(&surface, *role)).collect();
        for role in unread {
            surface.maps.remove(&role);
        }
        if surface.unlit {
            surface.emissive = [0.0; 3];
        }
    }
    if target == Target::Mtl && surface.maps.remove(&Role::AmbientOcclusion).is_some() && surface.occlusion_strength > 0.0 {
        warnings.push("The MTL material leaves out the ambient occlusion map: the format has no place for it.".into());
    }
    let settings = pixel_settings(&surface);
    let (mut material, images, first) = if let Some(p) = library.prepared.iter().find(|p| p.settings == settings) {
        (p.material.clone(), p.images.clone(), p.first)
    } else {
        let preset = MaterialPreset { name: String::new(), surface: settings, source: None };
        let (material, images, notes) = surface_material(doc, &preset, target.label())?;
        warnings.extend(notes);
        let images = if target == Target::Gltf {
            // A glTF scene takes the images of each material for itself.
            images.into_iter().map(Rc::new).collect()
        } else {
            let images = library.hold(images)?;
            library.prepared.push(Prepared { settings: preset.surface, first, material: material.clone(), images: images.clone() });
            images
        };
        (material, images, first)
    };
    material.base_color = color;
    material.roughness = surface.roughness as f32;
    material.metallic = surface.metallic as f32;
    material.emissive = surface.emissive;
    material.normal_scale = surface.normal_scale;
    material.occlusion_strength = surface.occlusion_strength;
    material.alpha_mode = match material.alpha_mode {
        AlphaMode::Mask(_) => AlphaMode::Mask(surface.alpha_cutoff),
        AlphaMode::Opaque if surface.alpha == MaterialAlpha::Auto && color[3] < 1.0 => AlphaMode::Blend,
        mode => mode,
    };
    let mut fade = 1.0;
    if part.color[3] < 1.0 {
        if matches!(material.alpha_mode, AlphaMode::Mask(_)) {
            if target == Target::Gltf {
                return Err("A masked material with additional object opacity cannot be exported as glTF".into());
            }
            fade = part.color[3];
        } else {
            if material.alpha_mode == AlphaMode::Opaque {
                material.base_color[3] = part.color[3];
            } else {
                material.base_color[3] *= part.color[3];
            }
            material.alpha_mode = AlphaMode::Blend;
        }
    }
    Ok(Source { material, images, first, fade })
}

fn plain_material((first, part): (usize, &SolidMesh), image: Option<&Texture>) -> Source {
    let mut material = craft_mesh::Material {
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
    Source { material, images: images.into_iter().map(Rc::new).collect(), first, fade: 1.0 }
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

/// The texture coordinates of `part`'s corners, down from the picture's top: with the material's
/// repeat, rotation and offset on a library surface, else those of its picture or its mesh.
fn coordinates(part: &SolidMesh, texture: Option<&Texture>) -> Vec<[f64; 2]> {
    if let Some(surface) = part.surface.as_ref() {
        part.mesh.uvs.iter().map(|v| surface.map_uv(v.map(|x| x as f32)).map(f64::from)).collect()
    } else {
        texture.map(|t| &t.uv).filter(|uv| uv.len() == part.mesh.positions.len()).unwrap_or(&part.mesh.uvs).clone()
    }
}

fn mesh(part: &SolidMesh, coords: &[[f64; 2]], material: usize, tangents: bool, name: String) -> Mesh {
    let positions: Vec<[f64; 3]> = part.mesh.positions.iter().map(|v| v.map(|v| v * METERS_PER_POINT)).collect();
    let uvs: Vec<[f32; 2]> = coords.iter().map(|v| v.map(|v| v as f32)).collect();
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
    Mesh {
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
    }
}

/// The materials of an object in its format.
enum Materials {
    /// The scene's materials and images, and the first part in each material, which names it.
    Gltf(Box<Scene>, Vec<usize>),
    Usd(Vec<usd::Preview>),
    Mtl(Vec<mtl::Block>),
}

/// The materials of an object some of whose surfaces carry a library material, ready to be written
/// in one format.
pub(crate) struct LibrarySurfaces {
    materials: Materials,
    /// Each part's material.
    index: Vec<usize>,
    /// Each part's texture coordinates.
    coords: Vec<Vec<[f64; 2]>>,
    /// The PNG pictures of an OBJ, USDA or USDZ file; a glTF scene has its own.
    pictures: Vec<Vec<u8>>,
    warnings: Vec<String>,
}

impl LibrarySurfaces {
    /// The materials of `parts` in `format`, or `None` when no part carries a library material.
    /// `textures` holds the picture of each part that has one ([`super::textures`]). A material is
    /// prepared once, however many parts it covers, and outside glTF its maps once, however many
    /// colors it has and whatever factors other materials give them.
    pub(crate) fn new(doc: &Document, format: &str, parts: &[SolidMesh], textures: &[Option<Texture>]) -> Result<Option<Self>, String> {
        Self::within(doc, format, parts, textures, MAX_IMAGE_BYTES)
    }

    /// [`Self::new`], whose pictures, and the maps prepared for them, take at most `limit` bytes.
    fn within(doc: &Document, format: &str, parts: &[SolidMesh], textures: &[Option<Texture>], limit: usize) -> Result<Option<Self>, String> {
        if parts.iter().all(|part| part.surface.is_none()) {
            return Ok(None);
        }
        super::mesh_file_names("", format, &[])?;
        super::check_parts(parts)?;
        let target = match format {
            "gltf" => Target::Gltf,
            "obj" => Target::Mtl,
            _ => Target::Usd,
        };
        let texture = |k: usize| textures.get(k).and_then(Option::as_ref);
        let mut firsts: Vec<usize> = vec![];
        let mut index = Vec::with_capacity(parts.len());
        for (k, part) in parts.iter().enumerate() {
            // A surface with a color of its own takes only the opacity of the art.
            let own_color = part.surface.as_ref().is_some_and(|s| s.base_color.is_some());
            let known = firsts.iter().position(|first| {
                let prior = &parts[*first];
                (prior.color == part.color || own_color && prior.color[3] == part.color[3])
                    && prior.surface == part.surface
                    && prior.material == part.material
                    && texture(*first) == texture(k)
            });
            index.push(known.unwrap_or(firsts.len()));
            if known.is_none() {
                firsts.push(k);
            }
        }
        let mut coords: Vec<Vec<[f64; 2]>> = parts.iter().enumerate().map(|(k, part)| coordinates(part, texture(k))).collect();
        let mut warnings = vec![];
        let mut pictures = pictures::Pictures::new(limit);
        let mut library = Library::new(limit);
        let mut source = |first: usize, warnings: &mut Vec<String>| -> Result<Source, String> {
            // A canceled export prepares no more materials.
            vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
            let part = &parts[first];
            match &part.surface {
                Some(_) if texture(first).is_some() => Err("A 3D part has both a library material and mapped artwork".into()),
                Some(surface) => library_material(doc, (first, part), surface, target, &mut library, warnings),
                None => Ok(plain_material((first, part), texture(first))),
            }
        };
        let materials = match target {
            Target::Gltf => {
                let mut scene = Box::new(Scene::default());
                let mut bytes = 0usize;
                for &first in &firsts {
                    let Source { mut material, images, .. } = source(first, &mut warnings)?;
                    bytes = bytes.saturating_add(images.iter().map(|image| image.data.as_ref().map_or(0, Vec::len)).sum::<usize>());
                    if bytes > limit {
                        return Err(TOO_LARGE.into());
                    }
                    relink_textures(&mut material, scene.images.len());
                    scene.materials.push(material);
                    scene.images.extend(images.into_iter().map(Rc::unwrap_or_clone));
                }
                Materials::Gltf(scene, firsts)
            }
            Target::Usd => {
                let mut out = vec![];
                for first in firsts {
                    let source = source(first, &mut warnings)?;
                    if source.material.unlit {
                        warnings.push("The USD material shows its unlit color as emitted light.".into());
                    }
                    let mut made = usd::preview(&source, &mut pictures)?;
                    if parts[first].surface.is_none() {
                        // A mapped picture holds the color; without materials the paint shows.
                        made.display = linear(parts[first].color);
                    }
                    out.push(made);
                }
                Materials::Usd(out)
            }
            Target::Mtl => {
                let mut out = vec![];
                for (m, first) in firsts.into_iter().enumerate() {
                    let source = source(first, &mut warnings)?;
                    let mut own: Vec<_> = coords.iter_mut().zip(&index).filter(|(_, i)| **i == m).map(|(uv, _)| uv).collect();
                    out.push(mtl::block(&source, parts[first].surface.as_deref(), &mut own, &mut pictures, &mut warnings)?);
                }
                Materials::Mtl(out)
            }
        };
        warnings.sort();
        warnings.dedup();
        Ok(Some(Self { materials, index, coords, pictures: pictures.list, warnings }))
    }

    /// The pictures [`super::mesh_file_names`] names for these materials.
    pub(crate) fn image_maps(&self) -> Vec<bool> {
        vec![false; self.pictures.len()]
    }

    /// The files of the object of `parts` named `stem`, in the `format` the materials were made for,
    /// and what the export changed or left out.
    pub(super) fn files(self, stem: &str, format: &str, parts: &[SolidMesh]) -> Result<(MeshFiles, Vec<String>), String> {
        let names = super::mesh_file_names(stem, format, &self.image_maps())?;
        let Self { materials, index, coords, pictures, warnings } = self;
        let uv = |k: usize| coords.get(k).map(Vec::as_slice).filter(|uv| !uv.is_empty());
        let mut files = match materials {
            Materials::Gltf(scene, firsts) => vec![gltf(stem, parts, *scene, &firsts, &index, &coords)?],
            Materials::Usd(materials) => {
                let root = super::prim_name(stem);
                let display = |k: usize| materials[index[k]].display;
                let mut u = super::usda_meshes(&root, parts, &index, &uv, &display);
                usd::write(&mut u, stem, &root, &materials);
                u.push_str(super::USDA_END);
                if format == "usdz" {
                    let archive = super::usdz(stem, u, pictures)?;
                    return Ok((names.into_iter().zip([archive]).collect(), warnings));
                }
                vec![u.into_bytes()]
            }
            Materials::Mtl(blocks) => {
                let stem = super::obj_stem(stem);
                vec![super::obj_meshes(&stem, parts, &index, &uv).into_bytes(), mtl::write(&stem, &blocks).into_bytes()]
            }
        };
        files.extend(pictures);
        Ok((names.into_iter().zip(files).collect(), warnings))
    }
}

/// The glTF file of an object, written by the shared mesh writer.
fn gltf(stem: &str, parts: &[SolidMesh], mut scene: Scene, firsts: &[usize], index: &[usize], coords: &[Vec<[f64; 2]>]) -> Result<Vec<u8>, String> {
    let name = |k: usize| format!("{stem} - Solid {}", k + 1);
    for (material, first) in scene.materials.iter_mut().zip(firsts) {
        material.name = name(*first);
    }
    for (k, ((part, &material), coords)) in parts.iter().zip(index).zip(coords).enumerate() {
        let tangents = scene.materials[material].normal_texture.is_some();
        scene.meshes.push(mesh(part, coords, material, tangents, name(k)));
    }
    // Every part becomes a root mesh in the same scene, with the original world coordinates.
    scene.nodes = scene
        .meshes
        .iter()
        .enumerate()
        .map(|(index, mesh)| craft_mesh::Node { name: mesh.name.clone(), mesh: Some(index), ..Default::default() })
        .collect();
    scene.roots = (0..scene.nodes.len()).collect();
    encode_scene(&scene, true)
}
