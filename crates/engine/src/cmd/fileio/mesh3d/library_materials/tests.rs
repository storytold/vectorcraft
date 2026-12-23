use image::{Rgba, RgbaImage};
use vectorcraft_doc::{ImageBlob, MaterialAlpha, MaterialMap, MaterialWrap};

use super::super::tests::{square, text};
use super::*;

const WHITE: [f32; 4] = [1.0; 4];

/// A document with a picture for each of `maps`, two pixels side by side, and `surface` with those maps.
fn textured(mut surface: SurfaceMaterial, maps: &[(Role, [[u8; 4]; 2])]) -> (Document, Arc<SurfaceMaterial>) {
    let mut doc = Document::new(100.0, 100.0);
    for (role, pixels) in maps {
        let key = format!("{role:?}");
        let image = RgbaImage::from_fn(2, 1, |x, _| Rgba(pixels[x as usize]));
        doc.images.insert(key.clone(), ImageBlob::new("image/png", pictures::encode(image).unwrap()));
        surface.maps.insert(*role, MaterialMap { key, linear: false });
    }
    (doc, Arc::new(surface))
}

fn covered(color: [f32; 4], surface: &Arc<SurfaceMaterial>) -> SolidMesh {
    SolidMesh { surface: Some(surface.clone()), ..square(color) }
}

fn export(doc: &Document, format: &str, parts: &[SolidMesh]) -> Result<(MeshFiles, Vec<String>), String> {
    LibrarySurfaces::new(doc, format, parts, &[])?.expect("a library surface").files("Box", format, parts)
}

fn names(files: &MeshFiles) -> Vec<&str> {
    files.iter().map(|(name, _)| name.as_str()).collect()
}

/// The pixels of the file `name`, left to right along its first row.
fn row(files: &MeshFiles, name: &str) -> Vec<[u8; 4]> {
    let (_, png) = files.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}"));
    let image = image::load_from_memory(png).unwrap().to_rgba8();
    (0..image.width()).map(|x| image.get_pixel(x, 0).0).collect()
}

fn gray(v: u8) -> [[u8; 4]; 2] {
    [[v, v, v, 255]; 2]
}

#[test]
fn usd_reads_each_map_with_its_factors() {
    let surface = SurfaceMaterial {
        base_color: Some([0.5, 0.25, 1.0, 0.5]),
        roughness: 0.5,
        metallic: 0.25,
        normal_scale: 2.0,
        occlusion_strength: 0.75,
        emissive: [2.0, 1.0, 0.5],
        wrap: [MaterialWrap::Mirror, MaterialWrap::Clamp],
        repeat: [2.0, 1.0],
        ..Default::default()
    };
    let (doc, surface) = textured(
        surface,
        &[
            (Role::BaseColor, [[255, 0, 0, 128], [0, 0, 255, 255]]),
            (Role::Roughness, gray(128)),
            (Role::Metallic, gray(64)),
            (Role::Emissive, gray(255)),
            (Role::Normal, [[192, 128, 220, 255]; 2]),
            (Role::AmbientOcclusion, gray(100)),
        ],
    );
    let parts = [covered(WHITE, &surface)];
    let (files, warnings) = export(&doc, "usda", &parts).unwrap();
    let pngs = ["Box-texture-1.png", "Box-texture-2.png", "Box-texture-3.png", "Box-texture-4.png", "Box-texture-5.png"];
    assert_eq!(names(&files), [&["Box.usda"][..], &pngs[..]].concat());
    assert!(warnings.is_empty(), "{warnings:?}");
    let u = text(&files, "Box.usda");
    for line in [
        "color3f inputs:diffuseColor.connect = </Box/Materials/Material_1/BaseColor.outputs:rgb>",
        "float inputs:opacity.connect = </Box/Materials/Material_1/BaseColor.outputs:a>",
        "token inputs:opacityMode = \"presence\"",
        "float inputs:roughness.connect = </Box/Materials/Material_1/MetallicRoughness.outputs:g>",
        "float inputs:metallic.connect = </Box/Materials/Material_1/MetallicRoughness.outputs:b>",
        "color3f inputs:emissiveColor.connect = </Box/Materials/Material_1/Emissive.outputs:rgb>",
        "normal3f inputs:normal.connect = </Box/Materials/Material_1/Normal.outputs:rgb>",
        "float inputs:occlusion.connect = </Box/Materials/Material_1/Occlusion.outputs:r>",
        // The base color, roughness and metallic, emission, normal and occlusion factors.
        "float4 inputs:scale = (0.5, 0.25, 1, 0.5)",
        "float4 inputs:scale = (1, 0.5, 0.25, 1)",
        "float4 inputs:scale = (2, 1, 0.5, 1)",
        "float4 inputs:scale = (2, 2, 2, 1)",
        "float4 inputs:bias = (-1, -1, -1, 0)",
        "float4 inputs:scale = (0.75, 0.75, 0.75, 1)",
        "float4 inputs:bias = (0.25, 0.25, 0.25, 0)",
        // Twice across, up from the picture's bottom.
        "texCoord2f[] primvars:st = [(0, 0), (2, 0), (2, 1), (0, 0), (2, 1), (0, 1)] (",
    ] {
        assert_eq!(u.lines().filter(|l| l.trim() == line).count(), 1, "{line}\n{u}");
    }
    for png in pngs {
        assert_eq!(u.matches(&format!("asset inputs:file = @{png}@")).count(), 1, "{png}");
    }
    assert_eq!((u.matches("wrapS = \"mirror\"").count(), u.matches("wrapT = \"clamp\"").count()), (5, 5));
    assert_eq!((u.matches("\"sRGB\"").count(), u.matches("\"raw\"").count()), (2, 3));
    assert_eq!(u.matches('{').count(), u.matches('}').count());
    // The normal map's strength doubles the slope of each normal, x over z.
    let slope = |p: [u8; 4]| (f32::from(p[0]) / 127.5 - 1.0) / (f32::from(p[2]) / 127.5 - 1.0);
    let normal = row(&files, "Box-texture-4.png")[0];
    assert!((slope(normal) - 2.0 * slope([192, 128, 220, 255])).abs() < 0.03, "{normal:?}");

    // USDZ holds the same layer and pictures.
    let (packed, _) = export(&doc, "usdz", &parts).unwrap();
    assert_eq!(names(&packed), ["Box.usdz"]);
    let archive = super::super::super::zip::Archive::open(&packed[0].1, 16).unwrap();
    for (name, bytes) in &files {
        assert_eq!(archive.read(name, usize::MAX).unwrap().as_ref(), Some(bytes), "{name}");
    }
}

#[test]
fn mtl_draws_its_factors_into_the_maps() {
    let surface = SurfaceMaterial {
        base_color: Some([0.25, 1.0, 0.0, 1.0]),
        roughness: 0.5,
        metallic: 0.25,
        emissive: [4.0, 2.0, 0.0],
        alpha: MaterialAlpha::Mask,
        alpha_cutoff: 0.5,
        ..Default::default()
    };
    let (doc, surface) = textured(
        surface,
        &[(Role::BaseColor, [[255, 255, 255, 200], [255, 255, 255, 50]]), (Role::Roughness, gray(200)), (Role::AmbientOcclusion, gray(100))],
    );
    let faded = [covered([1.0, 1.0, 1.0, 0.5], &surface)];
    let (files, warnings) = export(&doc, "obj", &faded).unwrap();
    assert_eq!(names(&files), ["Box.obj", "Box.mtl", "Box-texture-1.png", "Box-texture-2.png", "Box-texture-3.png"]);
    let lines = text(&files, "Box.mtl");
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines[..6], ["newmtl Material_1", "Kd 1 1 1", "d 0.5", "illum 1", "Pr 1", "Pm 0.25"]);
    // Each channel reads back from its display value as the linear light it was.
    let light: Vec<f32> = lines[6].strip_prefix("Ke ").unwrap().split(' ').map(|v| craft_texture::srgb_to_linear(v.parse().unwrap())).collect();
    assert_eq!(light.len(), 3);
    for (back, linear) in light.iter().zip([4.0, 2.0, 0.0]) {
        assert!((back - linear).abs() < 1e-3, "{}", lines[6]);
    }
    assert_eq!(lines[7..], ["map_Kd Box-texture-1.png", "map_d Box-texture-2.png", "map_Pr Box-texture-3.png"]);
    let red = (craft_texture::linear_to_srgb(0.25) * 255.0).round() as u8;
    assert_eq!(row(&files, "Box-texture-1.png"), [[red, 255, 0, 255]; 2]);
    // The mask is cut at the cutoff, and roughness 200/255 at half strength is 100/255.
    assert_eq!(row(&files, "Box-texture-2.png"), [[255; 4], [0, 0, 0, 255]]);
    assert_eq!(row(&files, "Box-texture-3.png"), gray(100));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("ambient occlusion"), "{warnings:?}");

    // USD cuts a mask with its threshold, and in the picture when the art itself is see-through.
    let u = text(&export(&doc, "usda", &faded).unwrap().0, "Box.usda");
    assert!(!u.contains("opacityThreshold") && u.contains("inputs:scale = (0.25, 1, 0, 0.5)"), "{u}");
    assert!(u.contains("token inputs:opacityMode = \"presence\""), "{u}");
    let u = text(&export(&doc, "usda", &[covered(WHITE, &surface)]).unwrap().0, "Box.usda");
    assert!(!u.contains("opacityMode"), "{u}");
    assert!(u.contains("float inputs:opacityThreshold = 0.5") && u.contains("inputs:scale = (0.25, 1, 0, 1)"), "{u}");
    assert!(export(&doc, "gltf", &faded).is_err());
}

#[test]
fn a_mirrored_texture_is_drawn_with_its_mirror_image_in_mtl() {
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    let exported = |wrap: MaterialWrap, repeat: [f32; 2]| {
        let surface = SurfaceMaterial { base_color: Some(WHITE), wrap: [wrap; 2], repeat, ..Default::default() };
        let (doc, surface) = textured(surface, &[(Role::BaseColor, [red, blue])]);
        export(&doc, "obj", &[covered(WHITE, &surface)]).unwrap()
    };
    let coords =
        |files: &MeshFiles| -> Vec<String> { text(files, "Box.obj").lines().filter_map(|l| l.strip_prefix("vt ")).map(str::to_string).collect() };
    let once = ["0 0", "1 0", "1 1", "0 0", "1 1", "0 1"];

    // Twice across: one copy of the picture and its mirror image fill the face.
    let (files, warnings) = exported(MaterialWrap::Mirror, [2.0, 1.0]);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(row(&files, "Box-texture-1.png"), [red, blue, blue, red]);
    assert_eq!(coords(&files), once);
    assert!(text(&files, "Box.mtl").ends_with("map_Kd -clamp on Box-texture-1.png\n"));

    // Four times across: that picture repeats, twice.
    let (files, _) = exported(MaterialWrap::Mirror, [4.0, 1.0]);
    assert_eq!(row(&files, "Box-texture-1.png"), [red, blue, blue, red]);
    assert_eq!(coords(&files), ["0 0", "2 0", "2 1", "0 0", "2 1", "0 1"]);
    assert!(text(&files, "Box.mtl").ends_with("map_Kd Box-texture-1.png\n"));

    // Twice down: the mirror image is below the picture.
    let (files, _) = exported(MaterialWrap::Mirror, [1.0, 2.0]);
    let (_, png) = &files[2];
    let image = image::load_from_memory(png).unwrap().to_rgba8();
    assert_eq!(image.dimensions(), (2, 2));
    for y in 0..2 {
        assert_eq!([image.get_pixel(0, y).0, image.get_pixel(1, y).0], [red, blue], "row {y}");
    }
    assert_eq!(coords(&files), once);

    // Once: the picture as it is, held at its edges.
    let (files, _) = exported(MaterialWrap::Mirror, [1.0; 2]);
    assert_eq!(row(&files, "Box-texture-1.png"), [red, blue]);
    assert_eq!(coords(&files), once);
    assert!(text(&files, "Box.mtl").ends_with("map_Kd -clamp on Box-texture-1.png\n"));

    let (files, warnings) = exported(MaterialWrap::Repeat, [2.0, 1.0]);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(row(&files, "Box-texture-1.png"), [red, blue]);
    assert_eq!(coords(&files), ["0 0", "2 0", "2 1", "0 0", "2 1", "0 1"]);

    let (_, warnings) = exported(MaterialWrap::Clamp, [2.0, 1.0]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("edge pixels"), "{warnings:?}");
}

/// `draws_textures` counts only the maps that a USD file reads, as the export writes them.
#[test]
fn maps_that_no_format_reads_write_no_pictures() {
    let dark = SurfaceMaterial { emissive: [0.0; 3], ..Default::default() };
    let lit = SurfaceMaterial { emissive: [1.0; 3], ..Default::default() };
    let unlit = SurfaceMaterial { unlit: true, ..Default::default() };
    for (surface, role, written) in
        [(dark, Role::Emissive, false), (lit, Role::Emissive, true), (unlit.clone(), Role::Normal, false), (unlit, Role::BaseColor, true)]
    {
        let (doc, surface) = textured(surface, &[(role, gray(100))]);
        let parts = [covered(WHITE, &surface)];
        assert_eq!(super::super::draws_textures(&doc, &parts), written, "{role:?}");
        let (files, _) = export(&doc, "usda", &parts).unwrap();
        assert_eq!(files.len(), if written { 2 } else { 1 }, "{role:?}");
    }
}

/// Art in several colors shares the maps of its library material, and a material with a color of its
/// own is written once.
#[test]
fn colors_share_the_maps_of_a_material() {
    let maps = [(Role::BaseColor, gray(200)), (Role::Roughness, gray(60)), (Role::Normal, gray(128))];
    let red = [1.0, 0.0, 0.0, 1.0];
    let (doc, surface) = textured(SurfaceMaterial::default(), &maps);
    let parts = [covered(WHITE, &surface), covered(red, &surface)];
    let u = text(&export(&doc, "usda", &parts).unwrap().0, "Box.usda");
    assert_eq!(u.matches("def Material \"").count(), 2);
    let (files, _) = export(&doc, "usda", &parts).unwrap();
    assert_eq!(names(&files), ["Box.usda", "Box-texture-1.png", "Box-texture-2.png", "Box-texture-3.png"]);
    // MTL has the color in the picture, so each color adds one.
    let (files, _) = export(&doc, "obj", &parts).unwrap();
    assert_eq!(names(&files).len(), 6);
    assert_eq!(row(&files, "Box-texture-1.png"), gray(200));
    assert_eq!(row(&files, "Box-texture-4.png"), [[200, 0, 0, 255]; 2]);
    let mtl = text(&files, "Box.mtl");
    for (statement, count) in [("map_Kd Box-texture-1.png", 1), ("map_Kd Box-texture-4.png", 1), ("map_Pr Box-texture-2.png", 2)] {
        assert_eq!(mtl.matches(statement).count(), count, "{statement}\n{mtl}");
    }

    let (doc, surface) = textured(SurfaceMaterial { base_color: Some(WHITE), ..Default::default() }, &maps);
    for (alpha, count) in [(1.0, 1), (0.5, 2)] {
        let parts = [covered(WHITE, &surface), covered([1.0, 0.0, 0.0, alpha], &surface)];
        let u = text(&export(&doc, "usda", &parts).unwrap().0, "Box.usda");
        assert_eq!(u.matches("def Material \"").count(), count, "{alpha}");
    }
}

#[test]
fn maps_are_prepared_and_drawn_once() {
    let (doc, surface) = textured(SurfaceMaterial::default(), &[(Role::Roughness, gray(60))]);
    let (mut known, mut warnings) = (vec![], vec![]);
    for (k, color) in [WHITE, [1.0, 0.0, 0.0, 1.0]].into_iter().enumerate() {
        let part = covered(color, &surface);
        let source = library_material(&doc, (k, &part), &surface, Target::Usd, &mut known, &mut warnings).unwrap();
        assert_eq!((source.first, source.material.base_color), (0, color));
        assert_eq!(known.len(), 1);
    }

    let mut drawn = pictures::Pictures::default();
    let mut runs = 0;
    let of = |color| pictures::Use { first: 0, name: "map_Kd", mirrored: [false; 2], color };
    let mut draw = |color, side: u32| {
        drawn.draw(of(color), || {
            runs += 1;
            // A PNG file up to its size.
            Ok(vec![[&b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..], &side.to_be_bytes(), &side.to_be_bytes()].concat()])
        })
    };
    assert_eq!(draw([0; 3], 16_384).unwrap(), [0]);
    assert_eq!(draw([0; 3], 16_384).unwrap(), [0]);
    assert_eq!(draw([1; 3], 16_384).unwrap(), [0]);
    assert!(draw([2; 3], 1).unwrap_err().contains("too many pixels"));
    assert_eq!(runs, 3);
}

#[test]
fn a_large_mirrored_texture_is_scaled_down_with_a_warning() {
    let surface = SurfaceMaterial { base_color: Some(WHITE), wrap: [MaterialWrap::Mirror; 2], repeat: [2.0, 1.0], ..Default::default() };
    let (mut doc, surface) = textured(surface, &[(Role::BaseColor, gray(90))]);
    let wide = RgbaImage::from_pixel(2050, 1, Rgba([90, 90, 90, 255]));
    doc.images.insert(format!("{:?}", Role::BaseColor), ImageBlob::new("image/png", pictures::encode(wide).unwrap()));
    let (files, warnings) = export(&doc, "obj", &[covered(WHITE, &surface)]).unwrap();
    assert_eq!(row(&files, "Box-texture-1.png").len(), 4096);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("scaled down"), "{warnings:?}");
}

#[test]
fn mtl_splits_light_metal_and_normals_between_values_and_maps() {
    let surface = SurfaceMaterial { base_color: Some(WHITE), metallic: 0.5, normal_scale: 2.0, emissive: [4.0, 2.0, 0.0], ..Default::default() };
    let normal = [192, 128, 220, 255];
    let (doc, surface) =
        textured(surface, &[(Role::Roughness, gray(60)), (Role::Metallic, gray(200)), (Role::Emissive, gray(255)), (Role::Normal, [normal; 2])]);
    let (files, warnings) = export(&doc, "obj", &[covered(WHITE, &surface)]).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mtl = text(&files, "Box.mtl");
    let lines: Vec<&str> = mtl.lines().collect();
    assert_eq!(lines[..6], ["newmtl Material_1", "Kd 1 1 1", "d 1", "illum 1", "Pr 1", "Pm 1"]);
    assert_eq!(lines[7..], ["map_Pr Box-texture-1.png", "map_Pm Box-texture-2.png", "map_Ke Box-texture-3.png", "norm Box-texture-4.png"]);
    assert_eq!(row(&files, "Box-texture-1.png"), gray(60));
    // Metal 200/255 at half strength is 100/255.
    assert_eq!(row(&files, "Box-texture-2.png"), gray(100));
    // The picture holds each channel's share of the brightest, and Ke the brightest.
    let half = (craft_texture::linear_to_srgb(0.5) * 255.0).round() as u8;
    assert_eq!(row(&files, "Box-texture-3.png"), [[255, half, 0, 255]; 2]);
    let light: Vec<f32> = lines[6].strip_prefix("Ke ").unwrap().split(' ').map(|v| craft_texture::srgb_to_linear(v.parse().unwrap())).collect();
    assert_eq!(light.len(), 3);
    for back in light {
        assert!((back - 4.0).abs() < 1e-3, "{}", lines[6]);
    }
    assert_ne!(row(&files, "Box-texture-4.png"), [normal; 2]);
}

#[test]
fn unlit_and_plain_surfaces_share_a_file() {
    let surface = SurfaceMaterial { base_color: Some(WHITE), unlit: true, ..Default::default() };
    let (doc, surface) = textured(surface, &[(Role::BaseColor, gray(90)), (Role::Normal, [[192, 128, 220, 255]; 2])]);
    let parts = [covered(WHITE, &surface), square([0.0, 0.0, 1.0, 0.5]), covered(WHITE, &surface)];

    let (files, warnings) = export(&doc, "usda", &parts).unwrap();
    assert_eq!(names(&files), ["Box.usda", "Box-texture-1.png"]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("unlit"), "{warnings:?}");
    let u = text(&files, "Box.usda");
    assert_eq!((u.matches("def Mesh").count(), u.matches("def Material").count()), (3, 2));
    for line in [
        "color3f inputs:diffuseColor = (0, 0, 0)",
        "color3f inputs:emissiveColor.connect = </Box/Materials/Material_1/BaseColor.outputs:rgb>",
        "float inputs:metallic = 1",
        "float inputs:ior = 1",
        "color3f inputs:diffuseColor = (0, 0, 1)",
        "float inputs:opacity = 0.5",
        "token inputs:opacityMode = \"presence\"",
    ] {
        assert_eq!(u.lines().filter(|l| l.trim() == line).count(), 1, "{line}\n{u}");
    }

    let (files, warnings) = export(&doc, "obj", &parts).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(names(&files), ["Box.obj", "Box.mtl", "Box-texture-1.png"]);
    let obj = text(&files, "Box.obj");
    assert_eq!(obj.lines().filter(|l| l.starts_with("usemtl ")).collect::<Vec<_>>(), ["usemtl Material_1", "usemtl Material_2", "usemtl Material_1"]);
    let mtl = text(&files, "Box.mtl");
    assert!(
        mtl.starts_with("newmtl Material_1\nKd 1 1 1\nd 1\nillum 0\nmap_Kd Box-texture-1.png\nnewmtl Material_2\nKd 0 0 1\nd 0.5\nillum 1\nPr "),
        "{mtl}"
    );
}
