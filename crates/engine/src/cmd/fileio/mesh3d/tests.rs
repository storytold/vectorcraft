use craft_geom::FillRule;
use serde_json::Value;
use vectorcraft_render::effects::{MAX_REACH_STEPS, Mesh, MeshPart, SolidMesh};

use super::*;

/// A 10 × 10 square facing the viewer: two triangles, each with corners of its own.
pub(super) fn square(color: [f32; 4]) -> SolidMesh {
    let [a, b, c, d] = [[-5.0, -5.0, 0.0], [5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [-5.0, 5.0, 0.0]];
    let mesh = Mesh {
        positions: vec![a, b, c, a, c, d],
        normals: vec![[0.0, 0.0, 1.0]; 6],
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        triangles: vec![[0, 1, 2], [3, 4, 5]],
        parts: vec![MeshPart::Front; 2],
    };
    SolidMesh::plain(mesh, color)
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 0.5];

pub(super) fn text(files: &[(String, Vec<u8>)], name: &str) -> String {
    let (_, bytes) = files.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}"));
    String::from_utf8(bytes.clone()).unwrap()
}

/// [`mesh_files`] without textures.
fn plain_files(stem: &str, format: &str, parts: &[SolidMesh]) -> Result<Vec<(String, Vec<u8>)>, String> {
    mesh_files(stem, format, parts, &[])
}

#[test]
fn obj_numbers_corners_across_solids_and_names_its_materials() {
    let files = plain_files("Box", "obj", &[square(RED), square(BLUE), square(RED)]).unwrap();
    assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box.obj", "Box.mtl"]);
    let obj = text(&files, "Box.obj");
    assert!(obj.starts_with("mtllib Box.mtl\no Box\n"));
    assert_eq!(obj.lines().filter(|l| l.starts_with("v ")).count(), 18);
    assert_eq!(obj.lines().filter(|l| l.starts_with("vn ")).count(), 18);
    assert_eq!(obj.lines().filter(|l| l.starts_with("vt ")).count(), 18);
    // The third solid's last triangle uses corners 13 to 18; red solids share Material_1.
    assert_eq!(obj.lines().rfind(|l| l.starts_with("f ")), Some("f 16/16/16 17/17/17 18/18/18"));
    assert_eq!(obj.lines().filter(|l| l.starts_with("usemtl ")).collect::<Vec<_>>(), ["usemtl Material_1", "usemtl Material_2", "usemtl Material_1"]);
    let mtl = text(&files, "Box.mtl");
    assert_eq!(mtl.matches("newmtl").count(), 2);
    assert!(mtl.contains("newmtl Material_2\nKd 0 0 1\nd 0.5\n"), "{mtl}");
}

#[test]
fn gltf_holds_its_buffer_and_every_accessor_fits_it() {
    let files = plain_files("Box", "gltf", &[square(RED), square(BLUE)]).unwrap();
    let g: Value = serde_json::from_str(&text(&files, "Box.gltf")).unwrap();
    assert_eq!(g["asset"]["version"], "2.0");
    let uri = g["buffers"][0]["uri"].as_str().unwrap();
    let data = vectorcraft_format::base64_decode(uri.strip_prefix("data:application/octet-stream;base64,").unwrap()).unwrap();
    assert_eq!(g["buffers"][0]["byteLength"].as_u64(), Some(data.len() as u64));
    for v in g["bufferViews"].as_array().unwrap() {
        assert!(v["byteOffset"].as_u64().unwrap() + v["byteLength"].as_u64().unwrap() <= data.len() as u64);
        assert_eq!(v["byteOffset"].as_u64().unwrap() % 4, 0);
    }
    let prims = g["meshes"][0]["primitives"].as_array().unwrap();
    assert_eq!(prims.len(), 2);
    assert_eq!((prims[0]["material"].as_u64(), prims[1]["material"].as_u64()), (Some(0), Some(1)));
    // Positions are meters: the 10 pt square is 10/72 inch across.
    let pos = &g["accessors"][prims[0]["attributes"]["POSITION"].as_u64().unwrap() as usize];
    let width = pos["max"][0].as_f64().unwrap() - pos["min"][0].as_f64().unwrap();
    assert!((width - 10.0 * 0.0254 / 72.0).abs() < 1e-7, "{width}");
    let index = &g["accessors"][prims[0]["indices"].as_u64().unwrap() as usize];
    assert_eq!((index["componentType"].as_u64(), index["count"].as_u64()), (Some(5125), Some(6)));
    // Translucent paint blends; colors are linear.
    assert_eq!(g["materials"][1]["alphaMode"], "BLEND");
    assert!(g["materials"][0].get("alphaMode").is_none());
    assert_eq!(g["materials"][0]["doubleSided"], true);
    // Without graphics there are no textures, but every corner has its mesh's texture coordinates.
    assert!(g.get("images").is_none() && g.get("textures").is_none());
    for p in prims {
        let uv = &g["accessors"][p["attributes"]["TEXCOORD_0"].as_u64().unwrap() as usize];
        assert_eq!((uv["type"].as_str(), uv["count"].as_u64()), (Some("VEC2"), Some(6)));
    }
}

#[test]
fn usda_is_y_up_in_points_with_a_material_for_each_color() {
    let files = plain_files("My Box", "usda", &[square(RED), square([0.5, 0.5, 0.5, 1.0])]).unwrap();
    let u = text(&files, "My Box.usda");
    assert!(u.starts_with("#usda 1.0\n"));
    assert!(u.contains("defaultPrim = \"My_Box\"") && u.contains("upAxis = \"Y\"") && u.contains("def Xform \"My_Box\""), "{u}");
    assert!(u.contains(&format!("metersPerUnit = {}", 0.0254 / 72.0)));
    assert_eq!(u.matches("def Mesh").count(), 2);
    assert_eq!(u.matches("def Material").count(), 2);
    assert!(u.contains("int[] faceVertexCounts = [3, 3]"));
    assert!(u.contains("rel material:binding = </My_Box/Materials/Material_2>"));
    // sRGB 0.5 is about 0.214 linear.
    assert!(u.contains("color3f inputs:diffuseColor = (0.21404"), "{u}");
    assert_eq!(u.matches('{').count(), u.matches('}').count());
    // Each mesh carries its own texture coordinates, up from the bottom, with no picture to show.
    assert_eq!(u.matches("texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)]").count(), 2, "{u}");
    assert!(!u.contains("UsdUVTexture"));
}

#[test]
fn a_mesh_whose_lists_do_not_match_or_hold_no_number_is_refused() {
    let good = square(RED);
    let mut nan = square(RED);
    nan.mesh.uvs[2] = [f64::NAN, 0.0];
    let mut infinite = square(RED);
    infinite.mesh.normals[0] = [f64::INFINITY, 0.0, 0.0];
    let mut short = square(RED);
    short.mesh.uvs.pop();
    let mut unnamed = square(RED);
    unnamed.mesh.parts.pop();
    for bad in [nan, infinite, short, unnamed] {
        for format in FORMATS_3D {
            assert!(plain_files("Box", format, &[good.clone(), bad.clone()]).is_err(), "{format} {bad:?}");
        }
    }
    assert!(plain_files("Box", "obj", &[good]).is_ok());
}

#[test]
fn usdz_stores_the_layer_uncompressed_on_a_64_byte_boundary() {
    let files = plain_files("Box", "usdz", &[square(RED)]).unwrap();
    let (name, zip) = &files[0];
    assert_eq!(name, "Box.usdz");
    // The local header: 30 bytes, the name, then the extra field.
    let u16_at = |at: usize| u16::from_le_bytes([zip[at], zip[at + 1]]) as usize;
    assert_eq!(&zip[..4], &[0x50, 0x4b, 0x03, 0x04]);
    assert_eq!(u16_at(8), 0, "stored, not deflated");
    let start = 30 + u16_at(26) + u16_at(28);
    assert_eq!(start % 64, 0);
    let layer = plain_files("Box", "usda", &[square(RED)]).unwrap().remove(0).1;
    assert_eq!(&zip[start..start + layer.len()], layer.as_slice());
    let archive = super::super::zip::Archive::open(zip, 8).unwrap();
    assert_eq!(archive.read("Box.usda", usize::MAX).unwrap(), Some(layer));
}

#[test]
fn an_obj_names_its_mtl_file_without_spaces_or_comment_marks() {
    let files = plain_files("Box #1", "obj", &[square(RED)]).unwrap();
    assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box__1.obj", "Box__1.mtl"]);
    assert!(text(&files, "Box__1.obj").starts_with("mtllib Box__1.mtl\n"));
    assert_eq!(mesh_file_names("Box #1", "obj", &[]).unwrap(), ["Box__1.obj", "Box__1.mtl"]);
    assert_eq!(mesh_file_names("Box #1", "usda", &[]).unwrap(), ["Box #1.usda"]);
}

#[test]
fn obj_and_usda_keep_coordinates_a_32_bit_float_would_merge() {
    let mut part = square(RED);
    part.mesh.positions[0] = [20_000_000.0, 0.0, 0.0];
    part.mesh.positions[1] = [20_000_001.0, 0.0, 0.0];
    let obj = text(&plain_files("Box", "obj", std::slice::from_ref(&part)).unwrap(), "Box.obj");
    assert!(obj.contains("v 20000000 0 0\nv 20000001 0 0\n"), "{obj}");
    let usda = text(&plain_files("Box", "usda", &[part]).unwrap(), "Box.usda");
    assert!(usda.contains("(20000001, 0, 0)"));
}

#[test]
fn an_unknown_format_is_refused() {
    assert!(plain_files("Box", "fbx", &[square(RED)]).is_err());
    assert!(mesh_file_names("Box", "", &[]).is_err());
    assert_eq!(mesh_file_names("Box", "obj", &[]).unwrap(), ["Box.obj", "Box.mtl"]);
}

#[test]
fn prim_names_are_usd_identifiers() {
    assert_eq!(prim_name("Logo 2"), "Logo_2");
    assert_eq!(prim_name("3D"), "_3D");
    assert_eq!(prim_name(""), "_");
    assert_eq!(prim_name("é/x"), "__x");
}

/// A red square, then a blue one whose corners show picture `png` (u to the right, v down).
fn textured(png: &[u8]) -> (Vec<SolidMesh>, Vec<Option<Texture>>) {
    let uv = vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let texture = Texture { png: Arc::new(png.to_vec()), opacity: None, uv, size: (1, 1), map_art: false };
    // The picture's coordinates replace the mesh's own.
    let mut blue = square(BLUE);
    blue.mesh.uvs = vec![[0.25, 0.25]; 6];
    (vec![square(RED), blue], vec![None, Some(texture)])
}

/// Textures drawn apart may be one picture at a larger size when their sides are within a pixel. A picture two parts share
/// is no match for itself, and a texture of another shape matches none.
#[test]
fn only_textures_of_about_the_same_shape_may_match_at_a_larger_size() {
    let texture = |png: &Arc<Vec<u8>>, size| Some(Texture { png: png.clone(), opacity: None, uv: vec![], size, map_art: false });
    let [shared, apart, narrow] = [b"shared", b"apart ", b"narrow"].map(|png| Arc::new(png.to_vec()));
    let (first, second) = (texture(&shared, (128, 64)), texture(&shared, (128, 64)));
    assert_eq!(may_match_larger(&[first.clone(), second.clone(), None]), [false, false, false]);
    let near = texture(&apart, (128, 65));
    assert_eq!(may_match_larger(&[first.clone(), near, None, second]), [true, true, false, true]);
    assert_eq!(may_match_larger(&[first, texture(&narrow, (128, 66))]), [false, false]);
}

#[test]
fn each_format_carries_a_textured_part_with_its_coordinates_and_picture() {
    let png = b"\x89PNG picture".to_vec();
    let (parts, pictures) = textured(&png);
    // OBJ: vt runs up from the picture's bottom, the textured faces name it, and map_Kd the PNG
    // written beside it, with its name in one word.
    let files = mesh_files("My Box", "obj", &parts, &pictures).unwrap();
    assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["My_Box.obj", "My_Box.mtl", "My_Box-texture-1.png"]);
    assert_eq!(files[2].1, png);
    let obj = text(&files, "My_Box.obj");
    // The plain part's own coordinates come first, then the textured part's picture's.
    let square_vt = ["vt 0 0", "vt 1 0", "vt 1 1", "vt 0 0", "vt 1 1", "vt 0 1"];
    assert_eq!(obj.lines().filter(|l| l.starts_with("vt ")).collect::<Vec<_>>(), [square_vt, square_vt].concat());
    assert_eq!(obj.lines().rfind(|l| l.starts_with("f ")), Some("f 10/10/10 11/11/11 12/12/12"));
    assert!(obj.contains("f 1/1/1 2/2/2 3/3/3"), "the plain part keeps its mesh's texture coordinates");
    let mtl = text(&files, "My_Box.mtl");
    assert!(mtl.contains("newmtl Material_2\nKd 1 1 1\nd 1\nillum 1\nmap_Kd -clamp on My_Box-texture-1.png\n"), "{mtl}");
    assert_eq!(mtl.matches("map_Kd").count(), 1);
    // glTF: TEXCOORD_0 down from the top, and the picture embedded as a data URI.
    let g: Value = serde_json::from_str(&text(&mesh_files("Box", "gltf", &parts, &pictures).unwrap(), "Box.gltf")).unwrap();
    let prims = g["meshes"][0]["primitives"].as_array().unwrap();
    assert!(prims[0]["attributes"].get("TEXCOORD_0").is_some(), "the plain part keeps its mesh's texture coordinates");
    let uv = &g["accessors"][prims[1]["attributes"]["TEXCOORD_0"].as_u64().unwrap() as usize];
    assert_eq!((uv["type"].as_str(), uv["count"].as_u64(), uv["componentType"].as_u64()), (Some("VEC2"), Some(6), Some(5126)));
    let view = &g["bufferViews"][uv["bufferView"].as_u64().unwrap() as usize];
    let data = vectorcraft_format::base64_decode(g["buffers"][0]["uri"].as_str().unwrap().split(',').nth(1).unwrap()).unwrap();
    let at = view["byteOffset"].as_u64().unwrap() as usize;
    let first: Vec<f32> = (0..2).map(|k| f32::from_le_bytes(data[at + 4 * k..at + 4 * k + 4].try_into().unwrap())).collect();
    assert_eq!(first, [0.0, 1.0]);
    let material = &g["materials"][prims[1]["material"].as_u64().unwrap() as usize];
    assert_eq!(material["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
    assert_eq!(material["pbrMetallicRoughness"]["baseColorFactor"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
    assert_eq!(g["textures"][0]["source"], 0);
    assert_eq!(g["samplers"][0]["wrapS"], 33071);
    let image = g["images"][0]["uri"].as_str().unwrap().strip_prefix("data:image/png;base64,").unwrap();
    assert_eq!(vectorcraft_format::base64_decode(image).unwrap(), png);
    // USDA: st up from the bottom, read by a primvar reader into a UV texture of the PNG beside it.
    let files = mesh_files("Box", "usda", &parts, &pictures).unwrap();
    assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box.usda", "Box-texture-1.png"]);
    let u = text(&files, "Box.usda");
    assert_eq!(u.matches("texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)]").count(), 2, "{u}");
    assert!(u.contains("color3f inputs:diffuseColor.connect = </Box/Materials/Material_2/Texture.outputs:rgb>"), "{u}");
    assert!(u.contains("asset inputs:file = @Box-texture-1.png@") && u.contains("uniform token info:id = \"UsdUVTexture\""));
    assert!(u.contains("float2 inputs:st.connect = </Box/Materials/Material_2/Coordinates.outputs:result>"));
    assert!(u.contains("string inputs:varname = \"st\""));
    assert_eq!(u.matches('{').count(), u.matches('}').count());
    // USDZ: the layer first, then the picture, each on a 64-byte boundary.
    let zip = mesh_files("Box", "usdz", &parts, &pictures).unwrap().remove(0).1;
    let archive = super::super::zip::Archive::open(&zip, 8).unwrap();
    assert_eq!(archive.read("Box.usda", usize::MAX).unwrap().map(String::from_utf8), Some(Ok(u)));
    assert_eq!(archive.read("Box-texture-1.png", usize::MAX).unwrap(), Some(png.clone()));
    let u16_at = |at: usize| u16::from_le_bytes([zip[at], zip[at + 1]]) as usize;
    let u32_at = |at: usize| u32::from_le_bytes([zip[at], zip[at + 1], zip[at + 2], zip[at + 3]]) as usize;
    let first = 30 + u16_at(26) + u16_at(28);
    let second = first + u32_at(18);
    assert_eq!(&zip[second..second + 4], &[0x50, 0x4b, 0x03, 0x04], "the picture comes second");
    let data = second + 30 + u16_at(second + 26) + u16_at(second + 28);
    assert_eq!((first % 64, data % 64), (0, 0));
    assert_eq!(&zip[data..data + png.len()], png.as_slice());
}

#[test]
fn a_textured_face_that_is_not_opaque_takes_its_opacity_from_the_picture() {
    let (parts, mut pictures) = textured(b"picture");
    if let Some(t) = pictures[1].as_mut() {
        t.opacity = Some(Arc::new(b"gray".to_vec()));
    }
    // OBJ: the opacity map, written after its texture, is the MTL's map_d.
    let files = mesh_files("My Box", "obj", &parts, &pictures).unwrap();
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["My_Box.obj", "My_Box.mtl", "My_Box-texture-1.png", "My_Box-texture-1-opacity.png"]);
    assert_eq!(files[3].1, b"gray");
    assert_eq!(mesh_file_names("My Box", "obj", &image_maps(&pictures)).unwrap(), names);
    let mtl = text(&files, "My_Box.mtl");
    assert!(mtl.contains("d 1\nillum 1\nmap_Kd -clamp on My_Box-texture-1.png\nmap_d -clamp on My_Box-texture-1-opacity.png\n"), "{mtl}");
    let g: Value = serde_json::from_str(&text(&mesh_files("Box", "gltf", &parts, &pictures).unwrap(), "Box.gltf")).unwrap();
    let material = &g["materials"][1];
    assert_eq!((material["pbrMetallicRoughness"]["baseColorFactor"][3].as_f64(), material["alphaMode"].as_str()), (Some(1.0), Some("BLEND")));
    let usda = mesh_files("Box", "usda", &parts, &pictures).unwrap();
    assert_eq!(usda.len(), 2, "USD reads the opacity from the texture's alpha");
    let u = text(&usda, "Box.usda");
    assert!(u.contains("float inputs:opacity.connect = </Box/Materials/Material_2/Texture.outputs:a>") && u.contains("float outputs:a"), "{u}");
    // An opaque textured face reads no opacity from its picture.
    let (_, plain) = textured(b"picture");
    let opaque = vec![square(RED), square([0.0, 0.0, 1.0, 1.0])];
    let u = text(&mesh_files("Box", "usda", &opaque, &plain).unwrap(), "Box.usda");
    assert!(!u.contains("outputs:a") && u.contains("float inputs:opacity = 1"), "{u}");
    let mtl = text(&mesh_files("Box", "obj", &opaque, &plain).unwrap(), "Box.mtl");
    assert!(!mtl.contains("map_d") && mtl.contains("Kd 1 1 1\nd 1\n"), "{mtl}");
}

/// A face's picture isn't made without the memory for the inks of a CMYK image on it, where it would
/// show the bare face, and is once there is memory.
#[test]
fn a_picture_is_refused_without_the_memory_for_an_images_inks() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let mut doc = Document::new(40.0, 40.0);
    doc.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [0, 177, 163, 31].repeat(16)).unwrap()).unwrap());
    let im = vectorcraft_doc::ImageObject {
        key: "inks".into(),
        width: 4,
        height: 4,
        xf: Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let art = Node::new(NodeId(3), vectorcraft_doc::NodeKind::Image(Box::new(im)));
    let mut renderer = vectorcraft_render::Renderer::new();
    let frame = (Rect::new(0.0, 0.0, 40.0, 40.0), 1.0);
    let mut draw = || picture(&doc, &mut renderer, ((RED, 1.0, 1.0), Ground::Color, false), Some(art.clone()), frame, (40, 40));
    let e = with_image_room(1, &mut draw).unwrap_err();
    assert!(e.contains("there isn't enough memory for the inks of a CMYK image in the art"), "{e}");
    assert!(draw().is_ok());
}

#[test]
fn parts_sharing_a_picture_write_it_once() {
    let (mut parts, mut pictures) = textured(b"one");
    parts.push(square(BLUE));
    pictures.push(pictures[1].clone());
    assert_eq!(image_maps(&pictures), [false]);
    let files = mesh_files("Box", "obj", &parts, &pictures).unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(text(&files, "Box.mtl").matches("newmtl").count(), 2, "the blue parts share the textured material");
    assert_eq!(mesh_file_names("Box", "usda", &[false, true]).unwrap(), ["Box.usda", "Box-texture-1.png", "Box-texture-2.png"]);
    assert_eq!(mesh_file_names("A @b", "gltf", &[false, false]).unwrap(), ["A @b.gltf"]);
    assert_eq!(texture_name("A @b#c", 0), "A__b_c-texture-1.png");
}

/// A part in `roughness` and `metallic`.
fn shiny(color: [f32; 4], roughness: f64, metallic: f64) -> SolidMesh {
    let Some(material) = vectorcraft_three_d::Material::new(roughness, metallic) else { panic!("material") };
    SolidMesh { material, ..square(color) }
}

#[test]
fn gltf_and_usda_write_each_parts_roughness_and_metallic() {
    let parts = [square(RED), shiny(RED, 0.25, 0.75)];
    let g: Value = serde_json::from_str(&text(&plain_files("Box", "gltf", &parts).unwrap(), "Box.gltf")).unwrap();
    let pbr = |k: usize| {
        (g["materials"][k]["pbrMetallicRoughness"]["roughnessFactor"].as_f64(), g["materials"][k]["pbrMetallicRoughness"]["metallicFactor"].as_f64())
    };
    assert_eq!(g["materials"].as_array().map(Vec::len), Some(2), "one red material per surface");
    assert_eq!((pbr(0), pbr(1)), ((Some(1.0), Some(0.0)), (Some(0.25), Some(0.75))));
    let u = text(&plain_files("Box", "usda", &parts).unwrap(), "Box.usda");
    assert_eq!(u.matches("float inputs:roughness = 1\n").count(), 1, "{u}");
    assert_eq!(u.matches("float inputs:roughness = 0.25\n").count(), 1, "{u}");
    assert_eq!(u.matches("float inputs:metallic = 0.75\n").count(), 1, "the default material writes no metallic: {u}");
    // OBJ's materials carry no factors; both red parts share one material.
    let files = plain_files("Box", "obj", &parts).unwrap();
    assert_eq!(text(&files, "Box.mtl").matches("newmtl").count(), 1);
    let o = text(&files, "Box.obj");
    assert_eq!(o.lines().filter(|line| line.starts_with("usemtl ")).collect::<Vec<_>>(), ["usemtl Material_1", "usemtl Material_1"]);
}

/// The faces of one effect read their symbols within one work limit, as the canvas reads them: with
/// a front graphic and a back graphic whose symbols each take more than half of it, only the front
/// is drawn, though either symbol alone draws.
#[test]
fn the_faces_of_one_effect_share_one_symbol_work_limit() {
    let mut doc = Document::new(612.0, 792.0);
    let shape = |side: f64, paint: Paint| {
        Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let square = |paint: Paint| Arc::new(shape(10.0, paint));
    // More than half of the 262,144 objects one effect's symbol reads may visit.
    let blank = square(Paint::None);
    for name in ["A", "B"] {
        let mut art = vec![blank.clone(); (1 << 17) + 1000];
        art.push(square(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
        doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(Node::group(NodeId(2), art)), dynamic: false });
    }
    let drawn = |graphics: Value| {
        let mut n = shape(100.0, Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
        let params = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "graphics": graphics});
        n.appearance.effects.push(vectorcraft_render::effects::new_effect("threeD.extrude", &params).unwrap());
        let parts = vectorcraft_render::effects::three_d_meshes_in(Some(&doc), &n).unwrap();
        let faces: Vec<_> = parts.iter().filter_map(|p| p.graphics.as_ref().map(|g| g.face)).collect();
        let pictures = textures(&doc, &parts, 64, &mut TextureBudget::default(), &mut TextureReads::default()).unwrap();
        let drawn: Vec<_> = parts.iter().zip(&pictures).filter_map(|(p, t)| t.as_ref().and(p.graphics.as_ref()).map(|g| g.face)).collect();
        (faces, drawn)
    };
    let (front, back) = (vectorcraft_render::effects::PlanarFace::Front, vectorcraft_render::effects::PlanarFace::Back);
    assert_eq!(drawn(json!([{"symbol": "B"}])), (vec![front], vec![front]), "B alone draws");
    assert_eq!(drawn(json!([{"symbol": "A"}, {"symbol": "B", "face": "back"}])), (vec![front, back], vec![front]));
}

/// A graphic shows on a face where its filled area overlaps the face, not where its bounds do.
#[test]
fn a_graphic_reaches_a_face_with_its_filled_area() {
    let face = [(0.0, 0.0), (100.0, 0.0), (100.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
    let shows = |d: &str, rule: FillRule| reaches(&area(d, rule), &face, &[[0, 1, 2], [0, 2, 3]], &mut 0);
    let (nonzero, even_odd) = (FillRule::NonZero, FillRule::EvenOdd);
    assert!(shows("M90 30L110 30L110 50Z", nonzero), "a corner of the area is on the face");
    assert!(!shows("M110 32L110 50L92 50Z", nonzero), "only the bounds overlap the face");
    assert!(!shows("M100 0L120 0L120 60L0 60L0 40L100 40Z", nonzero), "along the edges only");
    // Around the whole face: filled over it, or with the face in a hole.
    let around = "M-50 -50L150 -50L150 90L-50 90Z M-20 -20L120 -20L120 60L-20 60Z";
    assert!(shows(around, nonzero) && !shows(around, even_odd));
    // The line from the end of an open path back to its start is the area's only edge on the face.
    assert!(shows("M50 -10L150 -10L150 90", nonzero));
    // A band of the area thinner than 1/1,000,000 of the face still overlaps it.
    assert!(shows("M99.99995 10L110 10L110 20L99.99995 20Z", nonzero), "just inside the right edge");
    assert!(shows("M10 39.99998L20 39.99998L20 50L10 50Z", nonzero), "just inside the bottom edge");
    // The area is the lower triangle, so all of its edges run along edges of the face's triangles.
    assert!(shows("M0 0L100 40L0 40Z", nonzero));
    assert!(shows("M60 20C60 -10 90 -10 90 20C90 50 60 50 60 20Z", nonzero), "a curved area");
}

/// Contours that lie on each other can leave no filled area between them, and then their edges on a
/// face are no overlap.
#[test]
fn contours_that_cancel_each_other_do_not_reach_a_face() {
    let face = [(0.0, 0.0), (100.0, 0.0), (100.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
    let shows = |d: &str, rule: FillRule| reaches(&area(d, rule), &face, &[[0, 1, 2], [0, 2, 3]], &mut 0);
    let (nonzero, even_odd) = (FillRule::NonZero, FillRule::EvenOdd);
    let (once, back) = ("M10 10L60 10L60 30L10 30Z", "M10 10L10 30L60 30L60 10Z");
    let twice = format!("{once} {once}");
    assert!(!shows(&twice, even_odd), "the same contour twice");
    assert!(shows(&twice, nonzero), "the same contour twice, filled wherever it goes around");
    let undone = format!("{once} {back}");
    assert!(!shows(&undone, nonzero) && !shows(&undone, even_odd), "a contour and its reverse");
    assert!(shows(&format!("{twice} {once}"), even_odd), "the same contour three times");
    // Turned, the corners' coordinates are rounded.
    for degrees in 0..180 {
        let (sin, cos) = f64::from(degrees).to_radians().sin_cos();
        let corner = |x: f64, y: f64| format!("{} {}", 50.0 + x * cos - y * sin, 20.0 + x * sin + y * cos);
        let [a, b, c, d] = [corner(-8.0, -5.0), corner(8.0, -5.0), corner(8.0, 5.0), corner(-8.0, 5.0)];
        let turned = format!("M{a}L{b}L{c}L{d}Z M{a}L{d}L{c}L{b}Z");
        assert!(!shows(&turned, nonzero), "a contour and its reverse, turned {degrees} degrees");
    }
    // The same square with more corners has the same edges in shorter pieces.
    assert!(!shows(&format!("{once} M10 10L25 10L60 10L60 22L60 30L10 30Z"), even_odd), "split edges");
    let parts = "M20 10L60 10L60 30L20 30Z M10 10L20 10L20 30L10 30Z";
    assert!(!shows(&format!("{once} {parts}"), even_odd), "two parts that add up to the first");
    let other = "M40 5L80 5L80 20L40 20Z";
    assert!(!shows(&format!("{twice} {other} {other}"), even_odd), "two canceled squares that cross");
    // Two bars that cross and the outline of both leave the 10 x 10 square where the bars cross. It
    // lies beside parts of the bars' edges, away from the middle of every edge.
    let bars = "M10 10L90 10L90 20L10 20Z M70 2L80 2L80 98L70 98Z";
    let outline = "M70 2L80 2L80 10L90 10L90 20L80 20L80 98L70 98L70 20L10 20L10 10L70 10Z";
    let corners = [(0.0, 0.0), (200.0, 0.0), (0.0, 200.0)].map(|(x, y)| Point::new(x, y));
    let crossing = area(&format!("{bars} {outline}"), even_odd);
    assert!(reaches(&crossing, &corners, &[[0, 1, 2]], &mut 0), "the square where the bars cross");
}

/// A group of one path `d`, filled by `rule`.
fn area(d: &str, rule: FillRule) -> Node {
    let path = PathData::from_bezpath(&craft_geom::BezPath::from_svg(d).unwrap());
    let mut node = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    if let NodeKind::Path { rule: own, .. } = &mut node.kind {
        *own = rule;
    }
    Node::group(NodeId(0), vec![Arc::new(node)])
}

/// A graphic in a hole of a face does not show on it, and one that crosses the hole's edge or
/// covers the hole does.
#[test]
fn a_graphic_in_a_hole_of_a_face_does_not_reach_it() {
    // A 100 × 100 square around a 20 × 20 hole: the outer corners, then the hole's.
    let square = |lo: f64, hi: f64| [(lo, lo), (hi, lo), (hi, hi), (lo, hi)].map(|(x, y)| Point::new(x, y));
    let corners = [square(0.0, 100.0), square(40.0, 60.0)].concat();
    let triangles: Vec<[u32; 3]> = (0..4).flat_map(|k| [[k, (k + 1) % 4, k + 4], [(k + 1) % 4, (k + 1) % 4 + 4, k + 4]]).collect();
    let shows = |d: &str| reaches(&area(d, FillRule::NonZero), &corners, &triangles, &mut 0);
    assert!(!shows("M45 45L55 45L55 55L45 55Z"), "inside the hole");
    assert!(!shows("M40 40L60 40L60 60L40 60Z"), "as large as the hole");
    assert!(shows("M45 45L61 45L61 55L45 55Z"), "across the hole's edge");
    assert!(shows("M-10 -10L110 -10L110 110L-10 110Z"), "over the whole face");
    // Past the limit of steps the bounds decide.
    let past = |d: &str| reaches(&area(d, FillRule::NonZero), &corners, &triangles, &mut { MAX_REACH_STEPS });
    assert!(past("M45 45L55 45L55 55L45 55Z") && !past("M145 45L155 45L155 55L145 55Z"));
}

/// The points of a freeform gradient spread by the size of the box it fits, also where the picture
/// covers only a part of that box, and past the picture's own size.
#[test]
fn a_freeform_gradients_points_spread_by_the_box_it_fits() {
    use vectorcraft_doc::color::{Freeform, FreeformPoint, Gradient, GradientPaint};
    let doc = Document::new(612.0, 792.0);
    let part = |spread: f32, fit: f64| {
        let point = |x: f64, color: Color, spread: f32| FreeformPoint { spread, ..FreeformPoint::new(craft_geom::Point::new(x, 50.0), color) };
        let points = vec![point(0.0, Color::rgb(1.0, 0.0, 0.0), spread), point(60.0, Color::rgb(0.0, 0.0, 1.0), 0.0)];
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
        g.set_freeform(Freeform { points, ..Freeform::default() });
        let fit = Rect::new(0.0, 0.0, fit, fit);
        g.pin(fit);
        // The corners of the 100 × 100 square at the top left of the box.
        let art = [(0.0, 100.0), (100.0, 100.0), (100.0, 0.0), (0.0, 100.0), (100.0, 0.0), (0.0, 0.0)].map(|(x, y)| craft_geom::Point::new(x, y));
        let paint = Paint::Gradient(Box::new(g));
        let paint = MeshPaint { paint, fit: Some(fit), traced: None, area: None, art: art.to_vec(), opacity: 1.0, object: 1.0 };
        SolidMesh { paint: Some(paint), ..square(RED) }
    };
    let made = |parts: &[SolidMesh]| textures(&doc, parts, 100, &mut TextureBudget::default(), &mut TextureReads::default()).unwrap();
    // The color of the picture at `x` of 100, halfway down.
    let at = |t: &Option<Texture>, x: u32| image::load_from_memory(&t.as_ref().unwrap().png).unwrap().to_rgba8().get_pixel(x, 50).0;
    let red = |p: [u8; 4]| p[0] > 200 && p[2] < 50;
    // The red point's disc: 25 pt of the 100 pt box, 50 pt and all 100 pt of the 200 pt one. At 42 pt
    // the blue point is the nearer source outside the first, and at 66 pt outside the second.
    let pictures = made(&[part(0.5, 100.0), part(0.5, 200.0), part(1.0, 200.0)]);
    assert_eq!(pictures.len(), 3);
    let colors: Vec<_> = pictures.iter().map(|t| (at(t, 10), at(t, 42), at(t, 66))).collect();
    assert!(red(colors[0].0) && red(colors[1].0) && red(colors[2].0), "{colors:?}");
    assert!(!red(colors[0].1) && red(colors[1].1) && red(colors[2].1), "{colors:?}");
    assert!(!red(colors[0].2) && !red(colors[1].2) && red(colors[2].2), "{colors:?}");
}

/// A freeform gradient with a red point at `red` and a blue point at `blue`, each with its spread.
fn red_and_blue(red: (Point, f32), blue: (Point, f32)) -> Paint {
    use vectorcraft_doc::color::{Freeform, FreeformPoint, Gradient, GradientPaint};
    let point = |(at, spread): (Point, f32), color: Color| FreeformPoint { spread, ..FreeformPoint::new(at, color) };
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    let points = vec![point(red, Color::rgb(1.0, 0.0, 0.0)), point(blue, Color::rgb(0.0, 0.0, 1.0))];
    g.set_freeform(Freeform { points, ..Freeform::default() });
    Paint::Gradient(Box::new(g))
}

/// The meshes of `art` under Extrude & Bevel seen straight on.
fn extruded(art: &Node) -> Vec<SolidMesh> {
    let front = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    let mut solid = art.clone();
    solid.appearance.effects.push(vectorcraft_render::effects::new_effect("threeD.extrude", &front).unwrap());
    vectorcraft_render::effects::three_d_meshes(&solid).unwrap()
}

/// The picture of 256 pixels that the one solid of `art` ([`extruded`]) is exported with, and `art`
/// as the canvas draws it without the effect, pixel for pixel under the picture.
fn exported_and_drawn(art: &Node) -> (image::RgbaImage, vectorcraft_render::Rendered) {
    let doc = Document::new(612.0, 792.0);
    let parts = extruded(art);
    assert_eq!(parts.len(), 1);
    let frame = parts[0].paint.as_ref().unwrap_or_else(|| panic!("one color")).art_bounds().unwrap();
    let mut budget = TextureBudget::default();
    let made = textures(&doc, &parts, 256, &mut budget, &mut TextureReads::default()).unwrap();
    let picture = image::load_from_memory(&made[0].as_ref().unwrap().png).unwrap().to_rgba8();
    let (w, h) = picture.dimensions();
    // One picture, drawn once.
    assert_eq!((budget.pixels, budget.averaged), (u64::from(w) * u64::from(h), false));
    let view = Affine::scale(256.0 / frame.width().max(frame.height())) * Affine::translate((-frame.x0, -frame.y0));
    let size = |v: u32| u16::try_from(v).unwrap();
    let drawn = vectorcraft_render::Renderer::new().render_node(&doc, &Arc::new(art.clone()), size(w), size(h), view).unwrap();
    (picture, drawn)
}

/// How far apart two colors are on the channel that differs most.
fn apart(a: [u8; 4], b: [u8; 4]) -> u8 {
    a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap()
}

/// A freeform gradient on a square that a clipping path cuts is exported as the canvas draws the cut
/// square: its points spread by the size of the whole square. A solid color takes no picture.
#[test]
fn a_freeform_gradient_on_clipped_art_is_exported_as_the_canvas_draws_it() {
    let cut = |fill: Paint| {
        let square = |id: u64, side: f64| {
            let area = Rect::new(100.0, 100.0, 100.0 + side, 100.0 + side);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(area), Appearance::default())
        };
        let mut clip = square(2, 50.0);
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let mut art = square(3, 100.0);
        art.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
    };
    // The red point's disc: 25 pt by the 100 pt square, and 12.5 pt by the 50 pt that the clip keeps.
    let paint = red_and_blue((Point::new(115.0, 125.0), 0.5), (Point::new(145.0, 125.0), 0.04));
    let (picture, drawn) = exported_and_drawn(&cut(paint));
    assert_eq!(picture.dimensions(), (256, 256));
    let at = |x: f64, y: f64| {
        let (x, y) = (((x - 100.0) * 5.12) as u32, ((y - 100.0) * 5.12) as u32);
        (picture.get_pixel(x, y).0, drawn.pixel(x, y))
    };
    for (what, x, y) in [("red point", 115.0, 125.0), ("in its disc", 134.0, 125.0), ("blue point", 145.0, 125.0), ("corner", 147.0, 147.0)] {
        let (made, canvas) = at(x, y);
        assert!(canvas[3] == 255 && apart(made, canvas) <= 8, "{what}: {made:?}, not {canvas:?}");
    }
    let [(red, _), (disc, _), (blue, _)] = [at(115.0, 125.0), at(134.0, 125.0), at(145.0, 125.0)];
    assert!(red[0] > 200 && red[2] < 50 && disc[0] > 200 && disc[2] < 50 && blue[0] < 50 && blue[2] > 200, "{red:?} {disc:?} {blue:?}");
    let mut budget = TextureBudget::default();
    let solid = extruded(&cut(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let made = textures(&Document::new(612.0, 792.0), &solid, 256, &mut budget, &mut TextureReads::default()).unwrap();
    assert_eq!((made.len(), made.iter().flatten().count(), budget.pixels), (1, 0, 0));
}

/// A freeform gradient on type is exported as the canvas draws the type: by its layout for the fill
/// of the object, by the layout before the type is turned for the fill of its characters, and by the
/// outlines that a Transform effect or the perspective of type in a group with the 3D effect leaves.
#[test]
fn a_freeform_gradient_on_type_is_exported_as_the_canvas_draws_it() {
    let origin = Point::new(200.0, 200.0);
    // On the crossbar of the first letter and the right stem of the second: 20 pt and 84 pt along the
    // line, 25 pt above it.
    let paint = |xf: Affine| red_and_blue((xf * Point::new(20.0, -25.0), 0.8), (xf * Point::new(84.0, -25.0), 0.0));
    let place = Affine::translate(origin.to_vec2());
    let word = |fill: Paint| {
        let style = vectorcraft_doc::CharStyle { size: 72.0, fill, ..Default::default() };
        vectorcraft_doc::TextObject::point(origin, "HHH", style)
    };
    let mut object = Node::new(NodeId(1), NodeKind::Text(Box::new(word(Paint::None))));
    object.appearance = Appearance::basic(paint(place), Paint::None, 0.0).into();
    let mut turned = word(paint(Affine::IDENTITY));
    turned.xf = place * Affine::rotate(std::f64::consts::FRAC_PI_4);
    let characters = Node::new(NodeId(1), NodeKind::Text(Box::new(turned)));
    let mut moved = object.clone();
    moved.appearance.effects.push(vectorcraft_render::effects::new_effect("distort.transform", &json!({"rotate": 30.0})).unwrap());
    let mut receding = object.clone();
    receding.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment {
        projection: Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]),
        ..Default::default()
    }));
    let receding = Node::group(NodeId(2), vec![Arc::new(receding)]);
    let cases = [("object", object), ("turned characters", characters), ("turned by an effect", moved), ("in perspective in a group", receding)];
    for (what, art) in cases {
        let (picture, drawn) = exported_and_drawn(&art);
        // The pixels that the type covers wholly.
        let covered: Vec<([u8; 4], [u8; 4])> =
            picture.enumerate_pixels().map(|(x, y, p)| (p.0, drawn.pixel(x, y))).filter(|(_, canvas)| canvas[3] == 255).collect();
        assert!(covered.len() > 1000, "{what}: {}", covered.len());
        let most = covered.iter().map(|(made, canvas)| apart(*made, *canvas)).max();
        assert!(most.is_some_and(|most| most <= 16), "{what}: {most:?}");
        let shows = |channel: usize| covered.iter().filter(|(made, _)| made[channel] > 200).count();
        assert!(shows(0) > 100 && shows(2) > 0, "{what}: {} red, {} blue", shows(0), shows(2));
    }
}

/// The square from (100, 100) to (200, 200) with a gradient from red to blue: along or across its
/// stroke of 20 pt, or without a mode a contour gradient over 40 pt inward from its outline.
fn ramped_square(mode: Option<vectorcraft_doc::StrokeGradientMode>) -> Node {
    use vectorcraft_doc::color::{ContourGradient, Gradient, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let kind = if mode.is_some() { GradientKind::Linear } else { GradientKind::Contour };
    let mut g = GradientPaint::new(Gradient::new(kind, stops));
    g.contour = mode.is_none().then(|| ContourGradient { distance: 40.0, ..Default::default() });
    let paint = Paint::Gradient(Box::new(g));
    let (fill, stroke) = if mode.is_some() { (Paint::None, paint) } else { (paint, Paint::None) };
    let mut look = Appearance::basic(fill, stroke, 20.0);
    for item in &mut look.items {
        if let (AppearanceItem::Stroke(s), Some(mode)) = (item, mode) {
            s.gradient_mode = mode;
        }
    }
    Node::path(NodeId(3), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), look)
}

/// A contour gradient and gradients along and across a stroke are exported as the canvas draws them,
/// on whole art and on art that a clipping path cuts, where they follow the outline of the whole art.
#[test]
fn a_gradient_that_follows_an_outline_is_exported_as_the_canvas_draws_it() {
    use vectorcraft_doc::StrokeGradientMode;
    let cut = |art: Node| {
        let mut clip = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(80.0, 80.0, 150.0, 150.0)), Appearance::default());
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
    };
    for mode in [None, Some(StrokeGradientMode::Along), Some(StrokeGradientMode::Across)] {
        for (what, art) in [("whole", ramped_square(mode)), ("cut", cut(ramped_square(mode)))] {
            let (picture, drawn) = exported_and_drawn(&art);
            assert_eq!(picture.dimensions(), (256, 256), "{mode:?} {what}");
            assert_eq!(picture.pixels().filter(|p| p.0[3] != 255).count(), 0, "{mode:?} {what}: pixels that are not opaque");
            // The pixels that the art covers wholly.
            let covered: Vec<([u8; 4], [u8; 4])> =
                picture.enumerate_pixels().map(|(x, y, p)| (p.0, drawn.pixel(x, y))).filter(|(_, canvas)| canvas[3] == 255).collect();
            assert!(covered.len() > 10_000, "{mode:?} {what}: {}", covered.len());
            let most = covered.iter().map(|(made, canvas)| apart(*made, *canvas)).max();
            assert!(most.is_some_and(|most| most <= 8), "{mode:?} {what}: {most:?}");
            let shows = |channel: usize| covered.iter().filter(|(made, _)| made[channel] > 200).count();
            assert!(shows(0) > 100 && shows(2) > 100, "{mode:?} {what}: {} red, {} blue", shows(0), shows(2));
        }
    }
}

/// The outlines that gradients follow count toward a limit before anything is drawn. Past it the
/// solid is written in its one color, and the budget tells that a picture was left out.
#[test]
fn an_outline_past_the_line_limit_takes_no_picture() {
    let doc = Document::new(612.0, 792.0);
    let parts = extruded(&ramped_square(Some(vectorcraft_doc::StrokeGradientMode::Along)));
    let made = |lines: usize| {
        let mut budget = TextureBudget { lines, ..Default::default() };
        let made = textures(&doc, &parts, 256, &mut budget, &mut TextureReads::default()).unwrap();
        (made.iter().flatten().count(), budget)
    };
    let (pictures, budget) = made(0);
    assert_eq!((pictures, budget.plain, budget.pixels), (1, false, 256 * 256));
    // The four sides, and what each outline counts beside them.
    assert!((4..=4 + 2 * TRACED_LINES).contains(&budget.lines), "{}", budget.lines);
    let (pictures, budget) = made(MAX_TRACED_LINES);
    assert_eq!((pictures, budget.plain, budget.averaged), (0, true, false));
    assert_eq!((budget.pixels, budget.lines), (0, MAX_TRACED_LINES));
}

/// A clear or faint pixel takes the nearest pixel that is covered more. A thin part of the art keeps
/// its own pixels beside a thick one, and an image that is faint all over keeps its strongest pixels.
#[test]
fn a_pixel_beside_the_art_takes_the_nearest_covered_one() {
    let thin_and_thick = [0, 60, 0, 0, 10, 0, 0, 0, 255];
    assert_eq!(nearest_covered(&thin_and_thick, 3), Some(vec![1, 1, 1, 1, 1, 8, 8, 8, 8]));
    assert_eq!(nearest_covered(&[0, 9, 0, 0], 2), Some(vec![1; 4]));
    assert_eq!(nearest_covered(&[0; 4], 2), None);
}

/// The nearest covered pixel is the one at the shortest straight line, also where another one is
/// fewer steps along the rows and columns away.
#[test]
fn the_nearest_covered_pixel_is_measured_in_a_straight_line() {
    let covered = |width: usize, height: usize, at: &[(usize, usize)]| {
        let mut coverage = vec![0; width * height];
        for (x, y) in at {
            coverage[y * width + x] = 255;
        }
        coverage
    };
    // From the corner, (2, 2) is 2.8 pixels away in 4 steps, and (0, 3) is 3 pixels away in 3 steps.
    let source = nearest_covered(&covered(5, 5, &[(2, 2), (0, 3)]), 5).unwrap();
    assert_eq!((source[0], source[5], source[10]), (12, 15, 15));

    let (width, height) = (23, 17);
    let scattered = [(3, 2), (4, 9), (9, 5), (10, 16), (15, 0), (16, 11), (21, 7), (21, 8)];
    for at in [&scattered[..], &scattered[..1], &scattered[7..]] {
        let source = nearest_covered(&covered(width, height, at), width).unwrap();
        for (k, from) in source.iter().enumerate() {
            let far = |(x, y): (usize, usize)| (k % width).abs_diff(x).pow(2) + (k / width).abs_diff(y).pow(2);
            let from = (*from as usize % width, *from as usize / width);
            assert!(at.contains(&from), "pixel {k} takes {from:?}, which is not covered");
            assert_eq!(Some(far(from)), at.iter().map(|p| far(*p)).min(), "pixel {k} takes {from:?}");
        }
    }
}

/// An export keeps the symbol readers of the last effects only, however many lists of graphics
/// their parts carry, and a list read again keeps its reader.
#[test]
fn texture_reads_keep_the_readers_used_last() {
    let doc = Document::new(612.0, 792.0);
    let list = |x: f64| MeshGraphics {
        face: vectorcraft_render::effects::PlanarFace::Front,
        graphics: vec![MappedGraphic {
            symbol: "Mark".into(),
            face: vectorcraft_render::effects::PlanarFace::Front,
            x,
            y: 0.0,
            scale: 100.0,
            rotation: 0.0,
        }],
        map: None,
        center: craft_geom::Point::ZERO,
        unrolled: false,
        art: vec![],
        opacity: 1.0,
        object: 1.0,
        recolor: None,
    };
    let mut reads = TextureReads::default();
    let kept = |reads: &TextureReads<'_>| reads.readers.iter().map(|((l, _), _)| l.first().map_or(-1.0, |g| g.x)).collect::<Vec<_>>();
    for x in [1.0, 2.0, 3.0, 1.0] {
        reads.reader(&doc, &list(x));
    }
    assert_eq!(kept(&reads), [2.0, 3.0, 1.0], "a list read again is used last");
    for x in 4..1000 {
        reads.reader(&doc, &list(f64::from(x)));
    }
    assert_eq!(kept(&reads), [997.0, 998.0, 999.0], "only the readers used last are kept");
}

/// Parts in the default material write what they wrote before materials existed.
#[test]
fn the_default_material_writes_the_earlier_factors() {
    let g = text(&plain_files("Box", "gltf", &[square(RED)]).unwrap(), "Box.gltf");
    assert!(g.contains("\"metallicFactor\": 0.0,") && g.contains("\"roughnessFactor\": 1.0\n"), "{g}");
    let u = text(&plain_files("Box", "usda", &[square(RED)]).unwrap(), "Box.usda");
    assert!(u.contains("                float inputs:roughness = 1\n") && !u.contains("inputs:metallic"), "{u}");
}
