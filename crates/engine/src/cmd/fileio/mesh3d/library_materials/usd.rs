//! Library surfaces as USD materials: a `UsdPreviewSurface` whose inputs read `UsdUVTexture`
//! pictures (<https://openusd.org/release/spec_usdpreviewsurface.html>). The factors of a map are the
//! texture's `scale` and `bias`.

use std::fmt::Write as _;

use craft_mesh::{AlphaMode, TextureRef, Wrap};
use image::RgbaImage;

use super::super::texture_name;
use super::pictures::{Pictures, Use, cut, decode, encode, png_pixels, scale_normals};
use super::{Source, opacity};

enum Input {
    Value(String),
    /// The shader and the output it is connected to.
    Texture(&'static str, &'static str),
}

/// One `UsdUVTexture`.
struct Texture {
    name: &'static str,
    picture: usize,
    srgb: bool,
    wrap: [Wrap; 2],
    scale: [f32; 4],
    bias: [f32; 4],
    outputs: Vec<&'static str>,
}

/// One material: the type, name and value of each input of its surface, and its textures.
pub(super) struct Preview {
    inputs: Vec<(&'static str, &'static str, Input)>,
    textures: Vec<Texture>,
    /// The linear color and the opacity a viewer shows without materials.
    pub display: [f32; 4],
}

fn tuple<const N: usize>(v: [f32; N]) -> Input {
    Input::Value(format!("({})", v.map(|v| v.to_string()).join(", ")))
}

fn number(v: f32) -> Input {
    Input::Value(v.to_string())
}

/// The USD material of `source`.
pub(super) fn preview(source: &Source, pictures: &mut Pictures) -> Result<Preview, String> {
    let opacity = opacity(source);
    let Source { material, fade, .. } = source;
    // The picture for the use `name` of `map`, changed when there is an edit, which draws the factors
    // beside it into the picture.
    type Edit<'a> = (&'a [f32], &'a dyn Fn(&mut RgbaImage));
    let mut picture = |name, map: TextureRef, edit: Option<Edit>| -> Result<usize, String> {
        let png = source.png(map)?;
        let drawn = pictures.draw(Use::new(source.first, name, [false; 2], edit.map_or(&[], |(factors, _)| factors)), |drawn| {
            drawn.reserve(png_pixels(png))?;
            let Some((_, edit)) = edit else { return Ok(vec![png.to_vec()]) };
            let mut image = decode(png)?;
            edit(&mut image);
            Ok(vec![encode(image)?])
        })?;
        drawn.first().copied().ok_or_else(|| "A material map is missing".into())
    };
    let (mut inputs, mut textures) = (vec![], vec![]);
    let texture = |name, picture, srgb, wrap, outputs| Texture { name, picture, srgb, wrap, scale: [1.0; 4], bias: [0.0; 4], outputs };
    let [r, g, b, a] = material.base_color;
    let mut color = tuple([r, g, b]);
    let mut alpha = number(opacity);
    let mut threshold = None;
    if let Some(base) = material.base_color_texture {
        let mut outputs = vec!["rgb"];
        let mut scale = [r, g, b, a];
        let mut cut_at = None;
        match material.alpha_mode {
            AlphaMode::Opaque => {}
            // Every alpha is at least 0.
            AlphaMode::Mask(cutoff) if cutoff <= 0.0 => {}
            // opacityThreshold leaves no part of the surface partly see-through, so a faded
            // surface has the cut in its picture.
            AlphaMode::Mask(cutoff) if *fade < 1.0 => {
                cut_at = Some(cutoff);
                scale[3] = *fade;
                outputs.push("a");
            }
            AlphaMode::Mask(cutoff) => {
                threshold = Some(cutoff);
                outputs.push("a");
            }
            AlphaMode::Blend => outputs.push("a"),
        }
        if outputs.contains(&"a") {
            alpha = Input::Texture("BaseColor", "a");
        }
        color = Input::Texture("BaseColor", "rgb");
        let index = match cut_at {
            Some(cutoff) => picture("cut", base, Some((&[a, cutoff], &|image: &mut RgbaImage| cut(image, a, cutoff))))?,
            None => picture("color", base, None)?,
        };
        textures.push(Texture { scale, ..texture("BaseColor", index, true, base.wrap, outputs) });
    }
    if material.unlit {
        // The color as the surface's own light. A black metal reflects none, at any angle.
        inputs.push(("color3f", "diffuseColor", tuple([0.0; 3])));
        inputs.push(("color3f", "emissiveColor", color));
        inputs.push(("float", "metallic", number(1.0)));
        inputs.push(("float", "ior", number(1.0)));
    } else {
        inputs.push(("color3f", "diffuseColor", color));
    }
    inputs.push(("float", "opacity", alpha));
    if let Some(cutoff) = threshold {
        inputs.push(("float", "opacityThreshold", number(cutoff)));
    } else if material.alpha_mode == AlphaMode::Blend || opacity < 1.0 {
        // glTF's alpha fades the whole surface, its highlights and its own light included.
        inputs.push(("token", "opacityMode", Input::Value("\"presence\"".into())));
    }
    if !material.unlit {
        let (mut roughness, mut metallic) = (number(material.roughness), number(material.metallic));
        if let Some(map) = material.metallic_roughness_texture {
            // glTF's packed picture holds the roughness in green and the metallic value in blue.
            let scale = [1.0, material.roughness, material.metallic, 1.0];
            textures.push(Texture { scale, ..texture("MetallicRoughness", picture("metal", map, None)?, false, map.wrap, vec!["g", "b"]) });
            (roughness, metallic) = (Input::Texture("MetallicRoughness", "g"), Input::Texture("MetallicRoughness", "b"));
        }
        inputs.push(("float", "metallic", metallic));
        inputs.push(("float", "roughness", roughness));
        if material.emissive != [0.0; 3] {
            let mut light = tuple(material.emissive);
            if let Some(map) = material.emissive_texture {
                let [r, g, b] = material.emissive;
                textures.push(Texture { scale: [r, g, b, 1.0], ..texture("Emissive", picture("light", map, None)?, true, map.wrap, vec!["rgb"]) });
                light = Input::Texture("Emissive", "rgb");
            }
            inputs.push(("color3f", "emissiveColor", light));
        }
        if let Some(map) = material.normal_texture {
            // The specification fixes the scale and bias of an 8-bit normal map, so its strength
            // is in the picture.
            let scale = material.normal_scale;
            let index = if scale == 1.0 {
                picture("normal", map, None)?
            } else {
                picture("normal", map, Some((&[scale], &|image: &mut RgbaImage| scale_normals(image, scale))))?
            };
            let normal = texture("Normal", index, false, map.wrap, vec!["rgb"]);
            textures.push(Texture { scale: [2.0, 2.0, 2.0, 1.0], bias: [-1.0, -1.0, -1.0, 0.0], ..normal });
            inputs.push(("normal3f", "normal", Input::Texture("Normal", "rgb")));
        }
        if let Some(map) = material.occlusion_texture {
            // glTF's strength s turns an occlusion o into 1 + s (o - 1).
            let s = material.occlusion_strength;
            let occlusion = texture("Occlusion", picture("occlusion", map, None)?, false, map.wrap, vec!["r"]);
            textures.push(Texture { scale: [s, s, s, 1.0], bias: [1.0 - s, 1.0 - s, 1.0 - s, 0.0], ..occlusion });
            inputs.push(("float", "occlusion", Input::Texture("Occlusion", "r")));
        }
    }
    Ok(Preview { inputs, textures, display: [r, g, b, opacity] })
}

fn wrap(mode: Wrap) -> &'static str {
    match mode {
        Wrap::Repeat => "repeat",
        Wrap::Clamp => "clamp",
        Wrap::Mirror => "mirror",
    }
}

/// Add the materials of the object named `stem`, whose root prim is `root`, to its layer `u`.
pub(super) fn write(u: &mut String, stem: &str, root: &str, materials: &[Preview]) {
    let four = |v: [f32; 4]| v.map(|v| v.to_string()).join(", ");
    for (k, material) in materials.iter().enumerate() {
        let m = k + 1;
        let at = format!("/{root}/Materials/Material_{m}");
        let _ = writeln!(u, "        def Material \"Material_{m}\"\n        {{");
        let _ = writeln!(u, "            token outputs:surface.connect = <{at}/Surface.outputs:surface>\n");
        let _ = writeln!(u, "            def Shader \"Surface\"\n            {{");
        let _ = writeln!(u, "                uniform token info:id = \"UsdPreviewSurface\"");
        for (kind, name, input) in &material.inputs {
            let _ = match input {
                Input::Value(value) => writeln!(u, "                {kind} inputs:{name} = {value}"),
                Input::Texture(shader, output) => writeln!(u, "                {kind} inputs:{name}.connect = <{at}/{shader}.outputs:{output}>"),
            };
        }
        let _ = writeln!(u, "                token outputs:surface\n            }}");
        for texture in &material.textures {
            let _ = writeln!(u, "\n            def Shader \"{}\"\n            {{", texture.name);
            let _ = writeln!(u, "                uniform token info:id = \"UsdUVTexture\"");
            let _ = writeln!(u, "                asset inputs:file = @{}@", texture_name(stem, texture.picture));
            let _ = writeln!(u, "                float2 inputs:st.connect = <{at}/Coordinates.outputs:result>");
            let _ = writeln!(u, "                token inputs:sourceColorSpace = \"{}\"", if texture.srgb { "sRGB" } else { "raw" });
            let _ = writeln!(u, "                token inputs:wrapS = \"{}\"", wrap(texture.wrap[0]));
            let _ = writeln!(u, "                token inputs:wrapT = \"{}\"", wrap(texture.wrap[1]));
            if texture.scale != [1.0; 4] {
                let _ = writeln!(u, "                float4 inputs:scale = ({})", four(texture.scale));
            }
            if texture.bias != [0.0; 4] {
                let _ = writeln!(u, "                float4 inputs:bias = ({})", four(texture.bias));
            }
            for output in &texture.outputs {
                let _ = writeln!(u, "                {} outputs:{output}", if *output == "rgb" { "float3" } else { "float" });
            }
            let _ = writeln!(u, "            }}");
        }
        if !material.textures.is_empty() {
            let _ = writeln!(u, "\n            def Shader \"Coordinates\"\n            {{");
            let _ = writeln!(u, "                uniform token info:id = \"UsdPrimvarReader_float2\"");
            let _ = writeln!(u, "                string inputs:varname = \"st\"");
            let _ = writeln!(u, "                float2 outputs:result\n            }}");
        }
        let _ = writeln!(u, "        }}");
    }
}
