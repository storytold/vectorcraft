//! A surface's Roughness and Metallic, and the light they reflect.
//!
//! The specular light of each light and of the environment is craft-pbr's metallic-roughness BRDF:
//! glTF 2.0's Appendix B form with B.3.2's separable Smith visibility (B.3.5,
//! <https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#metal-brdf-and-dielectric-brdf>) for a
//! directional light, and the split sum of Karis 2013 over the surface's [`Environment`](crate::Environment).
//! Schlick's Fresnel (B.3.4) is linear in the reflectance at normal incidence `f0`, and
//! `f0 = 0.04 (1 − metallic) + base × metallic`, so the specular light of a paint `base` is
//! `base × A + B` for two values that do not depend on the paint. [`Lit::paint`] holds the diffuse
//! light plus `A`, which scales the paint as the lighting does today, and [`Lit::over`] holds `B`,
//! which is screened over the shaded paint. The diffuse light is the softened Lambert term of the
//! lights, scaled by `(1 − F) (1 − metallic)` with the Fresnel term `F` of the 0.04 dielectric
//! reflectance, and Ambient Light scaled by `1 − metallic`.
//!
//! The effects draw `paint` as a color layer that multiplies the paint, so each channel of `paint` is
//! clamped to 0..1 where it is drawn (`Shading::of`). Where a bright light or a low Roughness
//! makes `paint` greater than 1, the drawn face stops at that limit. The highlight `h` is also
//! drawn with Screen, so the drawn color is `p + h − p × h` for the shaded paint `p`, not `p + h`.

use craft_pbr::Material as Brdf;

use crate::{Revolve, V3};

/// The reflectance at normal incidence of a dielectric, as glTF 2.0 gives it.
const DIELECTRIC: f64 = 0.04;

/// A surface's Roughness and Metallic, each from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    roughness: f64,
    metallic: f64,
}

impl Default for Material {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Material {
    /// Roughness 1 and Metallic 0: the surface the 3D effects draw without a material, shaded
    /// exactly as before Roughness and Metallic existed.
    pub const DEFAULT: Self = Self { roughness: 1.0, metallic: 0.0 };

    /// A material, or `None` unless `roughness` and `metallic` are both numbers from 0 to 1.
    pub fn new(roughness: f64, metallic: f64) -> Option<Self> {
        let unit = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
        (unit(roughness) && unit(metallic)).then_some(Self { roughness, metallic })
    }

    pub fn roughness(self) -> f64 {
        self.roughness
    }

    pub fn metallic(self) -> f64 {
        self.metallic
    }

    /// Is this [`Material::DEFAULT`]?
    pub fn is_default(self) -> bool {
        self == Self::DEFAULT
    }
}

/// The light a surface that [`shades_material`](Revolve::shades_material) reflects over its paint:
/// the RGB values screened over the shaded paint at the face's normal (`flat`), and on a smoothly
/// shaded triangle, those values interpolated from its corners (`ramp`), before each channel is
/// clipped to 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Highlight {
    pub flat: [f64; 3],
    pub ramp: Option<crate::RgbGradient>,
}

/// The light at one point of a surface ([`lit`]): what scales the paint, per RGB channel, and
/// what is screened over it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Lit {
    pub(crate) paint: [f64; 3],
    pub(crate) over: [f64; 3],
}

/// Does `o` shade with its material and environment ([`lit`]) rather than as before materials
/// existed? Only when it is shaded, and its material is not [`Material::DEFAULT`] or it reflects
/// light from an environment other than [`Environment::DEFAULT`](crate::Environment::DEFAULT).
pub(crate) fn shades(o: &Revolve) -> bool {
    let reflects = !o.environment.is_default() && o.environment.intensity() > 0.0 && o.ambient > 0.0;
    o.shade && (!o.material.is_default() || reflects)
}

/// The unit direction from view-space point `at` to the eye at `eye` in front of the center, or
/// straight toward the viewer without perspective (`None`) or when `at` is at the eye.
pub(crate) fn to_eye(eye: Option<f64>, at: V3) -> V3 {
    let v = eye.map_or(V3(0.0, 0.0, 1.0), |e| V3(0.0, 0.0, e).sub(at).unit());
    if v.dot(v) < 0.5 { V3(0.0, 0.0, 1.0) } else { v }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has evaluated craft-pbr's direct BRDF, for the tests.
    pub(crate) static DIRECT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The specular light of one light from direction `l` on a surface with normal `n` seen from `v`,
/// per unit of the light's color and intensity, for `f0` 0 and for `f0` 1 (craft-pbr's
/// [`Brdf::try_direct`] with a metal whose base color holds both). 0 for directions that are not
/// finite.
fn specular(n: V3, v: V3, l: V3, roughness: f64) -> [f64; 2] {
    #[cfg(test)]
    DIRECT_CALLS.with(|c| c.set(c.get() + 1));
    let f = |p: V3| [p.0 as f32, p.1 as f32, p.2 as f32];
    let Ok(metal) = Brdf::try_new([0.0, 1.0, 0.0], 1.0, roughness as f32) else { return [0.0; 2] };
    let metal = metal.with_visibility(craft_pbr::Visibility::SmithSeparable);
    match metal.try_direct(f(n), f(v), f(l)) {
        Ok([zero, one, _]) if zero.is_finite() && one.is_finite() => [f64::from(zero).max(0.0), f64::from(one).max(f64::from(zero))],
        _ => [0.0; 2],
    }
}

/// The light at a point with unit normal `n` (turned to the side the viewer sees) seen from unit
/// direction `v`, under `o`'s lights (or its single light from `legacy`) and environment, for
/// `o`'s material ([`Lit`]).
pub(crate) fn lit(o: &Revolve, n: V3, v: V3, legacy: V3) -> Lit {
    let (roughness, metallic) = (o.material.roughness, o.material.metallic);
    let mut out = Lit { paint: [o.ambient * (1.0 - metallic); 3], over: [0.0; 3] };
    let mut add = |l: V3, color: [f64; 3], intensity: f64, softness: f64| {
        let diffuse = intensity * ((n.dot(l) + softness) / (1.0 + softness)).max(0.0);
        let h = V3(v.0 + l.0, v.1 + l.1, v.2 + l.2).unit();
        let k = if h.dot(h) < 0.5 { 0.0 } else { (1.0 - v.dot(h).max(0.0)).clamp(0.0, 1.0).powi(5) };
        let fresnel = DIELECTRIC + (1.0 - DIELECTRIC) * k;
        let [zero, one] = if n.dot(l) > 0.0 { specular(n, v, l, roughness) } else { [0.0; 2] };
        let lobe = one - zero;
        for c in 0..3 {
            out.paint[c] += color[c] * (diffuse * (1.0 - fresnel) * (1.0 - metallic) + intensity * metallic * lobe);
            out.over[c] += color[c] * intensity * (DIELECTRIC * (1.0 - metallic) * lobe + zero);
        }
    };
    match o.lights {
        Some(lights) => {
            for light in lights.iter() {
                let [x, y, z] = light.direction();
                add(V3(x, y, z), light.color, light.intensity, light.softness);
            }
        }
        None => add(legacy, o.light_color, o.light_intensity, o.light_softness),
    }
    let n_v = n.dot(v);
    let reflected = V3(2.0 * n_v * n.0 - v.0, 2.0 * n_v * n.1 - v.1, 2.0 * n_v * n.2 - v.2).unit();
    if let (Ok([scale, bias]), true) = (craft_pbr::try_environment_brdf(n_v as f32, roughness as f32), reflected.dot(reflected) > 0.5) {
        let (scale, bias) = (f64::from(scale), f64::from(bias));
        let radiance = o.environment.light(reflected, roughness);
        for c in 0..3 {
            let e = radiance[c] * o.ambient;
            out.paint[c] += e * metallic * scale;
            out.over[c] += e * (DIELECTRIC * (1.0 - metallic) * scale + bias);
        }
    }
    let finite = |v: [f64; 3]| v.map(|c| if c.is_finite() { c.max(0.0) } else { 0.0 });
    Lit { paint: finite(out.paint), over: finite(out.over) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Environment, EnvironmentSource};
    use craft_geom::{Rect, Shape};

    /// One white light of intensity 1 from `l`, no softness and no ambient (so no environment), in
    /// `material`.
    fn one_light(material: Material) -> Revolve {
        Revolve { ambient: 0.0, light_intensity: 1.0, light_softness: 0.0, light_color: [1.0; 3], lights: None, material, ..Revolve::default() }
    }

    #[test]
    fn a_material_takes_numbers_from_0_to_1_only() {
        for (r, m) in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.25)] {
            assert!(Material::new(r, m).is_some(), "{r} {m}");
        }
        for (r, m) in [(f64::NAN, 0.0), (0.5, f64::INFINITY), (f64::NEG_INFINITY, 0.0), (-0.01, 0.0), (1.01, 0.0), (0.0, -0.5), (0.0, 1.5)] {
            assert_eq!(Material::new(r, m), None, "{r} {m}");
        }
        assert!(Material::DEFAULT.is_default() && Material::default().is_default());
        assert!(!Material::new(0.99, 0.0).is_some_and(Material::is_default));
    }

    /// The paint scale and the screened light split craft-pbr's direct BRDF exactly: for any base
    /// color, `base × paint + over` is craft-pbr's whole result for a dielectric and for a metal.
    #[test]
    fn the_paint_and_its_highlight_add_up_to_the_brdf() {
        let (n, v) = (V3(0.0, 0.0, 1.0), V3(0.3, -0.2, 0.93).unit());
        let l = V3(-0.4, -0.5, 0.77).unit();
        for (roughness, metallic) in [(0.2, 0.0), (0.6, 0.0), (0.2, 1.0), (0.7, 1.0), (1.0, 1.0)] {
            let Some(material) = Material::new(roughness, metallic) else { panic!("{roughness} {metallic}") };
            let lit = lit(&one_light(material), n, v, l);
            for base in [[0.8f32, 0.2, 0.1], [0.1, 0.5, 0.9], [1.0, 1.0, 1.0]] {
                let Ok(brdf) = Brdf::try_new(base, metallic as f32, roughness as f32) else { panic!("material") };
                let brdf = brdf.with_visibility(craft_pbr::Visibility::SmithSeparable);
                let f = |p: V3| [p.0 as f32, p.1 as f32, p.2 as f32];
                let Ok(want) = brdf.try_direct(f(n), f(v), f(l)) else { panic!("brdf") };
                for c in 0..3 {
                    let got = f64::from(base[c]) * lit.paint[c] + lit.over[c];
                    assert!((got - f64::from(want[c])).abs() < 1e-4, "{roughness} {metallic} {base:?} channel {c}: {got} vs {}", want[c]);
                }
            }
        }
    }

    /// Compares the full Appendix B result for metallic 0 and 1. At metallic 0.5 only the specular
    /// term is compared: the diffuse uses dielectric Fresnel regardless of metallic, while the
    /// specular term uses the base-dependent f0 of B.3.4. Softness and ambient are zero, so these
    /// comparisons are exact, including the Fresnel-weighted Lambert term at metallic 0.
    #[test]
    fn specular_matches_the_gltf_formula() {
        let directions = [
            (V3(0.0, 0.0, 1.0), V3(0.3, -0.2, 0.93), V3(-0.4, -0.5, 0.77)),
            (V3(0.2, 0.1, 1.0), V3(-0.2, 0.4, 1.0), V3(0.6, -0.1, 0.8)),
            (V3(-0.1, 0.3, 1.0), V3(0.4, 0.2, 1.0), V3(-0.5, 0.4, 1.0)),
        ];
        let pi = std::f64::consts::PI;
        for roughness in [0.1_f64, 0.5, 0.9] {
            for metallic in [0.0, 0.5, 1.0] {
                for (n, v, l) in directions {
                    let (n, v, l) = (n.unit(), v.unit(), l.unit());
                    let h = V3(v.0 + l.0, v.1 + l.1, v.2 + l.2).unit();
                    let (nl, nv, nh, vh) = (n.dot(l), n.dot(v), n.dot(h), v.dot(h));
                    assert!(nl > 0.3 && nv > 0.3);
                    let a = roughness * roughness;
                    let a2 = a * a;
                    let root = |x: f64| (a2 + (1.0 - a2) * x * x).sqrt();
                    let visibility = 1.0 / ((nl + root(nl)) * (nv + root(nv)));
                    let distribution = a2 / (pi * (nh * nh * (a2 - 1.0) + 1.0).powi(2));
                    let k = (1.0 - vh).powi(5);
                    let material = Material::new(roughness, metallic).unwrap_or_else(|| panic!("material"));
                    let got = lit(&one_light(material), n, v, l);
                    for base in [[0.8, 0.2, 0.1], [0.1, 0.5, 0.9]] {
                        for c in 0..3 {
                            let f0 = 0.04 * (1.0 - metallic) + base[c] * metallic;
                            let fresnel = f0 + (1.0 - f0) * k;
                            let specular = fresnel * distribution * visibility * nl * pi;
                            let diffuse = (1.0 - fresnel) * (1.0 - metallic) * base[c] * nl;
                            let (actual, expected) = if metallic == 0.5 {
                                // Remove the softened Lambert term to isolate base * metallic * lobe + over.
                                let dielectric_f = 0.04 + 0.96 * k;
                                (base[c] * (got.paint[c] - nl * (1.0 - dielectric_f) * (1.0 - metallic)) + got.over[c], specular)
                            } else {
                                (base[c] * got.paint[c] + got.over[c], diffuse + specular)
                            };
                            assert!((actual - expected).abs() < 1e-4, "{roughness} {metallic} {n:?} {v:?} {l:?} channel {c}: {actual} vs {expected}");
                        }
                    }
                }
            }
        }
    }

    /// glTF 2.0's BRDF at normal incidence: with n = v = l, h = n, so the GGX D is 1 / (π α²) for
    /// α = roughness², Fresnel is f0, and a metal reflects its base color while a dielectric
    /// reflects 0.04 of the light over a diffuse 0.96 × (1 − metallic).
    #[test]
    fn at_normal_incidence_a_dielectric_reflects_four_percent_over_its_diffuse_light() {
        let n = V3(0.0, 0.0, 1.0);
        let Some(material) = Material::new(0.5, 0.0) else { panic!("material") };
        let dielectric = lit(&one_light(material), n, n, n);
        let Some(metal) = Material::new(0.5, 1.0) else { panic!("material") };
        let metal = lit(&one_light(metal), n, n, n);
        // The lobe of a white metal is the dielectric's highlight over 0.04.
        let lobe = metal.paint[0];
        assert!(lobe > 0.0, "{metal:?}");
        for c in 0..3 {
            assert!((dielectric.paint[c] - 0.96).abs() < 1e-6, "diffuse {:?}", dielectric.paint);
            assert!((dielectric.over[c] - 0.04 * lobe).abs() < 1e-6, "{dielectric:?} {metal:?}");
            assert!(metal.over[c].abs() < 1e-6, "a metal's highlight is its paint: {metal:?}");
        }
        // D V π at α = 0.25, with V from craft-pbr's visibility, falls as roughness rises.
        let Some(rough) = Material::new(0.9, 1.0) else { panic!("material") };
        assert!(lit(&one_light(rough), n, n, n).paint[0] < lobe);
    }

    #[test]
    fn light_from_behind_the_surface_reflects_no_highlight() {
        let Some(material) = Material::new(0.1, 0.5) else { panic!("material") };
        let lit = lit(&one_light(material), V3(0.0, 0.0, 1.0), V3(0.0, 0.0, 1.0), V3(0.0, 0.0, -1.0));
        assert_eq!(lit.over, [0.0; 3]);
        assert_eq!(lit.paint, [0.0; 3]);
    }

    /// The environment adds light only through Ambient Light: with it, a smooth metal facing the
    /// viewer is lit even with its lights turned away.
    #[test]
    fn ambient_light_reflects_the_studio_environment() {
        let Some(material) = Material::new(0.1, 1.0) else { panic!("material") };
        let o = Revolve { ambient: 1.0, light_intensity: 0.0, material, ..Revolve::default() };
        let n = V3(0.0, 0.0, 1.0);
        let lit = lit(&o, n, n, V3(0.0, 0.0, -1.0));
        assert!(lit.paint.iter().all(|c| *c > 0.0 && c.is_finite()), "{lit:?}");
    }

    /// A smooth metal under ambient light only, facing the viewer in view-space direction `n`, in
    /// environment `source` turned by `rotation` at `intensity`.
    fn reflection(source: EnvironmentSource, rotation: f64, intensity: f64, ambient: f64) -> [f64; 3] {
        let Some(material) = Material::new(0.1, 1.0) else { panic!("material") };
        let Some(environment) = Environment::new(source, rotation, intensity) else { panic!("{source:?} {rotation} {intensity}") };
        let o = Revolve { ambient, light_intensity: 0.0, material, environment, ..Revolve::default() };
        // Turned a little up and to the right, so it reflects a side of the environment.
        lit(&o, V3(0.5, -0.2, 0.8).unit(), V3(0.0, 0.0, 1.0), V3(0.0, 0.0, 1.0)).paint
    }

    /// The source, the rotation and the intensity of the environment each change the light a smooth
    /// metal reflects, in proportion to Ambient Light.
    #[test]
    fn a_metal_reflects_the_chosen_environment() {
        // The metal faces Studio Soft's key light, which a third of a turn takes away.
        let soft = reflection(EnvironmentSource::StudioSoft, 0.0, 1.0, 1.0);
        assert!(soft[0] > 2.0 * reflection(EnvironmentSource::Studio, 0.0, 1.0, 1.0)[0], "{soft:?}");
        assert!(soft[0] > 2.0 * reflection(EnvironmentSource::StudioSoft, 120.0, 1.0, 1.0)[0], "the rotation: {soft:?}");
        for (double, one) in reflection(EnvironmentSource::StudioSoft, 0.0, 2.0, 1.0).iter().zip(soft) {
            assert!((double - 2.0 * one).abs() < 1e-9, "the intensity: {double} against twice {one}");
        }
        assert_eq!(reflection(EnvironmentSource::StudioSoft, 0.0, 0.0, 1.0), [0.0; 3], "no intensity");
        assert_eq!(reflection(EnvironmentSource::StudioSoft, 0.0, 1.0, 0.0), [0.0; 3], "no ambient light");
    }

    /// The default material reflects an environment other than the default, and only that.
    #[test]
    fn the_default_material_reflects_a_chosen_environment() {
        let b = Rect::new(0.0, 0.0, 40.0, 80.0);
        let faces = |o: Revolve| crate::revolve(&square(), b, o).unwrap_or_default();
        let plain = faces(Revolve::default());
        assert!(!plain.is_empty() && plain.iter().all(|f| f.highlight.is_none()));
        assert_eq!(faces(Revolve { environment: Environment::DEFAULT, ..Revolve::default() }), plain);
        for (source, rotation, intensity) in
            [(EnvironmentSource::Night, 0.0, 1.0), (EnvironmentSource::Studio, 30.0, 1.0), (EnvironmentSource::Studio, 0.0, 0.5)]
        {
            let Some(environment) = Environment::new(source, rotation, intensity) else { panic!("{source:?}") };
            let o = Revolve { environment, ..Revolve::default() };
            assert!(o.shades_material());
            let lit = faces(o);
            assert_eq!(lit.len(), plain.len());
            assert!(lit.iter().all(|f| f.highlight.is_some()), "{source:?} {rotation} {intensity}");
            let unshaded = Revolve { shade: false, ..o };
            assert!(!unshaded.shades_material());
            assert_eq!(faces(unshaded), faces(Revolve { shade: false, ..Revolve::default() }));
            let dark = Revolve { ambient: 0.0, ..o };
            assert!(!dark.shades_material());
            assert_eq!(faces(dark), faces(Revolve { ambient: 0.0, ..Revolve::default() }));
        }
        let Some(black) = Environment::new(EnvironmentSource::Night, 0.0, 0.0) else { panic!("night") };
        assert_eq!(faces(Revolve { environment: black, ..Revolve::default() }), plain, "no intensity");
    }

    fn square() -> craft_geom::PathData {
        craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 40.0, 80.0).to_path(0.1))
    }

    /// Revolve's faces with the default material are those of the shading without materials: no
    /// highlight, and craft-pbr is not called.
    #[test]
    fn the_default_material_shades_as_before_and_calls_no_brdf() {
        DIRECT_CALLS.with(|c| c.set(0));
        let faces = crate::revolve(&square(), Rect::new(0.0, 0.0, 40.0, 80.0), Revolve::default()).unwrap_or_default();
        assert!(!faces.is_empty());
        assert!(faces.iter().all(|f| f.highlight.is_none()));
        assert_eq!(DIRECT_CALLS.with(std::cell::Cell::get), 0);
        let Some(material) = Material::new(0.4, 0.3) else { panic!("material") };
        let shaded = crate::revolve(&square(), Rect::new(0.0, 0.0, 40.0, 80.0), Revolve { material, ..Revolve::default() }).unwrap_or_default();
        assert_eq!(shaded.len(), faces.len());
        assert!(shaded.iter().all(|f| f.highlight.is_some()));
        // One evaluation per lit point of each face: its normal and its smooth corners.
        let calls = DIRECT_CALLS.with(std::cell::Cell::get);
        assert!(calls > 0 && calls <= faces.len() * 5, "{calls} for {} faces", faces.len());
        let unshaded =
            crate::revolve(&square(), Rect::new(0.0, 0.0, 40.0, 80.0), Revolve { material, shade: false, ..Revolve::default() }).unwrap_or_default();
        assert!(!unshaded.is_empty() && unshaded.iter().all(|f| f.highlight.is_none()));
    }

    /// Mapped graphics follow each smooth material face's RGB lighting under a white light,
    /// including triangles whose lighting is constant.
    #[test]
    fn a_materials_graphic_light_matches_its_rgb_ramp_under_white_light() {
        let Some(material) = Material::new(0.4, 0.0) else { panic!("material") };
        let faces = crate::revolve(&square(), Rect::new(0.0, 0.0, 40.0, 80.0), one_light(material)).unwrap_or_default();
        let color = [0.2, 0.5, 0.8];
        let mut smooth_faces = 0;
        let mut varying_faces = 0;
        for face in &faces {
            let Some(rgb) = face.rgb_gradient else { continue };
            smooth_faces += 1;
            varying_faces += usize::from(face.gradient.is_some());
            let Some(light) = face.light_gradient else { panic!("a material RGB face must also shade its graphics smoothly") };
            for &point in &face.points {
                let want = rgb.at(point);
                let got = light.at(point);
                let scale = (0..3).map(|c| color[c] * want[c]).fold(0.0, f64::max);
                for c in 0..3 {
                    let error = (color[c] * got[c] - color[c] * want[c]).abs();
                    assert!(error <= 1e-6 * scale, "at {point:?}, channel {c}: {got:?} vs {want:?}");
                }
            }
        }
        assert!(smooth_faces > 0, "the revolved square must have smooth RGB faces");
        assert!(varying_faces > 0, "the graphic lighting must be checked across a varying ramp");
    }

    /// The step from the default material to the nearest others, measured on Revolve's faces: the
    /// largest change of a face's brightness and of its highlight.
    #[test]
    fn the_nearest_materials_to_the_default_change_the_shading_by_a_measured_step() {
        let b = Rect::new(0.0, 0.0, 40.0, 80.0);
        let faces = |material| crate::revolve(&square(), b, Revolve { material, ..Revolve::default() }).unwrap_or_default();
        let base = faces(Material::DEFAULT);
        assert!(!base.is_empty(), "Revolve gives no faces");
        for (r, m) in [(0.99, 0.0), (1.0, 0.01)] {
            let Some(material) = Material::new(r, m) else { panic!("material") };
            let near = faces(material);
            assert_eq!(near.len(), base.len());
            assert!(near.iter().any(|f| f.highlight.is_some()), "{r} {m}: no face has a highlight");
            let brightness = base.iter().zip(&near).map(|(a, b)| (a.brightness - b.brightness).abs()).fold(0.0, f64::max);
            let highlight = near.iter().filter_map(|f| f.highlight).map(|h| h.flat.iter().copied().fold(0.0, f64::max)).fold(0.0, f64::max);
            println!("roughness {r} metallic {m}: brightness changes by at most {brightness:.4}, highlight at most {highlight:.4}");
            assert!(brightness < 0.1 && highlight < 0.1, "{r} {m}: {brightness} {highlight}");
        }
    }
}
