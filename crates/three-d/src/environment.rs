//! The surroundings a 3D surface reflects: one of a few procedural environments, turned about the
//! vertical axis and scaled.
//!
//! The images are craft-pbr's: its small default studio for [`EnvironmentSource::Studio`] and its
//! procedural environments for the others, GGX-prefiltered into six roughness levels. The choice of
//! environments, their ids and the ranges of the rotation and the intensity are VectorCraft's own.

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use craft_pbr::{EnvImage, Environment as Procedural, Limits, PrefilterOptions};

use crate::V3;

/// The width in pixels a procedural environment is drawn at, twice its height.
const WIDTH: u32 = 256;

/// The image an [`Environment`] shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EnvironmentSource {
    /// The gray studio the 3D effects reflect by default.
    #[default]
    Studio,
    StudioSoft,
    StudioContrast,
    Overcast,
    Sunset,
    Warehouse,
    Night,
}

impl EnvironmentSource {
    pub const ALL: [Self; 7] = [Self::Studio, Self::StudioSoft, Self::StudioContrast, Self::Overcast, Self::Sunset, Self::Warehouse, Self::Night];

    pub fn id(self) -> &'static str {
        match self {
            Self::Studio => "studio",
            Self::StudioSoft => "studioSoft",
            Self::StudioContrast => "studioContrast",
            Self::Overcast => "overcast",
            Self::Sunset => "sunset",
            Self::Warehouse => "warehouse",
            Self::Night => "night",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// The environment's image; `None` when it could not be built.
    fn render(self) -> Option<EnvImage> {
        let procedural = match self {
            Self::Studio => return craft_pbr::default_environment().ok(),
            Self::StudioSoft => Procedural::StudioSoft,
            Self::StudioContrast => Procedural::StudioContrast,
            Self::Overcast => Procedural::Overcast,
            Self::Sunset => Procedural::Sunset,
            Self::Warehouse => Procedural::Warehouse,
            Self::Night => Procedural::Night,
        };
        procedural.try_render(WIDTH, &Limits::default()).ok()
    }

    /// The environment prefiltered into its roughness levels, once per process; `None` when it
    /// could not be built.
    fn chain(self) -> Option<&'static [EnvImage]> {
        static CHAINS: [OnceLock<Option<Vec<EnvImage>>>; EnvironmentSource::ALL.len()] = [const { OnceLock::new() }; EnvironmentSource::ALL.len()];
        CHAINS[self as usize]
            .get_or_init(|| craft_pbr::try_prefilter(&self.render()?, &PrefilterOptions::default(), &Limits::default()).ok())
            .as_deref()
            .filter(|c| !c.is_empty())
    }
}

/// One roughness level of an environment as an equirectangular image, top row first, for a renderer
/// that looks a view-space direction `d` (x right, y down, z toward the viewer) up at
/// `u = 0.5 + atan2(d.x, d.z) / 2π` and `v = acos(−d.y) / π`.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentLevel {
    pub width: u32,
    pub height: u32,
    /// Linear radiance.
    pub radiance: Vec<[f32; 3]>,
}

/// The environment a surface reflects: its image, how far it is turned about the page's vertical
/// axis, and how bright it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    source: EnvironmentSource,
    rotation: f64,
    intensity: f64,
}

impl Default for Environment {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Environment {
    /// The gray studio, not turned, at full intensity: what the 3D effects reflected before an
    /// environment could be chosen, and only with a material other than [`crate::Material::DEFAULT`].
    pub const DEFAULT: Self = Self { source: EnvironmentSource::Studio, rotation: 0.0, intensity: 1.0 };

    /// The largest rotation either way, in degrees.
    pub const MAX_ROTATION: f64 = 180.0;
    pub const MAX_INTENSITY: f64 = 2.0;

    /// An environment, or `None` unless `rotation` is −180 to 180 degrees and `intensity` 0 to 2. A
    /// positive rotation turns the environment counterclockwise as seen from above: what is on the
    /// right goes to the back.
    pub fn new(source: EnvironmentSource, rotation: f64, intensity: f64) -> Option<Self> {
        let valid = (-Self::MAX_ROTATION..=Self::MAX_ROTATION).contains(&rotation) && (0.0..=Self::MAX_INTENSITY).contains(&intensity);
        valid.then_some(Self { source, rotation, intensity })
    }

    pub fn source(self) -> EnvironmentSource {
        self.source
    }

    /// Degrees, −180 to 180.
    pub fn rotation(self) -> f64 {
        self.rotation
    }

    /// 0 to 2.
    pub fn intensity(self) -> f64 {
        self.intensity
    }

    /// Is this [`Environment::DEFAULT`]?
    pub fn is_default(self) -> bool {
        self == Self::DEFAULT
    }

    /// The environment's levels from smooth to rough, before its rotation and intensity: a renderer
    /// with the lookup [`EnvironmentLevel`] describes subtracts the rotation from the azimuth
    /// `atan2(d.x, d.z)`. Made once per process for each source; `None` when it could not be built.
    pub fn levels(self) -> Option<&'static [EnvironmentLevel]> {
        static LEVELS: [OnceLock<Option<Vec<EnvironmentLevel>>>; EnvironmentSource::ALL.len()] =
            [const { OnceLock::new() }; EnvironmentSource::ALL.len()];
        let level = |image: &EnvImage| {
            let (width, height) = (image.width(), image.height());
            let radiance = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let azimuth = ((f64::from(x) + 0.5) / f64::from(width) - 0.5) * TAU;
                    let polar = (f64::from(y) + 0.5) / f64::from(height) * PI;
                    let (side, up) = polar.sin_cos();
                    image.sample([(side * azimuth.sin()) as f32, up as f32, (side * azimuth.cos()) as f32]).ok()
                })
                .collect::<Option<_>>()?;
            Some(EnvironmentLevel { width, height, radiance })
        };
        LEVELS[self.source as usize].get_or_init(|| self.source.chain()?.iter().map(level).collect()).as_deref()
    }

    /// The prefiltered radiance in view-space direction `d` (x right, y down, z toward the viewer)
    /// for `roughness`, between the two levels nearest it. The environment's up is the page's up,
    /// and its +X, before the rotation, the page's right. 0 when it could not be built.
    pub(crate) fn light(self, d: V3, roughness: f64) -> [f64; 3] {
        let Some(chain) = self.source.chain() else { return [0.0; 3] };
        let (s, c) = self.rotation.to_radians().sin_cos();
        let dir = [(d.0 * c - d.2 * s) as f32, -d.1 as f32, (d.0 * s + d.2 * c) as f32];
        let at = roughness.clamp(0.0, 1.0) * (chain.len() - 1) as f64;
        let (lo, t) = (at.floor() as usize, at - at.floor());
        let sample = |k: usize| chain.get(k.min(chain.len() - 1)).and_then(|level| level.sample(dir).ok()).map(|c| c.map(f64::from));
        let radiance = match (sample(lo), sample(lo + 1)) {
            (Some(a), Some(b)) => std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t),
            (Some(a), None) => a,
            _ => [0.0; 3],
        };
        radiance.map(|v| v * self.intensity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(source: EnvironmentSource, rotation: f64, intensity: f64) -> Environment {
        Environment::new(source, rotation, intensity).unwrap_or_else(|| panic!("{source:?} {rotation} {intensity}"))
    }

    fn close(a: [f64; 3], b: [f64; 3], what: &str) {
        for (a, b) in a.iter().zip(b) {
            assert!((a - b).abs() <= 1e-3 * b.abs().max(1.0), "{what}: {a} against {b}");
        }
    }

    #[test]
    fn an_environment_takes_known_ids_and_values_in_range() {
        assert_eq!(EnvironmentSource::parse("studio"), Some(EnvironmentSource::Studio));
        assert_eq!(EnvironmentSource::parse("studioSoft"), Some(EnvironmentSource::StudioSoft));
        for id in ["", "Studio", "studio soft", "beach"] {
            assert_eq!(EnvironmentSource::parse(id), None, "{id}");
        }
        for (rotation, intensity) in [(-180.0, 0.0), (180.0, 2.0)] {
            assert!(Environment::new(EnvironmentSource::Night, rotation, intensity).is_some());
        }
        for (rotation, intensity) in [(180.1, 1.0), (-181.0, 1.0), (f64::NAN, 1.0), (0.0, -0.1), (0.0, 2.1), (0.0, f64::INFINITY)] {
            assert_eq!(Environment::new(EnvironmentSource::Night, rotation, intensity), None, "{rotation} {intensity}");
        }
        assert!(environment(EnvironmentSource::Studio, 0.0, 1.0).is_default());
        assert!(!environment(EnvironmentSource::Studio, 1.0, 1.0).is_default());
        assert!(!environment(EnvironmentSource::Studio, 0.0, 0.9).is_default());
        assert!(!environment(EnvironmentSource::StudioSoft, 0.0, 1.0).is_default());
    }

    /// Every environment has light, and no two of them look the same.
    #[test]
    fn each_environment_has_its_own_light() {
        let directions = [V3(1.0, 0.0, 0.0), V3(-1.0, 0.0, 0.0), V3(0.0, -1.0, 0.0), V3(0.0, 1.0, 0.0), V3(0.0, 0.0, 1.0)];
        let light = EnvironmentSource::ALL.map(|s| directions.map(|d| environment(s, 0.0, 1.0).light(d, 0.4)));
        for (i, a) in light.iter().enumerate() {
            assert!(a.iter().flatten().all(|v| v.is_finite() && *v >= 0.0) && a.iter().flatten().any(|v| *v > 0.0), "{i}: {a:?}");
            assert!(light.iter().skip(i + 1).all(|b| a != b), "{i}");
        }
    }

    /// A quarter turn takes the studio's key light from the front right to the back right.
    #[test]
    fn a_rotation_turns_the_environment_counterclockwise_from_above() {
        let source = EnvironmentSource::StudioContrast;
        let (still, turned) = (environment(source, 0.0, 1.0), environment(source, 90.0, 1.0));
        // The key light is 35° from the right toward the viewer and 30° up.
        let (s, c) = 35f64.to_radians().sin_cos();
        let up = -(30f64.to_radians().tan());
        let (front_right, back_right) = (V3(c, up, s).unit(), V3(s, up, -c).unit());
        assert!(still.light(front_right, 0.0)[0] > 10.0 && still.light(back_right, 0.0)[0] < 1.0);
        close(turned.light(back_right, 0.0), still.light(front_right, 0.0), "the key light, turned");
        assert!(turned.light(front_right, 0.0)[0] < 1.0);
        // Up stays up.
        close(turned.light(V3(0.0, -1.0, 0.0), 0.0), still.light(V3(0.0, -1.0, 0.0), 0.0), "the top");
    }

    #[test]
    fn the_intensity_scales_the_light() {
        let d = V3(0.4, -0.3, 0.8).unit();
        let full = environment(EnvironmentSource::Warehouse, 20.0, 1.0).light(d, 0.3);
        assert!(full.iter().any(|v| *v > 0.0));
        assert_eq!(environment(EnvironmentSource::Warehouse, 20.0, 2.0).light(d, 0.3), full.map(|v| v * 2.0));
        assert_eq!(environment(EnvironmentSource::Warehouse, 20.0, 0.0).light(d, 0.3), [0.0; 3]);
    }

    /// The texel a renderer finds for a direction holds the light of that direction.
    #[test]
    fn the_levels_hold_the_light_of_the_directions_they_are_looked_up_by() {
        for source in [EnvironmentSource::Studio, EnvironmentSource::Sunset] {
            let environment = environment(source, 0.0, 1.0);
            let Some(levels) = environment.levels() else { panic!("{source:?}") };
            assert_eq!(levels.len(), 6);
            for (k, level) in levels.iter().enumerate() {
                assert_eq!(level.radiance.len(), (level.width * level.height) as usize);
                for (x, y) in [(0, 0), (level.width / 4, level.height / 2), (level.width / 2, 0), (level.width - 1, level.height - 1)] {
                    let u = (f64::from(x) + 0.5) / f64::from(level.width);
                    let v = (f64::from(y) + 0.5) / f64::from(level.height);
                    // The direction whose azimuth from the front, toward the right, is (u − 0.5) × 360°.
                    let (azimuth, polar) = ((u - 0.5) * TAU, v * PI);
                    let d = V3(polar.sin() * azimuth.sin(), -polar.cos(), polar.sin() * azimuth.cos());
                    let texel = level.radiance[(y * level.width + x) as usize].map(f64::from);
                    close(texel, environment.light(d, k as f64 / 5.0), &format!("{source:?} level {k} at {x}, {y}"));
                }
            }
        }
    }
}
