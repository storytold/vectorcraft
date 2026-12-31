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
//! drawn over it, on the face's own mesh. The picture of a side is the side laid out flat, with its
//! paint where it lies on the side ([`unrolled`]). A symbol that Map Art maps onto a surface of a 3D
//! (Classic) object is drawn the same way. glTF embeds each PNG as a data URI, USDZ stores it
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

use craft_geom::kurbo::flatten;
use craft_geom::{Affine, PathData, PathEl, Point, Rect, Shape as _};
use serde_json::{Value, json};
use vectorcraft_doc::color::freeform::spread_scale;
use vectorcraft_doc::color::{Color, GradientKind, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, cancel};
use vectorcraft_render::effects::{ColorMap, MappedGraphic, MeshGraphics, MeshPaint, SolidMesh, SurfaceMap, SymbolArt, paths_reach, rendered};

mod library_materials;
mod unrolled;
pub(crate) use library_materials::LibrarySurfaces;
use unrolled::{Layout, MAX_STEPS};

/// The formats a 3D asset exports to, as `assets.set3DFormat` names them: USDA first, the default.
pub const FORMATS_3D: [&str; 4] = ["usda", "usdz", "gltf", "obj"];
/// The extensions of the files [`mesh_files`] writes: those of [`FORMATS_3D`], an OBJ's materials and the
/// textures.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const EXTENSIONS_3D: [&str; 6] = ["usda", "usdz", "gltf", "obj", "mtl", "png"];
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
/// top). `opacity` is a grayscale PNG of the picture's alpha when some of it is not opaque, and
/// `size` the picture's width and height in pixels. `map_art`: the picture shows the symbol that Map
/// Art maps onto the part, over its surface laid out flat.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Texture {
    pub png: Arc<Vec<u8>>,
    pub opacity: Option<Arc<Vec<u8>>>,
    pub uv: Vec<[f64; 2]>,
    pub size: (u32, u32),
    pub map_art: bool,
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

/// For each of `textures`, whether another was drawn apart from it with sides within a pixel of its own. Only those can be
/// the same picture at a larger `textureSize`, which needs sides of the same length there.
pub(crate) fn may_match_larger(textures: &[Option<Texture>]) -> Vec<bool> {
    let near = |a: &Texture, b: &Texture| a.size.0.abs_diff(b.size.0) <= 1 && a.size.1.abs_diff(b.size.1) <= 1;
    let matched = |a: &Texture| textures.iter().flatten().any(|b| near(a, b) && !Arc::ptr_eq(&a.png, &b.png));
    textures.iter().map(|t| t.as_ref().is_some_and(matched)).collect()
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
/// lie at the points `corners` ([`paths_reach`])?
fn reaches(art: &Node, corners: &[Point], triangles: &[[u32; 3]], steps: &mut u64) -> bool {
    let paths = art.children().into_iter().flatten().filter_map(|n| {
        let NodeKind::Path { path, rule, .. } = &n.kind else { return None };
        let path: &PathData = path;
        Some((path, *rule))
    });
    paths_reach(paths, corners, triangles, steps)
}

/// The pictures of the gradients and patterns of `parts` ([`SolidMesh::paint`]) and of the graphics
/// on them ([`SolidMesh::graphics`]), one for each part in order (`None` for a part of one color
/// whose graphics, if it has any, draw nothing, and for a part with a library surface): the part's
/// paint with its graphics drawn over it, flat and unshaded
/// ([`vectorcraft_render::effects::mesh_graphics_art`]), over the bounds of the art points of its
/// corners, `size` pixels along the longer side. Parts with the same paint, opacities, bounds,
/// color adjustments and graphics on their face, whose symbols were read alike, share one picture. On
/// a side unrolled the paint is laid out as the side is ([`Layout`]), and the side has a picture of
/// its own.
/// `budget` counts what the pictures take, and every call of one export shares it
/// ([`TextureBudget`]): an error when the graphics pass it, while a part with a gradient or pattern
/// alone goes without a picture, and is written in its one color ([`SolidMesh::color`]), which a side
/// has under its graphics when its paint passes it.
/// A symbol that Map Art maps onto the part ([`MeshGraphics::map`]) is drawn and counted as graphics
/// are.
/// The pictures read their symbols through `reads`, which every call of one export shares too
/// ([`TextureReads`]). A canceled export ([`cancel`]) stops with an error before the next part and
/// never keeps the picture under way, which the renderer leaves half drawn.
pub(crate) fn textures<'a, 'p>(
    doc: &'a Document,
    parts: impl IntoIterator<Item = &'p SolidMesh>,
    size: u32,
    budget: &mut TextureBudget,
    reads: &mut TextureReads<'a>,
) -> Result<Vec<Option<Texture>>, String> {
    let mut renderer: Option<vectorcraft_render::Renderer> = None;
    let mut drawn: Vec<Drawn> = vec![];
    let parts: Vec<&SolidMesh> = parts.into_iter().collect();
    // The triangles that dividing the facets under Map Art may still add to the parts, and the parts
    // whose own are not taken from them yet. They are counted when a later part has paint to lay out.
    let mut spare = vectorcraft_render::effects::mapped_spare(parts.iter().copied());
    let mut undivided: Vec<&SolidMesh> = vec![];
    let mut out = vec![];
    for part in parts {
        cancel::check().map_err(|e| e.to_string())?;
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
        // A side that shows none of its graphics takes the picture of its paint alone, flat as the art.
        if let (Some(on), true) = (g.filter(|g| g.unrolled), paint.is_some()) {
            let art = vectorcraft_render::effects::mesh_graphics_art(reads.reader(doc, on), NodeId(0), on)?;
            if art.is_none_or(|art| !reaches(&art, &on.art, &part.mesh.triangles, &mut 0)) {
                g = None;
            }
        }
        // Where a side's paint lies on it. Only this needs the facets that the export divides.
        let under = g.zip(paint).filter(|(g, _)| g.unrolled);
        let mut left = None;
        let facets = under.filter(|(g, _)| mapped(g).is_some() && !budget.colors_only).and_then(|(_, p)| {
            for part in std::mem::take(&mut undivided) {
                vectorcraft_render::effects::spend_mapped(part, &mut spare);
            }
            vectorcraft_render::effects::mapped_facets(part, &p.art, left.insert(spare))
        });
        let mut layout = under.map(|(g, p)| Layout::of((g, p), &part.mesh.triangles, facets));
        budget.averaged |= part.averaged;
        let frame = match (g, paint) {
            (Some(g), _) => texture_frame(g),
            (None, Some(p)) => paint_frame(p),
            (None, None) => None,
        };
        let Some(frame) = frame else {
            out.push(None);
            continue;
        };
        let (scale, (w, h)) = picture_size(frame, size);
        // Past the limits a side has one color under its graphics, and equal sides share a picture.
        if layout.as_ref().is_some_and(|l| !l.take(budget, (frame, scale), (w, h))) {
            (layout, paint) = (None, None);
        }
        // Every face reads its symbols through its effect's reader, a face whose picture was drawn
        // already included, so the effect's faces stay within one work limit.
        let read = g.map_or_else(Vec::new, |g| vectorcraft_render::effects::mesh_graphics_read(reads.reader(doc, g), g));
        let on_face: Vec<&MappedGraphic> = g.into_iter().flat_map(|g| g.graphics.iter().filter(|m| m.face == g.face)).collect();
        let map = g.and_then(mapped);
        let map_art = map.is_some();
        let recolor = g.and_then(|g| g.recolor.clone());
        let (opacity, object) = g.map(|g| (g.opacity, g.object)).or(paint.map(|p| (p.opacity, p.object))).unwrap_or((1.0, 1.0));
        let colors = (part.color, opacity, object);
        let center = g.map_or(craft_geom::Point::ZERO, |g| g.center);
        let mut paint = paint.map(|p| (&p.paint, p.fit, p.traced.as_ref()));
        let mut art_of = |g: &MeshGraphics| vectorcraft_render::effects::mesh_graphics_art(reads.reader(doc, g), NodeId(0), g);
        // A side's paint lies on it alone, so its picture is its own. Past the bytes that gradients and
        // patterns share, the side has one color too.
        let (mut laid, mut placed) = (None, None);
        if let (Some(layout), Some(g)) = (layout, g) {
            let art = art_of(g)?;
            laid = face_picture(doc, &mut renderer, budget, (colors, paint, Some(layout), map_art), art.clone(), (frame, scale), (w, h))?;
            if laid.is_none() {
                (paint, placed) = (None, Some(art));
            }
        }
        let same = |d: &&Drawn| {
            d.colors == colors
                && d.frame == frame
                && d.center == center
                && d.read == read
                && d.map == map
                && d.recolor == recolor
                && d.graphics.iter().eq(on_face.iter().copied())
                && d.paint.as_ref().map(|(p, fit, traced)| (p, *fit, traced.as_ref())) == paint
        };
        let png = if laid.is_some() {
            laid
        } else if let Some(d) = drawn.iter().find(same) {
            d.picture.clone()
        } else {
            let art = match (placed, g) {
                (Some(art), _) => art,
                (None, Some(g)) => art_of(g)?,
                (None, None) => None,
            };
            let made = face_picture(doc, &mut renderer, budget, (colors, paint, None, map_art), art, (frame, scale), (w, h))?;
            let graphics = on_face.into_iter().cloned().collect();
            let paint = paint.map(|(p, fit, traced)| (p.clone(), fit, traced.cloned()));
            drawn.push(Drawn { colors, paint, frame, center, graphics, map, recolor, read, picture: made.clone() });
            made
        };
        match left {
            Some(left) if png.is_some() => spare = left,
            None if png.is_some() && map_art => undivided.push(part),
            _ => {}
        }
        let art = g.map(|g| &g.art).or(part.paint.as_ref().map(|p| &p.art));
        out.push(png.zip(art).map(|((png, opacity), art)| {
            let uv = art.iter().map(|p| [(p.x - frame.x0) * scale / f64::from(w), (p.y - frame.y0) * scale / f64::from(h)]).collect();
            Texture { png, opacity, uv, size: (w, h), map_art }
        }));
    }
    Ok(out)
}

/// The pixels a point of a picture over `frame` at `textureSize` `size`, and its width and height in
/// pixels.
fn picture_size(frame: Rect, size: u32) -> (f64, (u32, u32)) {
    let scale = f64::from(size) / frame.width().max(frame.height());
    let fit = |side: f64| ((side * scale).ceil() as u32).clamp(1, size);
    (scale, (fit(frame.width()), fit(frame.height())))
}

/// The picture of one face for [`textures`]: `art`, the graphics on it, drawn over its paint, or over
/// its color without one ([`picture`]). `None` when it has neither art nor paint, when the picture of
/// a paint alone passes the limits, and when no outline places its gradient: the face takes its one
/// color. An error when the graphics pass the limits. On a side unrolled `layout` places the paint
/// ([`Layout::pixels`]), for which the caller made room in `budget`. The bytes of that picture count
/// as those of a paint alone, and past them it is `None` too: the caller draws the art over the side's
/// color. The first picture makes `renderer`. `budget` takes the pixels and lines of the picture at its
/// `counted_size`, when it has one.
fn face_picture(
    doc: &Document,
    renderer: &mut Option<vectorcraft_render::Renderer>,
    budget: &mut TextureBudget,
    (mut colors, paint, layout, covers): (FaceColors, Option<FacePaint>, Option<Layout>, bool),
    art: Option<Node>,
    (frame, scale): (Rect, f64),
    (w, h): (u32, u32),
) -> Result<Option<Picture>, String> {
    let (graphics, size) = (art.is_some(), w.max(h));
    let (counted_scale, (counted_w, counted_h)) = budget.counted_size.map_or((scale, (w, h)), |size| picture_size(frame, size));
    let paint = paint.filter(|(.., traced)| layout.is_some() || traced.is_none_or(|art| budget.trace(art, counted_scale)));
    if !graphics && paint.is_none() {
        return Ok(None);
    }
    if !budget.draw(u64::from(counted_w) * u64::from(counted_h), graphics) {
        if graphics {
            return Err(format!("the graphics need more than {MAX_TEXTURE_PIXELS} pixels of textures: lower textureSize (now {size})"));
        }
        return Ok(None);
    }
    let renderer = renderer.get_or_insert_with(vectorcraft_render::Renderer::new);
    // Whether the picture holds a paint laid out on a side.
    let mut laid = false;
    let ground = match (paint, layout) {
        (Some(_), Some(layout)) => {
            let pixels = layout.pixels(doc, renderer, (frame, scale), (w, h));
            cancel::check().map_err(|e| e.to_string())?;
            budget.averaged |= pixels.is_none();
            laid = pixels.is_some();
            if laid {
                // With Map Art, the side's opacity holds the average of its gradient's stops, which the
                // pixels have themselves.
                (colors.1, colors.2) = (1.0, layout.opacity());
            }
            pixels.map_or(Ground::Color, Ground::Traced)
        }
        (Some((_, _, Some(traced))), None) => {
            let pixels = traced_pixels(doc, renderer, traced, (frame, scale), (w, h));
            cancel::check().map_err(|e| e.to_string())?;
            budget.averaged |= pixels.is_none();
            pixels.map_or(Ground::Color, Ground::Traced)
        }
        (Some((paint, fit, None)), None) => Ground::Fitted((paint, fit)),
        (None, _) => Ground::Color,
    };
    if !graphics && matches!(ground, Ground::Color) {
        return Ok(None);
    }
    let failed = vectorcraft_render::decode_failures();
    let drawing = picture(doc, renderer, (colors, ground, covers), art, (frame, scale), (w, h));
    budget.without_inks |= drawing.is_err() && vectorcraft_render::DecodeFailures::since(failed).no_memory_for_inks();
    let (png, opacity) = drawing?;
    cancel::check().map_err(|e| e.to_string())?;
    let bytes = png.len().saturating_add(opacity.as_ref().map_or(0, |o| o.len()));
    if budget.keep(bytes, graphics && !laid) {
        return Ok(Some((png, opacity)));
    }
    if laid && graphics {
        // The picture in one color takes its place. The side laid out counted at least these pixels
        // toward the half for gradients and patterns, which bounds the pictures drawn again.
        budget.pixels -= u64::from(counted_w) * u64::from(counted_h);
        return Ok(None);
    }
    if graphics {
        let most = library_materials::MAX_IMAGE_BYTES >> 20;
        return Err(format!("the graphics' textures take more than {most} MiB: lower textureSize (now {size})"));
    }
    Ok(None)
}

/// The most lines the outlines that gradients follow have in the pictures of one export
/// ([`TextureBudget::trace`]).
const MAX_TRACED_LINES: usize = 1 << 18;

/// The lines a picture of a gradient that follows an outline counts beside those of the outline, and
/// again for each subpath: a stroke's caps and joins and the steps of its width profile take some.
const TRACED_LINES: usize = 64;

/// What the pictures of one export take so far ([`textures`]): the pixels drawn, and the bytes of
/// the PNG files kept, opacity maps included in every format. The pictures of gradients and patterns
/// without graphics, what lays them out under a side's graphics ([`Layout::pixels`]) and the files of
/// those sides take at most half of each limit, and an export whose graphics or library materials then
/// pass a limit is made again without them ([`TextureBudget::export`]).
#[derive(Debug, Default)]
pub(crate) struct TextureBudget {
    /// The pixels drawn for every picture.
    pub pixels: u64,
    /// The bytes of every PNG kept.
    pub bytes: usize,
    /// The pixels and bytes of the pictures without graphics, the pixels that lay gradients and
    /// patterns out under a side's graphics, and the bytes of the pictures of those sides.
    pub painted: (u64, usize),
    /// The lines of the outlines that the gradients drawn follow ([`MeshPaint::traced`]).
    pub lines: usize,
    /// The steps of laying gradients and patterns out under a side's graphics.
    pub steps: u64,
    /// A gradient or pattern went without a picture past the limits.
    pub plain: bool,
    /// A gradient or pattern has no place on its solid, and is one color ([`SolidMesh::averaged`]).
    pub averaged: bool,
    /// Graphics went without a picture on a part with a library surface, which shows its own maps.
    pub covered: bool,
    /// Art that Map Art maps onto an object was left out past its drawing limits
    /// ([`vectorcraft_render::effects::three_d_meshes_to_export`]).
    pub unmapped: bool,
    /// No gradient or pattern without graphics gets a picture, and none is laid out under a side's.
    pub colors_only: bool,
    /// The `textureSize` whose pixels each picture takes, when the pictures are drawn at another.
    pub counted_size: Option<u32>,
    /// A picture was refused for want of memory for the inks of a CMYK image in it, which stops the
    /// export ([`TextureBudget::export`]).
    pub without_inks: bool,
}

impl TextureBudget {
    /// An export made by `make` with a budget of its own, and that budget as the export leaves it.
    /// The limits on the pictures of gradients and patterns never keep an export from being made:
    /// when it fails after drawing some or passing a limit with one, it is made again with those
    /// solids in one color, where equal sides share a picture, unless it was canceled or there
    /// wasn't the memory for the inks of a CMYK image ([`TextureBudget::without_inks`]), which one
    /// color would leave out.
    pub fn export<T, E>(mut make: impl FnMut(&mut Self) -> Result<T, E>) -> Result<(T, Self), E> {
        let mut budget = Self::default();
        let mut made = make(&mut budget);
        if made.is_err() && (budget.painted.0 > 0 || budget.plain) && !budget.without_inks && !cancel::is_cancelled() {
            budget = Self { colors_only: true, ..Self::default() };
            made = make(&mut budget);
        }
        made.map(|made| (made, budget))
    }

    /// Take the lines of the outline of `art` drawn at `scale` pixels a point. A gradient along or
    /// across a stroke is drawn in slices, one or more for each line. False, taking none, past
    /// [`MAX_TRACED_LINES`], as soon as the count passes it.
    fn trace(&mut self, art: &Node, scale: f64) -> bool {
        let steps = match art.appearance.items.first() {
            Some(AppearanceItem::Stroke(s)) => s.profile.as_ref().map_or(0, |p| p.points.len()),
            _ => 0,
        };
        let each = steps.saturating_add(TRACED_LINES);
        let tolerance = (0.125 / scale).max(1e-4);
        let path = art.path_data().map(PathData::to_bezpath).unwrap_or_default();
        let mut lines = self.lines.saturating_add(TRACED_LINES);
        for el in path.elements() {
            lines = lines.saturating_add(if matches!(el, PathEl::MoveTo(_)) { each } else { 0 });
        }
        for seg in path.segments() {
            if lines > MAX_TRACED_LINES {
                break;
            }
            flatten(seg.path_elements(tolerance), tolerance, |el| lines = lines.saturating_add(usize::from(!matches!(el, PathEl::MoveTo(_)))));
        }
        if lines > MAX_TRACED_LINES {
            self.plain = true;
            return false;
        }
        self.lines = lines;
        true
    }

    /// Return the steps left for laying a paint out on a side ([`Layout::take`]). If the pixels or
    /// minimum steps do not fit, or the export uses only colors, record `plain` and return `None`.
    /// These pixels count only toward the share for gradients and patterns.
    fn lay_room(&mut self, pixels: u64, min_steps: u64) -> Option<u64> {
        let painted = self.painted.0.saturating_add(pixels);
        if self.colors_only || painted > MAX_TEXTURE_PIXELS / 2 || self.steps.saturating_add(min_steps) > MAX_STEPS {
            self.plain = true;
            return None;
        }
        Some(MAX_STEPS - self.steps)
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

    /// Take `bytes` for the PNG files of a picture, as [`TextureBudget::draw`] takes its pixels. A side's
    /// picture with a gradient or pattern laid out under its graphics counts as one without `graphics`.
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

/// The symbol Map Art maps onto the face of `g`, and whether the face reads it from behind. The
/// surface's number is left out (0), so surfaces of one size with the same map share a picture.
fn mapped(g: &MeshGraphics) -> Option<(SurfaceMap, bool)> {
    let map = g.map.as_ref()?.placed()?;
    Some((SurfaceMap { surface: 0, ..map.clone() }, g.face == vectorcraft_render::effects::PlanarFace::Back))
}

/// The readers [`TextureReads`] keeps: one for each of the 3D effects whose parts were drawn last.
const KEPT_READERS: usize = 3;

/// The graphics of one effect, or its Map Art's maps: the lists every face of the effect carries.
type EffectArt = (Vec<MappedGraphic>, Option<Arc<Vec<SurfaceMap>>>);

/// The symbol reads of one export's texture pictures: one reader for each effect's list of
/// graphics or maps, which every face of the effect carries ([`MeshGraphics::graphics`],
/// [`vectorcraft_render::effects::MeshMap::maps`]), so the faces of one effect read each symbol once
/// within one work limit, as the canvas reads them for the effect. An effect's parts come one after
/// another, and only the [`KEPT_READERS`] readers used last are kept, with the art they read: the
/// art read for earlier effects is dropped, so the export holds at most that many effects' art
/// however many it draws.
#[derive(Default)]
pub(crate) struct TextureReads<'a> {
    /// The readers, the one used last at the end.
    readers: Vec<(EffectArt, SymbolArt<'a>)>,
}

impl<'a> TextureReads<'a> {
    /// The reader of `g`'s list of graphics or maps, made when that list is not among the readers
    /// kept; making one drops the reader used longest ago when [`KEPT_READERS`] are kept already.
    fn reader(&mut self, doc: &'a Document, g: &MeshGraphics) -> &mut SymbolArt<'a> {
        let maps = g.map.as_ref().map(|m| &m.maps);
        let reader = match self.readers.iter().position(|((list, of), _)| *list == g.graphics && of.as_ref() == maps) {
            Some(k) => self.readers.remove(k),
            None => {
                if self.readers.len() >= KEPT_READERS {
                    self.readers.remove(0);
                }
                ((g.graphics.clone(), maps.cloned()), SymbolArt::new(Some(doc)))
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

/// The color of a part, the opacity of its face and the opacity of its object.
type FaceColors = ([f32; 4], f32, f32);

/// A picture [`textures`] drew, and what it was drawn from.
struct Drawn {
    colors: FaceColors,
    /// The gradient or pattern drawn in place of the color, the box it fits ([`MeshPaint::fit`]), and
    /// the art whose outline it follows ([`MeshPaint::traced`]).
    paint: Option<(Paint, Option<Rect>, Option<Arc<Node>>)>,
    /// The part of the art's plane the picture covers.
    frame: Rect,
    /// The center the graphics are placed about ([`MeshGraphics::center`]).
    center: craft_geom::Point,
    /// The graphics on the part's face.
    graphics: Vec<MappedGraphic>,
    /// The symbol Map Art maps onto the part's face ([`mapped`]).
    map: Option<(SurfaceMap, bool)>,
    /// The object's color adjustments of the graphics or the map ([`MeshGraphics::recolor`]).
    recolor: Option<Arc<ColorMap>>,
    /// Whether the symbol of each of `graphics`, or of `map`, was read ([`vectorcraft_render::effects::mesh_graphics_read`]).
    read: Vec<bool>,
    /// The PNG with its opacity map; `None` when nothing is drawn, or past the export's limits.
    picture: Option<Picture>,
}

/// A gradient or pattern and the box it fits ([`MeshPaint::fit`]).
type FittedPaint<'a> = (&'a Paint, Option<Rect>);

/// [`FittedPaint`] and the art whose outline a gradient follows ([`MeshPaint::traced`]).
type FacePaint<'a> = (&'a Paint, Option<Rect>, Option<&'a Arc<Node>>);

/// What a picture draws the graphics over.
enum Ground<'a> {
    /// The color of the part.
    Color,
    /// A pattern, or a gradient placed on a box.
    Fitted(FittedPaint<'a>),
    /// A gradient that follows an outline, or a paint laid out on a side unrolled.
    Traced(TracedPixels),
}

/// The pixels a picture draws past each side of its frame, so that its edge pixels are covered.
const MARGIN: u32 = 2;

/// A gradient that follows the outline of some art ([`MeshPaint::traced`]), or a paint laid out on a
/// side unrolled ([`Layout::pixels`]), in every pixel of a picture and of [`MARGIN`] more on each side,
/// premultiplied.
struct TracedPixels {
    shown: vectorcraft_render::Rendered,
    /// The same without the opacity of the gradient's stops, when some are transparent.
    opaque: Option<vectorcraft_render::Rendered>,
}

/// The pixels of a picture of `w` × `h` pixels that `art` draws over `frame` at `scale` pixels a
/// point. A pixel that the art leaves clear, or covers too faintly to have a color of its own, has
/// the color of the nearest one it covers ([`nearest_covered`]): a corner of a mesh on the outline
/// shows the paint inside it, and so does a picture beside the art ([`traced_beside`]). `None` when the
/// art draws nothing, and when its contour gradient can't be drawn and falls back to one color.
fn traced_pixels(
    doc: &Document,
    renderer: &mut vectorcraft_render::Renderer,
    art: &Arc<Node>,
    (frame, scale): (Rect, f64),
    (w, h): (u32, u32),
) -> Option<TracedPixels> {
    let (cols, rows) = (w + 2 * MARGIN, h + 2 * MARGIN);
    let (pw, ph) = (u16::try_from(cols).ok()?, u16::try_from(rows).ok()?);
    let margin = f64::from(MARGIN);
    let view = Affine::translate((margin, margin)) * Affine::scale(scale) * Affine::translate((-frame.x0, -frame.y0));
    let mut draw = |art: &Arc<Node>| {
        renderer.stats.contour_fallbacks = 0;
        let drawn = renderer.render_node(doc, art, pw, ph, view)?;
        (renderer.stats.contour_fallbacks == 0).then_some(drawn.pixels)
    };
    let shown = draw(art)?;
    let opaque = match vectorcraft_render::effects::opaque_paint(art.appearance.items.first()?.paint()) {
        (paint, Some(_)) => {
            let mut opaque = Node::clone(art);
            *opaque.appearance.items.first_mut()?.paint_mut() = paint;
            Some(draw(&Arc::new(opaque))?)
        }
        _ => None,
    };
    let coverage: Vec<u8> = opaque.as_ref().unwrap_or(&shown).as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    let Some(source) = nearest_covered(&coverage, cols as usize) else {
        return traced_beside(doc, renderer, art, (frame, scale), (w, h));
    };
    let spread = |pixels: &[u8]| {
        let pixels = pixels.as_chunks::<4>().0;
        let at = |k: u32| {
            let covered = u32::from(coverage[k as usize]);
            pixels[k as usize].map(|v| ((u32::from(v) * 255 + covered / 2) / covered).min(255) as u8)
        };
        vectorcraft_render::Rendered { width: cols, height: rows, pixels: source.iter().flat_map(|k| at(*k)).collect() }
    };
    Some(TracedPixels { shown: spread(&shown), opaque: opaque.as_deref().map(spread) })
}

/// [`traced_pixels`] of a picture that lies beside `art`, as that of a wall does which a bevel puts
/// outside the outline: each pixel has the color of the nearest one in a picture of all the art, no
/// larger than this one or than the smallest an export makes.
fn traced_beside(
    doc: &Document,
    renderer: &mut vectorcraft_render::Renderer,
    art: &Arc<Node>,
    (frame, scale): (Rect, f64),
    (w, h): (u32, u32),
) -> Option<TracedPixels> {
    let all = art.visual_bounds()?.union(frame);
    let long = all.width().max(all.height());
    if all == frame || !long.is_finite() {
        return None;
    }
    let most = w.max(h).max(128);
    let all_scale = scale.min(f64::from(most) / long);
    let fit = |side: f64| ((side * all_scale).ceil() as u32).clamp(1, most);
    let drawn = traced_pixels(doc, renderer, art, (all, all_scale), (fit(all.width()), fit(all.height())))?;
    let (cols, rows, margin) = (w + 2 * MARGIN, h + 2 * MARGIN, f64::from(MARGIN));
    let along = |k: u32, from: f64, all: f64| (from + (f64::from(k) + 0.5 - margin) / scale - all) * all_scale + margin;
    let place = |from: &vectorcraft_render::Rendered| {
        let at = |(y, x): (u32, u32)| unrolled::sample(from, craft_geom::Point::new(along(x, frame.x0, all.x0), along(y, frame.y0, all.y0)));
        let pixels = (0..rows).flat_map(|y| (0..cols).map(move |x| (y, x))).flat_map(at).collect();
        vectorcraft_render::Rendered { width: cols, height: rows, pixels }
    };
    Some(TracedPixels { shown: place(&drawn.shown), opaque: drawn.opaque.as_ref().map(place) })
}

/// For each pixel of an image `width` pixels wide, itself where `coverage` is at least `FAINTEST`
/// (or the most in the image, when that is less), else the nearest such pixel, measured in a straight
/// line. `None` when nothing is covered.
fn nearest_covered(coverage: &[u8], width: usize) -> Option<Vec<u32>> {
    /// The least coverage, of 255, from which a premultiplied pixel gives its color back closely.
    const FAINTEST: u8 = 16;
    const NONE: u32 = u32::MAX;
    let least = coverage.iter().copied().max().filter(|most| *most > 0)?.min(FAINTEST);
    let mut source: Vec<u32> = coverage.iter().zip(0..).map(|(c, k)| if *c >= least { k } else { NONE }).collect();
    // The nearest covered pixel of the column: the one above first, then the one below when it is nearer.
    let rows_to = |k: usize, from: u32| (k / width).abs_diff(from as usize / width);
    for k in width..source.len() {
        if source[k] == NONE {
            source[k] = source[k - width];
        }
    }
    for k in (0..source.len().saturating_sub(width)).rev() {
        let below = source[k + width];
        if below != NONE && (source[k] == NONE || rows_to(k, below) < rows_to(k, source[k])) {
            source[k] = below;
        }
    }
    // The nearest in the whole image is one of those that the columns have in this row. Each span is a
    // pixel, its column, its squared distance in rows, and the first column it is the nearest one for.
    let mut spans: Vec<(u32, i64, i64, i64)> = vec![];
    for (y, row) in source.chunks_exact_mut(width).enumerate() {
        spans.clear();
        for (x, from) in (0_i64..).zip(row.iter().copied()).filter(|(_, from)| *from != NONE) {
            let rows = y.abs_diff(from as usize / width) as i64;
            let (far, mut start) = (rows * rows, 0);
            while let Some((_, x0, far0, start0)) = spans.last().copied() {
                // The first column nearer to this pixel than to the one before it.
                start = ((x * x - x0 * x0 + far - far0).div_euclid(2 * (x - x0)) + 1).max(0);
                if start > start0 {
                    break;
                }
                spans.pop();
                start = 0;
            }
            if start < width as i64 {
                spans.push((from, x, far, start));
            }
        }
        let mut end = width;
        for (from, _, _, start) in spans.iter().rev() {
            row[*start as usize..end].fill(*from);
            end = *start as usize;
        }
    }
    Some(source)
}

impl TracedPixels {
    /// The picture of `w` × `h` pixels without graphics, at `opacity`.
    fn picture(&self, (w, h): (u32, u32), opacity: f32) -> Result<Picture, String> {
        let row = 4 * self.shown.width as usize;
        let (margin, side) = (4 * MARGIN as usize, 4 * w as usize);
        let rows = self.shown.pixels.chunks(row).skip(MARGIN as usize).take(h as usize);
        let shown = rows.flat_map(|row| row.iter().skip(margin).take(side));
        let pixels = shown.map(|v| (f32::from(*v) * opacity).round() as u8).collect();
        encoded(&vectorcraft_render::Rendered { width: w, height: h, pixels })
    }

    /// The gradient as an image over `back`, the picture's frame with its margins, and an image of
    /// its opacity, white, for an opacity mask. With `covers` the gradient is opaque under that mask;
    /// otherwise it has its own opacity and no mask.
    fn nodes(&self, back: Rect, covers: bool) -> Result<(Node, Option<Node>), String> {
        let image = |pixels: Vec<u8>| {
            let (cols, rows) = (self.shown.width, self.shown.height);
            let image = rendered::Rendered { rect: back, cols, rows, samples: 1, pixels, gray: false };
            rendered::image_node(NodeId(0), &image).map(Arc::unwrap_or_clone).ok_or_else(|| "a gradient could not be drawn".to_string())
        };
        match self.opaque.as_ref().filter(|_| covers) {
            Some(opaque) => {
                let white = self.shown.pixels.as_chunks::<4>().0.iter().flat_map(|p| [255, 255, 255, p[3]]).collect();
                Ok((image(opaque.to_straight())?, Some(image(white)?)))
            }
            None => Ok((image(self.shown.to_straight())?, None)),
        }
    }
}

/// `drawn` as a PNG, with a grayscale PNG of its alpha when some of it is not opaque.
fn encoded(drawn: &vectorcraft_render::Rendered) -> Result<Picture, String> {
    let alpha: Vec<u8> = drawn.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    let opacity = if alpha.iter().all(|a| *a == 255) {
        None
    } else {
        let gray = image::GrayImage::from_raw(drawn.width, drawn.height, alpha).ok_or("the texture's opacity could not be drawn")?;
        let mut png = vec![];
        gray.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| format!("PNG encoding failed: {e}"))?;
        Some(Arc::new(png))
    };
    Ok((Arc::new(drawn.to_png()?), opacity))
}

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

/// `art` drawn over `ground`, a paint or the part's `color`, as a PNG of `w` × `h` pixels whose top
/// left is `frame`'s top left, at `scale` pixels a point, with a grayscale PNG of its alpha when some
/// of it is not opaque. As on the canvas, the art and the paint are drawn at `face` (the opacity of the
/// face's fill or stroke), the color at its own opacity without `object`'s, and `object` (the
/// object's opacity) applies to the whole picture. With `covers`, `art` is Map Art's, which a
/// gradient's transparent stops cover with the face. A color with no opacity (Invisible Geometry)
/// leaves the paint out too.
fn picture(
    doc: &Document,
    renderer: &mut vectorcraft_render::Renderer,
    ((color, face, object), ground, covers): (([f32; 4], f32, f32), Ground, bool),
    art: Option<Node>,
    (frame, scale): (Rect, f64),
    (w, h): (u32, u32),
) -> Result<Picture, String> {
    let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let object = unit(object);
    // The color's opacity has the face's and the object's in it; a gradient draws its stops' own.
    let opacity = if color[3] <= 0.0 {
        0.0
    } else if !matches!(ground, Ground::Color) {
        unit(face)
    } else if object > 0.0 {
        unit(color[3] / object)
    } else {
        0.0
    };
    if let (Ground::Traced(pixels), None) = (&ground, &art) {
        return pixels.picture((w, h), opacity * object);
    }
    let reach = f64::from(MARGIN) / scale;
    let back = Rect::new(frame.x0 - reach, frame.y0 - reach, frame.x0 + f64::from(w) / scale + reach, frame.y0 + f64::from(h) / scale + reach);
    let filled = |paint: Paint, area: Rect| {
        let (paint, mask) = if covers { vectorcraft_render::effects::opaque_paint(&paint) } else { (paint, None) };
        let over = |paint| Node::path(NodeId(0), craft_geom::shapes::rectangle(area), Appearance::basic(paint, Paint::None, 0.0));
        (over(paint), mask.map(over))
    };
    let (mut ground, mask) = match ground {
        Ground::Traced(pixels) => pixels.nodes(back, covers)?,
        Ground::Fitted(paint) => {
            let (paint, area) = ground_paint(paint, back);
            filled(paint, area)
        }
        Ground::Color => filled(Paint::solid(Color::rgb(color[0], color[1], color[2])), back),
    };
    let mask = mask.map(|cover| Box::new(vectorcraft_doc::OpacityMask::new(cover, true)));
    ground.opacity = opacity;
    let art = art.map(|mut art| {
        art.opacity *= unit(face);
        Arc::new(art)
    });
    let mut group = Node::group(NodeId(0), std::iter::once(Arc::new(ground)).chain(art).collect());
    group.opacity = object;
    if mask.is_some() {
        group.extras_mut().mask = mask;
    }
    let group = Arc::new(group);
    let (pw, ph) = (u16::try_from(w).map_err(|_| "texture too large")?, u16::try_from(h).map_err(|_| "texture too large")?);
    let view = Affine::scale(scale) * Affine::translate((-frame.x0, -frame.y0));
    let failed = vectorcraft_render::decode_failures();
    let drawn = renderer.render_node(doc, &group, pw, ph, view).ok_or_else(|| "the graphics could not be drawn".to_string())?;
    crate::cmd::rasterfx::refuse_without_inks(failed).map_err(|e| e.to_string())?;
    encoded(&drawn)
}

#[cfg(test)]
mod tests;
