//! 3D objects as mesh files, for a 3D asset of Window › Asset Export (`assets.export3D`): OBJ with
//! its MTL materials, glTF 2.0 (one `.gltf` file, its buffer embedded as a data URI), USDA and
//! USDZ (the USDA layer in an uncompressed ZIP, its data on a 64-byte boundary).
//!
//! Each solid of the object ([`vectorcraft_render::effects::three_d_meshes`]) is its own mesh, with a
//! material in the color it is painted. Parts of one color and picture share a material; glTF and
//! USD also distinguish Roughness and Metallic, which OBJ's MTL omits. Positions are y up and
//! about the point the object turns about: in points in OBJ and USD (whose layer says how many
//! meters a unit is), in meters in glTF, as its specification asks. glTF and USD colors are linear,
//! as their specifications ask; MTL colors are the display colors. Materials are two-sided, since
//! an open solid or a turned plane is seen from both sides. Every corner carries its normal and
//! texture coordinates (`vt`, `TEXCOORD_0`, `primvars:st`); a mesh whose lists do not match, or
//! that holds a value that is not a number, is refused before anything is written.
//!
//! A gradient or pattern of a solid ([`textures`]) is a PNG picture of the art the solid is built
//! from, flat and unshaded, which its mesh shows through texture coordinates and a material of its
//! own. The graphics mapped onto a face are a picture of that face: its paint with the graphics
//! drawn over it, on the face's own mesh. glTF embeds each PNG as a data URI, USDZ stores it
//! after the layer, and OBJ and USDA name PNG files written beside them (`<name>-texture-1.png`…).
//!
//! An object with library materials ([`LibrarySurfaces`]) is written with their maps instead, its
//! pictures embedded, stored or beside the file in the same way.
//!
//! Formats: glTF 2.0 <https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html>, USD
//! <https://openusd.org/release/index.html> (USDZ: <https://openusd.org/release/spec_usdz.html>;
//! textures: <https://openusd.org/release/spec_usdpreviewsurface.html>), OBJ and MTL
//! <https://www.loc.gov/preservation/digital/formats/fdd/fdd000508.shtml>.

use std::fmt::Write as _;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, PathEl, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::color::freeform::spread_scale;
use vectorcraft_doc::color::{Color, GradientKind, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};
use vectorcraft_render::effects::{MappedGraphic, MeshGraphics, MeshPaint, SolidMesh, SymbolArt};

mod library_materials;
pub(crate) use library_materials::LibrarySurfaces;

/// The formats a 3D asset exports to, as `assets.set3DFormat` names them: USDA first, the default.
pub const FORMATS_3D: [&str; 4] = ["usda", "usdz", "gltf", "obj"];
/// The format a new 3D asset exports to.
pub const DEFAULT_FORMAT_3D: &str = "usda";
/// The meters in a point (1/72 inch).
const METERS_PER_POINT: f64 = 0.0254 / 72.0;
/// The pixels along the longer side of a face's texture, unless `assets.export3D` is given another
/// size, and the sizes it takes.
pub(crate) const TEXTURE_SIZE: u32 = 1024;
pub(crate) const TEXTURE_SIZES: (u32, u32) = (128, 4096);
/// The most texture pixels one export draws, all its assets together.
pub(crate) const MAX_TEXTURE_PIXELS: u64 = 4 * 4096 * 4096;
/// The most steps taken to find whether the graphics of one face reach it ([`reaches`]): one for
/// each triangle a path is compared with and for each edge of the path compared with a triangle, and
/// [`STEPS_PER_EDGE`] to cut each edge.
const MAX_REACH_STEPS: u64 = 1 << 26;
const STEPS_PER_EDGE: u64 = 64;

/// The label of `format` for menus: `USDA`, `USDZ`, `glTF`, `OBJ`.
pub fn format_3d_label(format: &str) -> &'static str {
    match format {
        "usdz" => "USDZ",
        "gltf" => "glTF",
        "obj" => "OBJ",
        _ => "USDA",
    }
}

/// `stem` as an OBJ file name: whitespace and `#` become `_`, so the `mtllib` line names the MTL
/// file as one word.
fn obj_stem(stem: &str) -> String {
    stem.chars().map(|c| if c.is_whitespace() || c == '#' { '_' } else { c }).collect()
}

/// The name of texture `k` (from 0) of the object named `stem`: whitespace, `#` and `@` become `_`,
/// so an MTL `map_Kd` line and a USD asset path name it as one word.
fn texture_name(stem: &str, k: usize) -> String {
    format!("{}-texture-{}.png", texture_stem(stem), k + 1)
}

/// The name of the opacity map of texture `k` (from 0) of the object named `stem`, as
/// [`texture_name`] names the texture.
fn opacity_name(stem: &str, k: usize) -> String {
    format!("{}-texture-{}-opacity.png", texture_stem(stem), k + 1)
}

/// `stem` with whitespace, `#` and `@` turned into `_`, for the names of its textures.
fn texture_stem(stem: &str) -> String {
    stem.chars().map(|c| if c.is_whitespace() || c == '#' || c == '@' { '_' } else { c }).collect()
}

/// The names of the files [`mesh_files`] writes for `stem` in `format` with the textures `images`
/// ([`image_maps`]: for each, whether it has an opacity map): OBJ and USDA name a PNG file for each
/// texture after them, and OBJ also one for each opacity map, after its texture; glTF and USDZ hold
/// theirs.
pub(crate) fn mesh_file_names(stem: &str, format: &str, images: &[bool]) -> Result<Vec<String>, String> {
    let beside = |mut names: Vec<String>, stem: &str, maps: bool| {
        for (k, map) in images.iter().enumerate() {
            names.push(texture_name(stem, k));
            if maps && *map {
                names.push(opacity_name(stem, k));
            }
        }
        names
    };
    match format {
        "obj" => {
            let stem = obj_stem(stem);
            Ok(beside(vec![format!("{stem}.obj"), format!("{stem}.mtl")], &stem, true))
        }
        "usda" => Ok(beside(vec![format!("{stem}.usda")], stem, false)),
        "gltf" | "usdz" => Ok(vec![format!("{stem}.{format}")]),
        _ => {
            let key = "format";
            Err(format!("`{key}` must be one of {}", FORMATS_3D.join(", ")))
        }
    }
}

/// A picture painted on one part of a 3D object ([`SolidMesh`]): a PNG, and for each corner of the
/// part's mesh where it falls on the picture (0 to 1 across from the left, 0 to 1 down from the
/// top). `opacity` is a grayscale PNG of the picture's alpha when some of it is not opaque.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Texture {
    pub png: Arc<Vec<u8>>,
    pub opacity: Option<Arc<Vec<u8>>>,
    pub uv: Vec<[f64; 2]>,
}

/// A distinct picture of a 3D object: the PNG and its opacity map.
type Picture = (Arc<Vec<u8>>, Option<Arc<Vec<u8>>>);

/// The distinct pictures of `textures` in order of first use, and the index among them of each
/// part's (`None` for a part without one).
fn images(parts: usize, textures: &[Option<Texture>]) -> (Vec<Picture>, Vec<Option<usize>>) {
    let mut out: Vec<Picture> = vec![];
    let index = (0..parts)
        .map(|k| {
            let t = textures.get(k)?.as_ref()?;
            Some(out.iter().position(|(p, _)| Arc::ptr_eq(p, &t.png) || p == &t.png).unwrap_or_else(|| {
                out.push((t.png.clone(), t.opacity.clone()));
                out.len() - 1
            }))
        })
        .collect();
    (out, index)
}

/// For each distinct picture of `textures`, whether it has an opacity map ([`mesh_file_names`]).
pub(crate) fn image_maps(textures: &[Option<Texture>]) -> Vec<bool> {
    images(textures.len(), textures).0.iter().map(|(_, map)| map.is_some()).collect()
}

/// Named files of an exported 3D object, in write order.
pub(crate) type MeshFiles = Vec<(String, Vec<u8>)>;

/// The files of a 3D object named `stem` in `format` ([`FORMATS_3D`]): `(file name, bytes)`, the
/// OBJ with its MTL after it and the PNG files of `textures` last (an OBJ's opacity maps each after
/// its texture). `textures` holds the picture of each part that has one, in the order of `parts`.
pub(crate) fn mesh_files(stem: &str, format: &str, parts: &[SolidMesh], textures: &[Option<Texture>]) -> Result<MeshFiles, String> {
    check_parts(parts)?;
    if parts.iter().any(|part| part.surface.is_some()) {
        return Err("A library surface needs the document texture resources for 3D export.".into());
    }
    let (images, image) = images(parts.len(), textures);
    let maps: Vec<bool> = images.iter().map(|(_, map)| map.is_some()).collect();
    let names = mesh_file_names(stem, format, &maps)?;
    let pictures: Vec<Arc<Vec<u8>>> = images.iter().map(|(p, _)| p.clone()).collect();
    let scene = Scene { parts, textures, image: &image, pictures: &pictures, maps: &maps };
    let pngs = || pictures.iter().map(|p| p.as_ref().clone());
    let bytes: Vec<Vec<u8>> = match format {
        "obj" => {
            let stem = obj_stem(stem);
            let (obj, mtl) = obj(&stem, &scene);
            let with_maps = images.iter().flat_map(|(p, map)| std::iter::once(p.as_ref().clone()).chain(map.as_ref().map(|m| m.as_ref().clone())));
            [obj.into_bytes(), mtl.into_bytes()].into_iter().chain(with_maps).collect()
        }
        "gltf" => vec![gltf(stem, &scene).into_bytes()],
        "usda" => std::iter::once(usda(stem, &scene).into_bytes()).chain(pngs()).collect(),
        _ => vec![usdz(stem, usda(stem, &scene), pngs())?],
    };
    Ok(names.into_iter().zip(bytes).collect())
}

/// The USDZ file of the object named `stem`: its USDA layer, then its pictures, each on a 64-byte
/// boundary.
fn usdz(stem: &str, layer: String, pictures: impl IntoIterator<Item = Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut members = vec![(format!("{stem}.usda"), layer.into_bytes())];
    members.extend(pictures.into_iter().enumerate().map(|(k, png)| (texture_name(stem, k), png)));
    super::zip::store_aligned(&members, 64)
}

/// The files of a 3D object as [`mesh_files`] writes them, and what the export changed or left out.
/// `library` is what [`LibrarySurfaces::new`] made of the same parts, textures and format.
pub(crate) fn mesh_files_in(
    stem: &str,
    format: &str,
    parts: &[SolidMesh],
    textures: &[Option<Texture>],
    library: Option<LibrarySurfaces>,
) -> Result<(MeshFiles, Vec<String>), String> {
    match library {
        Some(library) => library.files(stem, format, parts),
        None => Ok((mesh_files(stem, format, parts, textures)?, vec![])),
    }
}

/// The parts of an object with their pictures: `image` is each part's index among `pictures`, and
/// `maps` says for each picture whether it has an opacity map.
struct Scene<'a> {
    parts: &'a [SolidMesh],
    textures: &'a [Option<Texture>],
    image: &'a [Option<usize>],
    pictures: &'a [Arc<Vec<u8>>],
    maps: &'a [bool],
}

impl Scene<'_> {
    /// Part `k`'s texture coordinates and picture, when it has a picture.
    fn texture(&self, k: usize) -> Option<(&[[f64; 2]], usize)> {
        let t = self.textures.get(k)?.as_ref()?;
        Some((t.uv.as_slice(), (*self.image.get(k)?)?))
    }

    /// Part `k`'s texture coordinates, one for each corner, 0 to 1 across from the left and down
    /// from the top: its picture's when it has one, else its mesh's own.
    fn coords(&self, k: usize) -> Option<&[[f64; 2]]> {
        let count = self.parts.get(k)?.mesh.positions.len();
        let own = self.parts.get(k).map(|p| p.mesh.uvs.as_slice());
        self.texture(k).map(|(uv, _)| uv).into_iter().chain(own).find(|uv| uv.len() == count && count > 0)
    }

    /// Is some of `material` not opaque: its color, or a part of its picture?
    fn see_through(&self, material: &Material) -> bool {
        material.color[3] < 1.0 || material.image.is_some_and(|i| self.maps.get(i).copied().unwrap_or(false))
    }
}

/// An error when a part's mesh cannot be written as it is: its lists do not match, or a
/// position, normal or texture coordinate is not a number
/// ([`vectorcraft_render::effects::Mesh::check`]).
fn check_parts(parts: &[SolidMesh]) -> Result<(), String> {
    parts.iter().try_for_each(|p| p.mesh.check())
}

/// A material: a color, with a picture that replaces its red, green and blue, and the surface's
/// Roughness and Metallic, written by glTF and USD and omitted by OBJ's MTL.
#[derive(Clone, Copy, PartialEq)]
struct Material {
    color: [f32; 4],
    image: Option<usize>,
    roughness: f64,
    metallic: f64,
}

/// The distinct materials of `scene`'s parts in order, and each part's index among them. With
/// `with_factors`, Roughness and Metallic distinguish materials; otherwise only color and picture do.
fn materials(scene: &Scene, with_factors: bool) -> (Vec<Material>, Vec<usize>) {
    let mut out: Vec<Material> = vec![];
    let index = scene
        .parts
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let m = Material {
                color: p.color,
                image: scene.texture(k).map(|(_, i)| i),
                roughness: p.material.roughness(),
                metallic: p.material.metallic(),
            };
            out.iter().position(|c| c.color == m.color && c.image == m.image && (!with_factors || *c == m)).unwrap_or_else(|| {
                out.push(m);
                out.len() - 1
            })
        })
        .collect();
    (out, index)
}

/// An sRGB channel (0..1) as linear light.
fn linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// A number as text: the shortest decimal that reads back as the same value.
fn num(v: f64) -> String {
    format!("{v}")
}

/// The texture coordinates of each part's corners, down from the picture's top.
type Coords<'a> = dyn Fn(usize) -> Option<&'a [[f64; 2]]> + 'a;

/// The OBJ file of the object named `stem`: `material` is each part's material (from 0) in the MTL
/// file, and `coords` its texture coordinates.
fn obj_meshes(stem: &str, parts: &[SolidMesh], material: &[usize], coords: &Coords) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "mtllib {stem}.mtl");
    let _ = writeln!(o, "o {stem}");
    for p in parts {
        for v in &p.mesh.positions {
            let _ = writeln!(o, "v {} {} {}", num(v[0]), num(v[1]), num(v[2]));
        }
    }
    // OBJ's texture coordinates run up from the picture's bottom.
    for k in 0..parts.len() {
        for uv in coords(k).unwrap_or_default() {
            let _ = writeln!(o, "vt {} {}", num(uv[0]), num(1.0 - uv[1]));
        }
    }
    for p in parts {
        for n in &p.mesh.normals {
            let _ = writeln!(o, "vn {} {} {}", num(n[0]), num(n[1]), num(n[2]));
        }
    }
    let (mut base, mut uv_base) = (1usize, 1usize);
    for (k, p) in parts.iter().enumerate() {
        let _ = writeln!(o, "g Solid_{}", k + 1);
        let _ = writeln!(o, "usemtl Material_{}", material.get(k).copied().unwrap_or(0) + 1);
        let uv = coords(k);
        for t in &p.mesh.triangles {
            if uv.is_some() {
                let [a, b, c] = t.map(|i| i as usize);
                let corner = |i: usize| format!("{}/{}/{}", i + base, i + uv_base, i + base);
                let _ = writeln!(o, "f {} {} {}", corner(a), corner(b), corner(c));
            } else {
                let [a, b, c] = t.map(|i| i as usize + base);
                let _ = writeln!(o, "f {a}//{a} {b}//{b} {c}//{c}");
            }
        }
        base += p.mesh.positions.len();
        uv_base += uv.map_or(0, <[_]>::len);
    }
    o
}

fn obj(stem: &str, scene: &Scene) -> (String, String) {
    let (materials, material) = materials(scene, false);
    let o = obj_meshes(stem, scene.parts, &material, &|k| scene.coords(k));
    let mut m = String::new();
    for (k, mat) in materials.iter().enumerate() {
        let c = mat.color;
        let _ = writeln!(m, "newmtl Material_{}", k + 1);
        match mat.image {
            // The picture holds the color; Kd multiplies it.
            Some(_) => {
                let _ = writeln!(m, "Kd 1 1 1");
            }
            None => {
                let _ = writeln!(m, "Kd {} {} {}", num(f64::from(c[0])), num(f64::from(c[1])), num(f64::from(c[2])));
            }
        }
        // A picture's opacity map holds the opacity, as gray levels.
        let _ = writeln!(m, "d {}", if mat.image.is_some() { "1".to_string() } else { num(f64::from(c[3])) });
        let _ = writeln!(m, "illum 1");
        if let Some(i) = mat.image {
            let _ = writeln!(m, "map_Kd -clamp on {}", texture_name(stem, i));
            if scene.maps.get(i).copied().unwrap_or(false) {
                let _ = writeln!(m, "map_d -clamp on {}", opacity_name(stem, i));
            }
        }
    }
    (o, m)
}

fn gltf(stem: &str, scene: &Scene) -> String {
    let parts = scene.parts;
    let (materials, material) = materials(scene, true);
    let mut buffer: Vec<u8> = vec![];
    let (mut views, mut accessors, mut primitives) = (vec![], vec![], vec![]);
    let mut view = |buffer: &mut Vec<u8>, bytes: Vec<u8>, target: u32| -> usize {
        views.push(json!({ "buffer": 0, "byteOffset": buffer.len(), "byteLength": bytes.len(), "target": target }));
        buffer.extend(bytes);
        views.len() - 1
    };
    for (k, p) in parts.iter().enumerate() {
        let floats = |v: &[[f64; 3]], scale: f64| v.iter().flatten().flat_map(|x| ((x * scale) as f32).to_le_bytes()).collect::<Vec<u8>>();
        let (lo, hi) = p.mesh.bounds().unwrap_or_default();
        let positions = view(&mut buffer, floats(&p.mesh.positions, METERS_PER_POINT), 34962);
        let normals = view(&mut buffer, floats(&p.mesh.normals, 1.0), 34962);
        let indices = view(&mut buffer, p.mesh.triangles.iter().flatten().flat_map(|i| i.to_le_bytes()).collect(), 34963);
        let count = p.mesh.positions.len();
        let at = accessors.len();
        accessors.push(json!({
            "bufferView": positions, "componentType": 5126, "count": count, "type": "VEC3",
            "min": lo.map(|v| (v * METERS_PER_POINT) as f32), "max": hi.map(|v| (v * METERS_PER_POINT) as f32),
        }));
        accessors.push(json!({ "bufferView": normals, "componentType": 5126, "count": count, "type": "VEC3" }));
        accessors.push(json!({ "bufferView": indices, "componentType": 5125, "count": p.mesh.triangles.len() * 3, "type": "SCALAR" }));
        let mut primitive = json!({
            "attributes": { "POSITION": at, "NORMAL": at + 1 },
            "indices": at + 2,
            "material": material.get(k).copied().unwrap_or(0),
        });
        // glTF's texture coordinates run down from the picture's top, as the picture's own do.
        if let Some(uv) = scene.coords(k) {
            let bytes = uv.iter().flatten().flat_map(|x| (*x as f32).to_le_bytes()).collect();
            let coords = view(&mut buffer, bytes, 34962);
            primitive["attributes"]["TEXCOORD_0"] = json!(accessors.len());
            accessors.push(json!({ "bufferView": coords, "componentType": 5126, "count": count, "type": "VEC2" }));
        }
        primitives.push(primitive);
    }
    let materials: Vec<Value> = materials
        .iter()
        .enumerate()
        .map(|(k, mat)| {
            let c = mat.color;
            let mut m = json!({
                "name": format!("Material_{}", k + 1),
                "pbrMetallicRoughness": {
                    "baseColorFactor": [linear(c[0]), linear(c[1]), linear(c[2]), c[3]],
                    "metallicFactor": mat.metallic,
                    "roughnessFactor": mat.roughness,
                },
                "doubleSided": true,
            });
            if let Some(i) = mat.image {
                // The picture holds the color and the opacity; the factor multiplies them.
                m["pbrMetallicRoughness"]["baseColorFactor"] = json!([1.0, 1.0, 1.0, 1.0]);
                m["pbrMetallicRoughness"]["baseColorTexture"] = json!({ "index": i });
            }
            if scene.see_through(mat) {
                m["alphaMode"] = json!("BLEND");
            }
            m
        })
        .collect();
    let mut doc = json!({
        "asset": { "version": "2.0", "generator": "VectorCraft" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": stem, "mesh": 0 }],
        "meshes": [{ "name": stem, "primitives": primitives }],
        "materials": materials,
        "buffers": [{
            "byteLength": buffer.len(),
            "uri": format!("data:application/octet-stream;base64,{}", vectorcraft_format::base64_encode(&buffer)),
        }],
        "bufferViews": views,
        "accessors": accessors,
    });
    if !scene.pictures.is_empty() {
        // Linear filtering, mipmaps, and coordinates held at the picture's edge.
        doc["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33071 }]);
        doc["textures"] = Value::Array((0..scene.pictures.len()).map(|i| json!({ "sampler": 0, "source": i })).collect());
        doc["images"] = Value::Array(
            scene.pictures.iter().map(|p| json!({ "uri": format!("data:image/png;base64,{}", vectorcraft_format::base64_encode(p)) })).collect(),
        );
    }
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// `name` as a USD prim name: letters, digits and `_`, not starting with a digit.
fn prim_name(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// What closes a USDA layer after the materials [`usda_meshes`] leaves open.
const USDA_END: &str = "    }\n}\n";

/// A USDA layer up to its materials: its header, the root prim `root` and a mesh for each part.
/// `material` is each part's material (from 0), `coords` its texture coordinates and `display` its
/// linear color and opacity in a viewer that shows no materials.
fn usda_meshes(root: &str, parts: &[SolidMesh], material: &[usize], coords: &Coords, display: &dyn Fn(usize) -> [f32; 4]) -> String {
    let triple = |v: [f64; 3]| format!("({}, {}, {})", num(v[0]), num(v[1]), num(v[2]));
    let list = |items: Vec<String>| items.join(", ");
    let mut u = String::new();
    let _ = writeln!(u, "#usda 1.0");
    let _ = writeln!(u, "(\n    defaultPrim = \"{root}\"\n    metersPerUnit = {}\n    upAxis = \"Y\"\n)\n", METERS_PER_POINT);
    let _ = writeln!(u, "def Xform \"{root}\"\n{{");
    for (k, p) in parts.iter().enumerate() {
        let (lo, hi) = p.mesh.bounds().unwrap_or_default();
        let m = material.get(k).copied().unwrap_or(0) + 1;
        let _ = writeln!(u, "    def Mesh \"Solid_{}\" (\n        prepend apiSchemas = [\"MaterialBindingAPI\"]\n    )\n    {{", k + 1);
        let _ = writeln!(u, "        uniform bool doubleSided = 1");
        let _ = writeln!(u, "        float3[] extent = [{}, {}]", triple(lo), triple(hi));
        let _ = writeln!(u, "        int[] faceVertexCounts = [{}]", list(vec!["3".to_string(); p.mesh.triangles.len()]));
        let _ = writeln!(u, "        int[] faceVertexIndices = [{}]", list(p.mesh.triangles.iter().flatten().map(u32::to_string).collect()));
        let _ = writeln!(u, "        rel material:binding = </{root}/Materials/Material_{m}>");
        let _ = writeln!(
            u,
            "        normal3f[] normals = [{}] (\n            interpolation = \"vertex\"\n        )",
            list(p.mesh.normals.iter().map(|n| triple(*n)).collect())
        );
        let _ = writeln!(u, "        point3f[] points = [{}]", list(p.mesh.positions.iter().map(|v| triple(*v)).collect()));
        let c = display(k);
        let _ = writeln!(
            u,
            "        color3f[] primvars:displayColor = [({}, {}, {})] (\n            interpolation = \"constant\"\n        )",
            c[0], c[1], c[2]
        );
        let _ = writeln!(u, "        float[] primvars:displayOpacity = [{}] (\n            interpolation = \"constant\"\n        )", c[3]);
        // USD's texture coordinates run up from the picture's bottom.
        if let Some(uv) = coords(k) {
            let st = list(uv.iter().map(|t| format!("({}, {})", num(t[0]), num(1.0 - t[1]))).collect());
            let _ = writeln!(u, "        texCoord2f[] primvars:st = [{st}] (\n            interpolation = \"vertex\"\n        )");
        }
        let _ = writeln!(u, "        uniform token subdivisionScheme = \"none\"\n    }}\n");
    }
    let _ = writeln!(u, "    def Scope \"Materials\"\n    {{");
    u
}

fn usda(stem: &str, scene: &Scene) -> String {
    let (materials, material) = materials(scene, true);
    let root = prim_name(stem);
    let display = |k: usize| {
        let c = scene.parts[k].color;
        [linear(c[0]), linear(c[1]), linear(c[2]), c[3]]
    };
    let mut u = usda_meshes(&root, scene.parts, &material, &|k| scene.coords(k), &display);
    for (k, mat) in materials.iter().enumerate() {
        let (m, c) = (k + 1, mat.color);
        let at = format!("/{root}/Materials/Material_{m}");
        let _ = writeln!(u, "        def Material \"Material_{m}\"\n        {{");
        let _ = writeln!(u, "            token outputs:surface.connect = <{at}/Surface.outputs:surface>\n");
        let _ = writeln!(u, "            def Shader \"Surface\"\n            {{");
        let _ = writeln!(u, "                uniform token info:id = \"UsdPreviewSurface\"");
        match mat.image {
            // The picture holds the color, and the opacity when the face is not opaque.
            Some(_) => {
                let _ = writeln!(u, "                color3f inputs:diffuseColor.connect = <{at}/Texture.outputs:rgb>");
                if scene.see_through(mat) {
                    let _ = writeln!(u, "                float inputs:opacity.connect = <{at}/Texture.outputs:a>");
                } else {
                    let _ = writeln!(u, "                float inputs:opacity = 1");
                }
            }
            None => {
                let _ = writeln!(u, "                color3f inputs:diffuseColor = ({}, {}, {})", linear(c[0]), linear(c[1]), linear(c[2]));
                let _ = writeln!(u, "                float inputs:opacity = {}", c[3]);
            }
        }
        // UsdPreviewSurface's metallic is 0 when it is not written.
        if mat.metallic != 0.0 {
            let _ = writeln!(u, "                float inputs:metallic = {}", num(mat.metallic));
        }
        let _ = writeln!(u, "                float inputs:roughness = {}", num(mat.roughness));
        let _ = writeln!(u, "                token outputs:surface\n            }}");
        if let Some(i) = mat.image {
            let _ = writeln!(u, "\n            def Shader \"Texture\"\n            {{");
            let _ = writeln!(u, "                uniform token info:id = \"UsdUVTexture\"");
            let _ = writeln!(u, "                asset inputs:file = @{}@", texture_name(stem, i));
            let _ = writeln!(u, "                float2 inputs:st.connect = <{at}/Coordinates.outputs:result>");
            let _ = writeln!(u, "                token inputs:sourceColorSpace = \"sRGB\"");
            let _ = writeln!(u, "                token inputs:wrapS = \"clamp\"");
            let _ = writeln!(u, "                token inputs:wrapT = \"clamp\"");
            let _ = writeln!(u, "                float3 outputs:rgb");
            if scene.see_through(mat) {
                let _ = writeln!(u, "                float outputs:a");
            }
            let _ = writeln!(u, "            }}");
            let _ = writeln!(u, "\n            def Shader \"Coordinates\"\n            {{");
            let _ = writeln!(u, "                uniform token info:id = \"UsdPrimvarReader_float2\"");
            let _ = writeln!(u, "                string inputs:varname = \"st\"");
            let _ = writeln!(u, "                float2 outputs:result\n            }}");
        }
        let _ = writeln!(u, "        }}");
    }
    u.push_str(USDA_END);
    u
}

/// Does the filled area of any path of `art`, a group of filled paths
/// ([`vectorcraft_render::effects::mesh_graphics_art`]), overlap one of `triangles`, whose corners
/// lie at the points `corners`? A hole of the face has no triangles, so art in it does not. Curves
/// are followed within 1/100,000 of the face's size. `steps` counts the work, and past
/// [`MAX_REACH_STEPS`] the answer is yes for a path whose bounds overlap the face.
fn reaches(art: &Node, corners: &[Point], triangles: &[[u32; 3]], steps: &mut u64) -> bool {
    let Some(face) = corners.iter().map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) else { return false };
    let size = face.width().max(face.height());
    // An area that only touches an edge does not overlap it, whichever way the numbers are rounded.
    let rounding = 1e-9 * size;
    let overlap = |a: Rect, b: Rect| a.x0.max(b.x0) < a.x1.min(b.x1) && a.y0.max(b.y0) < a.y1.min(b.y1);
    art.children().into_iter().flatten().any(|n| {
        let NodeKind::Path { path, rule, .. } = &n.kind else { return false };
        let Some(bounds) = path.bounds().filter(|b| overlap(*b, face)) else { return false };
        let Some(edges) = straight_edges(path, 1e-5 * size, steps) else { return true };
        triangles.iter().any(|t| {
            *steps = steps.saturating_add(1);
            if *steps > MAX_REACH_STEPS {
                return true;
            }
            let [Some(a), Some(b), Some(c)] = t.map(|i| usize::try_from(i).ok().and_then(|i| corners.get(i)).copied()) else { return false };
            if !overlap(Rect::from_points(a, b).union_pt(c), bounds) {
                return false;
            }
            *steps = steps.saturating_add(edges.len() as u64);
            if *steps > MAX_REACH_STEPS {
                return true;
            }
            let (b, c) = if (b - a).cross(c - a) < 0.0 { (c, b) } else { (b, c) };
            // How far a point lies inside each side of the triangle.
            let sides = [(a, b), (b, c), (c, a)].map(|(p, q)| (p, Vec2::new(p.y - q.y, q.x - p.x) / (q - p).hypot()));
            let inside = |p: Point| sides.map(|(on, inward)| (p - on).dot(inward) - rounding);
            let middle = Point::new((a.x + b.x + c.x) / 3.0, (a.y + b.y + c.y) / 3.0);
            // Without an edge of the area in it, the triangle lies wholly inside or outside.
            inside(middle).iter().all(|d| *d > 0.0)
                && (edges.iter().any(|(p, q)| enters(inside(*p), inside(*q))) || {
                    let winding = winding(&edges, middle);
                    match rule {
                        FillRule::NonZero => winding != 0,
                        FillRule::EvenOdd => winding % 2 != 0,
                    }
                })
        })
    })
}

/// Does a straight line have a part inside a triangle, given how far its start and its end lie
/// inside each side?
fn enters(start: [f64; 3], end: [f64; 3]) -> bool {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (a, b) in start.into_iter().zip(end) {
        if a <= 0.0 && b <= 0.0 {
            return false;
        }
        if a < 0.0 {
            from = from.max(a / (a - b));
        } else if b < 0.0 {
            to = to.min(a / (a - b));
        }
    }
    from < to
}

/// How many times the closed contours of `edges` go around `p`.
fn winding(edges: &[(Point, Point)], p: Point) -> i64 {
    let around = |(a, b): &(Point, Point)| {
        let down = a.y <= p.y;
        if down == (b.y <= p.y) || a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) <= p.x {
            return 0;
        }
        if down { 1 } else { -1 }
    };
    edges.iter().map(around).sum()
}

/// The edges of the filled area of `path`, its curves cut into straight pieces within `tolerance`:
/// an open contour is filled up to the straight line back to its start. `None` when they take
/// `steps` past [`MAX_REACH_STEPS`].
fn straight_edges(path: &PathData, tolerance: f64, steps: &mut u64) -> Option<Vec<(Point, Point)>> {
    let mut edges = vec![];
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    let taken = std::cell::Cell::new(*steps);
    // Past the limit no further curve is followed.
    let elements = path.to_bezpath().into_iter().take_while(|_| taken.get() <= MAX_REACH_STEPS);
    let mut edge = |a: Point, b: Point| {
        taken.set(taken.get().saturating_add(STEPS_PER_EDGE));
        if a != b && taken.get() <= MAX_REACH_STEPS {
            edges.push((a, b));
        }
    };
    craft_geom::flatten(elements, tolerance, |el| match el {
        PathEl::MoveTo(p) => {
            edge(last, start);
            (start, last) = (p, p);
        }
        PathEl::LineTo(p) => {
            edge(last, p);
            last = p;
        }
        PathEl::ClosePath => {
            edge(last, start);
            last = start;
        }
        PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
    });
    edge(last, start);
    *steps = taken.get();
    (*steps <= MAX_REACH_STEPS).then_some(edges)
}

/// The pictures of the gradients and patterns of `parts` ([`SolidMesh::paint`]) and of the graphics
/// on them ([`SolidMesh::graphics`]), one for each part in order (`None` for a part of one color
/// whose graphics, if it has any, draw nothing, and for a part with a library surface): the part's
/// paint with its graphics drawn over it, flat and unshaded
/// ([`vectorcraft_render::effects::mesh_graphics_art`]), over the bounds of the art points of its
/// corners, `size` pixels along the longer side. Parts with the same paint,
/// opacities, bounds and graphics on their face, whose symbols were read alike, share one picture.
/// `budget` counts what the pictures take, and every call of one export shares it
/// ([`TextureBudget`]): an error when the graphics pass it, while a part with a gradient or pattern
/// alone goes without a picture, and is written in its one color ([`SolidMesh::color`]).
/// The pictures read their symbols through `reads`, which every call of one export shares too
/// ([`TextureReads`]).
pub(crate) fn textures<'a>(
    doc: &'a Document,
    parts: &[SolidMesh],
    size: u32,
    budget: &mut TextureBudget,
    reads: &mut TextureReads<'a>,
) -> Result<Vec<Option<Texture>>, String> {
    let mut renderer: Option<vectorcraft_render::Renderer> = None;
    let mut drawn: Vec<Drawn> = vec![];
    let mut out = vec![];
    for part in parts {
        // A library surface shows its own maps in place of a picture.
        if part.surface.is_some() {
            if let Some(g) = part.graphics.as_ref().filter(|_| !budget.covered) {
                budget.covered = match vectorcraft_render::effects::mesh_graphics_art(reads.reader(doc, g), NodeId(0), g) {
                    Ok(art) => art.is_some_and(|art| reaches(&art, &g.art, &part.mesh.triangles, &mut 0)),
                    Err(_) => true,
                };
            }
            out.push(None);
            continue;
        }
        let (mut g, mut paint) = (part.graphics.as_ref(), part.paint.as_ref().filter(|p| shows(doc, &p.paint)));
        // The picture of a side unrolled has no place for paint that lies in the art's plane: a side
        // that shows graphics takes its one color under them, and one that shows none its paint.
        if let (Some(on), true) = (g.filter(|g| g.unrolled), paint.is_some()) {
            let art = vectorcraft_render::effects::mesh_graphics_art(reads.reader(doc, on), NodeId(0), on)?;
            if art.is_some_and(|art| reaches(&art, &on.art, &part.mesh.triangles, &mut 0)) {
                paint = None;
            } else {
                g = None;
            }
        }
        let frame = match (g, paint) {
            (Some(g), _) => texture_frame(g),
            (None, Some(p)) => paint_frame(p),
            (None, None) => None,
        };
        let Some(frame) = frame else {
            out.push(None);
            continue;
        };
        let scale = f64::from(size) / frame.width().max(frame.height());
        let fit = |side: f64| ((side * scale).ceil() as u32).clamp(1, size);
        let (w, h) = (fit(frame.width()), fit(frame.height()));
        // Every face reads its symbols through its effect's reader, a face whose picture was drawn
        // already included, so the effect's faces stay within one work limit.
        let read = g.map_or_else(Vec::new, |g| vectorcraft_render::effects::mesh_graphics_read(reads.reader(doc, g), g));
        let on_face: Vec<&MappedGraphic> = g.into_iter().flat_map(|g| g.graphics.iter().filter(|m| m.face == g.face)).collect();
        let (opacity, object) = g.map(|g| (g.opacity, g.object)).or(paint.map(|p| (p.opacity, p.object))).unwrap_or((1.0, 1.0));
        let colors = (part.color, opacity, object);
        let center = g.map_or(craft_geom::Point::ZERO, |g| g.center);
        let paint = paint.map(|p| (&p.paint, p.fit));
        let same = |d: &&Drawn| {
            d.colors == colors
                && d.frame == frame
                && d.center == center
                && d.read == read
                && d.graphics.iter().eq(on_face.iter().copied())
                && d.paint.as_ref().map(|(p, fit)| (p, *fit)) == paint
        };
        let png = match drawn.iter().find(same) {
            Some(d) => d.picture.clone(),
            None => {
                let art = match g {
                    Some(g) => vectorcraft_render::effects::mesh_graphics_art(reads.reader(doc, g), NodeId(0), g)?,
                    None => None,
                };
                let graphics = art.is_some();
                let mut made = None;
                if graphics || paint.is_some() {
                    if budget.draw(u64::from(w) * u64::from(h), graphics) {
                        let renderer = renderer.get_or_insert_with(vectorcraft_render::Renderer::new);
                        let (png, opacity) = picture(doc, renderer, (colors, paint), art, (frame, scale), (w, h))?;
                        let bytes = png.len().saturating_add(opacity.as_ref().map_or(0, |o| o.len()));
                        if budget.keep(bytes, graphics) {
                            made = Some((png, opacity));
                        } else if graphics {
                            return Err(format!(
                                "the graphics' textures take more than {} MiB: lower textureSize (now {size})",
                                library_materials::MAX_IMAGE_BYTES >> 20
                            ));
                        }
                    } else if graphics {
                        return Err(format!("the graphics need more than {MAX_TEXTURE_PIXELS} pixels of textures: lower textureSize (now {size})"));
                    }
                }
                let graphics = on_face.into_iter().cloned().collect();
                let paint = paint.map(|(p, fit)| (p.clone(), fit));
                drawn.push(Drawn { colors, paint, frame, center, graphics, read, picture: made.clone() });
                made
            }
        };
        let art = g.map(|g| &g.art).or(part.paint.as_ref().map(|p| &p.art));
        out.push(png.zip(art).map(|((png, opacity), art)| {
            let uv = art.iter().map(|p| [(p.x - frame.x0) * scale / f64::from(w), (p.y - frame.y0) * scale / f64::from(h)]).collect();
            Texture { png, opacity, uv }
        }));
    }
    Ok(out)
}

/// What the pictures of one export take so far ([`textures`]): the pixels drawn, and the bytes of
/// the PNG files kept, opacity maps included in every format. The pictures of gradients and patterns
/// without graphics take at most half of each limit, and an export whose graphics or library
/// materials then pass a limit is made again without them ([`TextureBudget::export`]).
#[derive(Debug, Default)]
pub(crate) struct TextureBudget {
    /// The pixels drawn for every picture.
    pub pixels: u64,
    /// The bytes of every PNG kept.
    pub bytes: usize,
    /// The pixels and bytes of the pictures without graphics.
    pub painted: (u64, usize),
    /// A gradient or pattern went without a picture past the limits.
    pub plain: bool,
    /// Graphics went without a picture on a part with a library surface, which shows its own maps.
    pub covered: bool,
    /// No gradient or pattern without graphics gets a picture.
    pub colors_only: bool,
}

impl TextureBudget {
    /// An export made by `make` with a budget of its own, and that budget as the export leaves it.
    /// The pictures of gradients and patterns never keep an export from being made: when it fails
    /// after drawing some, it is made again with those solids in one color.
    pub fn export<T, E>(mut make: impl FnMut(&mut Self) -> Result<T, E>) -> Result<(T, Self), E> {
        let mut budget = Self::default();
        let mut made = make(&mut budget);
        if made.is_err() && budget.painted.0 > 0 {
            budget = Self { colors_only: true, ..Self::default() };
            made = make(&mut budget);
        }
        made.map(|made| (made, budget))
    }

    /// Take `pixels` for a picture, with `graphics` or without; false, taking none, past the limit.
    fn draw(&mut self, pixels: u64, graphics: bool) -> bool {
        let (all, painted) = (self.pixels.saturating_add(pixels), self.painted.0.saturating_add(pixels));
        if all > MAX_TEXTURE_PIXELS || !graphics && (self.colors_only || painted > MAX_TEXTURE_PIXELS / 2) {
            self.plain |= !graphics;
            return false;
        }
        self.pixels = all;
        if !graphics {
            self.painted.0 = painted;
        }
        true
    }

    /// Take `bytes` for the PNG files of a picture, as [`TextureBudget::draw`] takes its pixels.
    fn keep(&mut self, bytes: usize, graphics: bool) -> bool {
        let limit = library_materials::MAX_IMAGE_BYTES;
        let (all, painted) = (self.bytes.saturating_add(bytes), self.painted.1.saturating_add(bytes));
        if all > limit || !graphics && painted > limit / 2 {
            self.plain |= !graphics;
            return false;
        }
        self.bytes = all;
        if !graphics {
            self.painted.1 = painted;
        }
        true
    }
}

/// Does `paint` draw in `doc`? A pattern the document does not have, or one without art, does not.
fn shows(doc: &Document, paint: &Paint) -> bool {
    match paint {
        Paint::Pattern { pattern, .. } => doc.pattern(pattern).is_some_and(|p| !p.art.is_empty()),
        _ => true,
    }
}

/// Does a USDA export of `parts` have a picture: does one of them carry a library material with a map
/// the format reads, a gradient or a pattern, or graphics whose corners span an area and that draw
/// something ([`textures`])? Nothing is rendered, and the parts read their symbols as [`textures`]
/// reads them.
pub fn draws_textures(doc: &Document, parts: &[SolidMesh]) -> bool {
    let mut reads = TextureReads::default();
    parts.iter().any(|p| {
        if let Some(surface) = &p.surface {
            return surface.maps.keys().any(|role| library_materials::reads_map(surface, *role));
        }
        let paint = p.paint.as_ref().filter(|p| shows(doc, &p.paint));
        match &p.graphics {
            Some(g) => {
                texture_frame(g).is_some()
                    && (paint.is_some() || matches!(vectorcraft_render::effects::mesh_graphics_art(reads.reader(doc, g), NodeId(0), g), Ok(Some(_))))
            }
            None => paint.and_then(paint_frame).is_some(),
        }
    })
}

/// The readers [`TextureReads`] keeps: one for each of the 3D effects whose parts were drawn last.
const KEPT_READERS: usize = 3;

/// The symbol reads of one export's texture pictures: one reader for each effect's list of
/// graphics, which every face of the effect carries ([`MeshGraphics::graphics`]), so the faces of
/// one effect read each symbol once within one work limit, as the canvas reads them for the effect.
/// An effect's parts come one after another, and only the [`KEPT_READERS`] readers used last are
/// kept, with the art they read: the art read for earlier effects is dropped, so the export holds
/// at most that many effects' art however many it draws.
#[derive(Default)]
pub(crate) struct TextureReads<'a> {
    /// The readers, the one used last at the end.
    readers: Vec<(Vec<MappedGraphic>, SymbolArt<'a>)>,
}

impl<'a> TextureReads<'a> {
    /// The reader of `g`'s list of graphics, made when that list is not among the readers kept;
    /// making one drops the reader used longest ago when [`KEPT_READERS`] are kept already.
    fn reader(&mut self, doc: &'a Document, g: &MeshGraphics) -> &mut SymbolArt<'a> {
        let reader = match self.readers.iter().position(|(list, _)| *list == g.graphics) {
            Some(k) => self.readers.remove(k),
            None => {
                if self.readers.len() >= KEPT_READERS {
                    self.readers.remove(0);
                }
                (g.graphics.clone(), SymbolArt::new(Some(doc)))
            }
        };
        self.readers.push(reader);
        let last = self.readers.len() - 1;
        &mut self.readers[last].1
    }
}

/// The part of the art's plane a picture of `g` covers: the bounds of its corners' art points, when
/// they span an area.
fn texture_frame(g: &MeshGraphics) -> Option<Rect> {
    g.art_bounds().filter(|r| r.width() > 1e-9 && r.height() > 1e-9 && r.width().is_finite() && r.height().is_finite())
}

/// The part of the art's plane a picture of gradient or pattern `p` covers: the bounds of its
/// corners' art points, which may lie on one level or upright line (a straight line revolved).
fn paint_frame(p: &MeshPaint) -> Option<Rect> {
    p.art_bounds().filter(|r| {
        let side = r.width().max(r.height());
        side > 1e-9 && r.width().is_finite() && r.height().is_finite()
    })
}

/// A picture [`textures`] drew, and what it was drawn from.
struct Drawn {
    /// The part's color, the opacity of its face and the opacity of its object.
    colors: ([f32; 4], f32, f32),
    /// The gradient or pattern drawn in place of the color, and the box it fits ([`MeshPaint::fit`]).
    paint: Option<(Paint, Option<Rect>)>,
    /// The part of the art's plane the picture covers.
    frame: Rect,
    /// The center the graphics are placed about ([`MeshGraphics::center`]).
    center: craft_geom::Point,
    /// The graphics on the part's face.
    graphics: Vec<MappedGraphic>,
    /// Whether the symbol of each of `graphics` was read ([`vectorcraft_render::effects::mesh_graphics_read`]).
    read: Vec<bool>,
    /// The PNG with its opacity map; `None` when nothing is drawn, or past the export's limits.
    picture: Option<Picture>,
}

/// A gradient or pattern and the box it fits ([`MeshPaint::fit`]).
type FittedPaint<'a> = (&'a Paint, Option<Rect>);

/// `paint` and the area to fill with it, `back` or a larger one, so that it draws on `back` as it
/// draws on the art it fits (`fit`). The points of a freeform gradient spread by a fraction of half
/// the longer side of the area filled: each fraction is scaled from `fit` to the area, which grows
/// past `back` where a fraction would pass 1. Other paints stay as they are.
fn ground_paint((paint, fit): FittedPaint, back: Rect) -> (Paint, Rect) {
    let (mut paint, mut area) = (paint.clone(), back);
    if let (Paint::Gradient(g), Some(fit)) = (&mut paint, fit)
        && g.gradient.kind == GradientKind::Freeform
        && let Some(f) = &mut g.freeform
    {
        let own = spread_scale(fit);
        let widest = f.points.iter().map(|p| p.spread.clamp(0.0, 1.0)).fold(0.0, f32::max);
        let short = f64::from(widest) * own - spread_scale(back);
        if short > 0.0 {
            area = back.inflate(short, short);
        }
        let ratio = own / spread_scale(area);
        for p in &mut f.points {
            p.spread = (f64::from(p.spread.clamp(0.0, 1.0)) * ratio) as f32;
        }
    }
    (paint, area)
}

/// `art` drawn over `paint`, or over `color` without one, as a PNG of `w` × `h` pixels whose top left
/// is `frame`'s top left, at `scale` pixels a point, with a grayscale PNG of its alpha when some of
/// it is not opaque. As on the canvas, the art and the paint are drawn at `face` (the opacity of the
/// face's fill or stroke), the color at its own opacity without `object`'s, and `object` (the
/// object's opacity) applies to the whole picture.
fn picture(
    doc: &Document,
    renderer: &mut vectorcraft_render::Renderer,
    ((color, face, object), paint): (([f32; 4], f32, f32), Option<FittedPaint>),
    art: Option<Node>,
    (frame, scale): (Rect, f64),
    (w, h): (u32, u32),
) -> Result<Picture, String> {
    // The color reaches two pixels past the frame, so the picture's edge pixels are covered.
    let reach = 2.0 / scale;
    let back = Rect::new(frame.x0 - reach, frame.y0 - reach, frame.x0 + f64::from(w) / scale + reach, frame.y0 + f64::from(h) / scale + reach);
    let (fill, area) = match paint {
        Some(paint) => ground_paint(paint, back),
        None => (Paint::solid(Color::rgb(color[0], color[1], color[2])), back),
    };
    let mut ground = Node::path(NodeId(0), craft_geom::shapes::rectangle(area), Appearance::basic(fill, Paint::None, 0.0));
    let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let object = unit(object);
    // The color's opacity has the face's and the object's in it; a gradient draws its stops' own.
    ground.opacity = if paint.is_some() {
        unit(face)
    } else if object > 0.0 {
        unit(color[3] / object)
    } else {
        0.0
    };
    let art = art.map(|mut art| {
        art.opacity *= unit(face);
        Arc::new(art)
    });
    let mut group = Node::group(NodeId(0), std::iter::once(Arc::new(ground)).chain(art).collect());
    group.opacity = object;
    let group = Arc::new(group);
    let (pw, ph) = (u16::try_from(w).map_err(|_| "texture too large")?, u16::try_from(h).map_err(|_| "texture too large")?);
    let view = Affine::scale(scale) * Affine::translate((-frame.x0, -frame.y0));
    let drawn = renderer.render_node(doc, &group, pw, ph, view).ok_or_else(|| "the graphics could not be drawn".to_string())?;
    let alpha: Vec<u8> = drawn.pixels.iter().skip(3).step_by(4).copied().collect();
    let opacity = if alpha.iter().all(|a| *a == 255) {
        None
    } else {
        let gray = image::GrayImage::from_raw(w, h, alpha).ok_or("the texture's opacity could not be drawn")?;
        let mut png = vec![];
        gray.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| format!("PNG encoding failed: {e}"))?;
        Some(Arc::new(png))
    };
    Ok((Arc::new(drawn.to_png()?), opacity))
}

#[cfg(test)]
mod tests;
