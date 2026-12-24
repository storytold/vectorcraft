//! Library surfaces as MTL materials: `Kd`, `d`, `illum` and their maps from the MTL format
//! (<http://paulbourke.net/dataformats/mtl/>), and `Pr`, `Pm`, `Ke`, `map_Pr`, `map_Pm`, `map_Ke` and
//! `norm` from its PBR extension
//! (<https://www.loc.gov/preservation/digital/formats/fdd/fdd000508.shtml>,
//! <https://ben3d.ca/blog/extended-wavefront-obj-mtl-for-pbr>). A map multiplies its value in MTL,
//! so a factor is drawn into its map and the value beside the map is 1.

use std::fmt::Write as _;

use craft_mesh::{AlphaMode, Wrap};
use vectorcraft_doc::{MaterialMapRole as Role, SurfaceMaterial};

use super::super::{num, texture_name};
use super::pictures::{Pictures, Use, channel, cut, decode, encode, mirrored, mirrored_pixels, scale_normals, split_alpha, tint};
use super::{Source, opacity};

/// How far outside 0..1 a texture coordinate may be and still count as on the picture's edge.
const EDGE: f64 = 1e-5;

/// One `newmtl` block.
pub(super) struct Block {
    /// `Kd`, in display colors.
    color: [f32; 3],
    /// `d`.
    opacity: f32,
    /// `illum 0`, the color alone, instead of `illum 1`.
    unlit: bool,
    /// `Pr` and `Pm`.
    factors: [f32; 2],
    /// `Ke`, in display colors, when the surface gives light; past 1 the display curve goes on.
    emissive: Option<[f32; 3]>,
    /// Each map statement and its picture.
    maps: Vec<(&'static str, usize)>,
    clamp: bool,
}

/// How a material's pictures continue past their edges: MTL repeats a picture, or with
/// `-clamp on` shows it once, and either holds for both directions.
struct Layout {
    /// The directions in which the pictures are drawn with their mirror image.
    mirrored: [bool; 2],
    clamp: bool,
    /// The surface shows edge pixels past its picture, which MTL cannot do.
    edge_lost: bool,
}

fn layout<'a>(wrap: [Wrap; 2], coords: impl Iterator<Item = &'a [[f64; 2]]>) -> Layout {
    // Whether each direction leaves the picture, and the picture with its mirror image.
    let (mut outside, mut past) = ([false; 2], [false; 2]);
    for uv in coords.flatten() {
        for (k, v) in uv.iter().enumerate() {
            outside[k] |= !(-EDGE..=1.0 + EDGE).contains(v);
            past[k] |= !(-EDGE..=2.0 + EDGE).contains(v);
        }
    }
    let axes = [0, 1];
    let mirrored = axes.map(|k| wrap[k] == Wrap::Mirror && outside[k]);
    // Clamping keeps opposite edges from blending, and can hold while no direction has to repeat.
    let repeats = axes.map(|k| match wrap[k] {
        Wrap::Repeat => outside[k],
        Wrap::Mirror => past[k],
        Wrap::Clamp => false,
    });
    let clamp = wrap != [Wrap::Repeat; 2] && !repeats.contains(&true);
    Layout { mirrored, clamp, edge_lost: axes.iter().any(|k| wrap[*k] == Wrap::Clamp && outside[*k]) }
}

fn display(linear: [f32; 3]) -> [f32; 3] {
    linear.map(craft_texture::linear_to_srgb)
}

/// The MTL material of `source`, whose parts have the texture coordinates `coords`. The coordinates
/// are halved in a direction whose pictures are drawn with their mirror image.
pub(super) fn block(
    source: &Source,
    surface: Option<&SurfaceMaterial>,
    coords: &mut [&mut Vec<[f64; 2]>],
    pictures: &mut Pictures,
    warnings: &mut Vec<String>,
) -> Result<Block, String> {
    let opacity = opacity(source);
    let material = &source.material;
    let textures = [material.base_color_texture, material.metallic_roughness_texture, material.normal_texture, material.emissive_texture];
    let Layout { mirrored: twice, clamp, edge_lost } = match textures.iter().flatten().next() {
        Some(texture) => layout(texture.wrap, coords.iter().map(|uv| uv.as_slice())),
        None => Layout { mirrored: [false; 2], clamp: false, edge_lost: false },
    };
    let doubled = twice.contains(&true);
    if doubled {
        for uv in coords.iter_mut().flat_map(|uv| uv.iter_mut()) {
            for (v, _) in uv.iter_mut().zip(twice).filter(|(_, twice)| *twice) {
                *v /= 2.0;
            }
        }
    }
    if edge_lost {
        warnings.push(
            "The MTL material has no place for the edge pixels its textures extend past their pictures; the surface looks different there.".into(),
        );
    }
    let mut maps = vec![];
    let usage = |name, factors: &[f32]| Use::new(source.first, name, twice, factors);
    let [r, g, b, a] = material.base_color;
    let mut color = display([r, g, b]);
    if let Some(map) = material.base_color_texture {
        color = [1.0; 3];
        let png = source.png(map)?;
        let tinted = [r, g, b] != [1.0; 3];
        let of = match material.alpha_mode {
            AlphaMode::Mask(cutoff) => usage("map_Kd", &[r, g, b, a, cutoff]),
            AlphaMode::Opaque | AlphaMode::Blend => usage("map_Kd", &[r, g, b]),
        };
        let drawn = pictures.draw(of, |drawn| {
            let pixels = mirrored_pixels(png, twice);
            drawn.reserve(pixels)?;
            if material.alpha_mode == AlphaMode::Opaque && !tinted && !doubled {
                return Ok(vec![png.to_vec()]);
            }
            let mut image = mirrored(decode(png)?, twice, Role::BaseColor, surface, warnings)?;
            if tinted {
                tint(&mut image, [r, g, b]);
            }
            if let AlphaMode::Mask(cutoff) = material.alpha_mode {
                cut(&mut image, a, cutoff);
            }
            let alpha = split_alpha(&mut image);
            if alpha.is_some() {
                drawn.reserve(pixels)?;
            }
            let mut made = vec![encode(image)?];
            if let Some(alpha) = alpha {
                made.push(encode(alpha)?);
            }
            Ok(made)
        })?;
        maps.extend(["map_Kd", "map_d"].into_iter().zip(drawn));
    }
    let mut factors = [material.roughness, material.metallic];
    if let Some(map) = material.metallic_roughness_texture {
        // glTF's packed picture holds the roughness in green and the metallic value in blue.
        let mapped = [Role::Roughness, Role::Metallic].map(|role| surface.is_some_and(|s| s.maps.contains_key(&role)));
        let channels: Vec<usize> = (0..2).filter(|k| mapped[*k]).collect();
        let png = source.png(map)?;
        let drawn_in: Vec<f32> = channels.iter().map(|&k| factors[k]).collect();
        let drawn = pictures.draw(usage("map_Pr", &drawn_in), |drawn| {
            drawn.reserve(mirrored_pixels(png, twice).saturating_mul(channels.len() as u64))?;
            let image = mirrored(decode(png)?, twice, Role::Roughness, surface, warnings)?;
            channels.iter().map(|&k| encode(channel(&image, k + 1, factors[k]))).collect()
        })?;
        for (k, picture) in channels.into_iter().zip(drawn) {
            maps.push((["map_Pr", "map_Pm"][k], picture));
            factors[k] = 1.0;
        }
    }
    let mut emissive = None;
    if material.emissive != [0.0; 3] {
        let mut light = display(material.emissive);
        // A picture holds values up to 1, so a brighter light keeps its strength in Ke.
        let strength = material.emissive.into_iter().fold(1.0, f32::max);
        let share = material.emissive.map(|v| v / strength);
        if let Some(map) = material.emissive_texture {
            let png = source.png(map)?;
            let drawn = pictures.draw(usage("map_Ke", &share), |drawn| {
                drawn.reserve(mirrored_pixels(png, twice))?;
                if !doubled && share == [1.0; 3] {
                    return Ok(vec![png.to_vec()]);
                }
                let mut image = mirrored(decode(png)?, twice, Role::Emissive, surface, warnings)?;
                tint(&mut image, share);
                Ok(vec![encode(image)?])
            })?;
            maps.extend(drawn.into_iter().map(|picture| ("map_Ke", picture)));
            light = if strength > 1.0 { display([strength; 3]) } else { [1.0; 3] };
        }
        emissive = Some(light);
    }
    if let Some(map) = material.normal_texture {
        let png = source.png(map)?;
        let drawn = pictures.draw(usage("norm", &[material.normal_scale]), |drawn| {
            drawn.reserve(mirrored_pixels(png, twice))?;
            if !doubled && material.normal_scale == 1.0 {
                return Ok(vec![png.to_vec()]);
            }
            let mut image = mirrored(decode(png)?, twice, Role::Normal, surface, warnings)?;
            scale_normals(&mut image, material.normal_scale);
            Ok(vec![encode(image)?])
        })?;
        maps.extend(drawn.into_iter().map(|picture| ("norm", picture)));
    }
    Ok(Block { color, opacity, unlit: material.unlit, factors, emissive, maps, clamp })
}

/// The MTL file of the object named `stem`, whose materials are `blocks`.
pub(super) fn write(stem: &str, blocks: &[Block]) -> String {
    // Six decimals: a display color survives the way to linear light and back.
    let value = |v: f32| num((f64::from(v) * 1e6).round() / 1e6);
    let color = |c: [f32; 3]| c.map(value).join(" ");
    let mut m = String::new();
    for (k, block) in blocks.iter().enumerate() {
        let _ = writeln!(m, "newmtl Material_{}", k + 1);
        let _ = writeln!(m, "Kd {}", color(block.color));
        let _ = writeln!(m, "d {}", value(block.opacity));
        let _ = writeln!(m, "illum {}", u8::from(!block.unlit));
        if !block.unlit {
            let _ = writeln!(m, "Pr {}\nPm {}", value(block.factors[0]), value(block.factors[1]));
        }
        if let Some(emissive) = block.emissive {
            let _ = writeln!(m, "Ke {}", color(emissive));
        }
        let clamp = if block.clamp { "-clamp on " } else { "" };
        for (statement, picture) in &block.maps {
            let _ = writeln!(m, "{statement} {clamp}{}", texture_name(stem, *picture));
        }
    }
    m
}
