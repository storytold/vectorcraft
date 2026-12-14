//! Options and sampled colors for the boundary artwork a Repeater copies read.

use std::sync::Arc;

use craft_geom::{Affine, Point};
use serde::{Deserialize, Serialize};

/// The widest or tallest a stored backdrop sample may be in pixels.
pub const BACKDROP_SIDE: usize = 256;

/// Where a copy takes its scale or color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackdropMode {
    #[default]
    None,
    BackdropContent,
}

/// The options shared by layouts that read their boundary artwork.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepeaterBackdrop {
    pub scaling: BackdropMode,
    pub scale_min: f64,
    pub scale_max: f64,
    pub rotate_by_tone: bool,
    pub tone_rotation: f64,
    /// Accumulated grid-axis stretch ratio for tone rotation.
    pub tone_aspect: f64,
    pub colorizer: BackdropMode,
    /// A bounded RGB sampling of the boundary, saved for geometry and export consumers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample: Option<Arc<BackdropSample>>,
}

impl Default for RepeaterBackdrop {
    fn default() -> Self {
        Self {
            scaling: BackdropMode::None,
            scale_min: 20.0,
            scale_max: 100.0,
            rotate_by_tone: false,
            tone_rotation: 45.0,
            tone_aspect: 1.0,
            colorizer: BackdropMode::None,
            sample: None,
        }
    }
}

impl RepeaterBackdrop {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn reads_art(&self) -> bool {
        self.scaling == BackdropMode::BackdropContent || self.rotate_by_tone || self.colorizer == BackdropMode::BackdropContent
    }

    pub(super) fn valid(&self) -> bool {
        self.tone_aspect.is_finite()
            && self.tone_aspect > 0.0
            && self.tone_aspect.recip().is_finite()
            && (0.0..=1000.0).contains(&self.scale_min)
            && (self.scale_min..=1000.0).contains(&self.scale_max)
            && (-360.0..=360.0).contains(&self.tone_rotation)
            && self.sample.as_deref().is_none_or(BackdropSample::valid)
    }

    /// The scale multiplier and rotation in radians for the backdrop's darkness at a cell.
    pub(super) fn modifiers(&self, rgb: [u8; 3]) -> (f64, f64) {
        let lightness =
            vectorcraft_color::blend::MASK_LUM.into_iter().zip(rgb).map(|(weight, channel)| weight * f32::from(channel) / 255.0).sum::<f32>();
        let tone = f64::from((1.0 - lightness).clamp(0.0, 1.0));
        let scale =
            if self.scaling == BackdropMode::BackdropContent { (self.scale_min + (self.scale_max - self.scale_min) * tone) / 100.0 } else { 1.0 };
        let rotation = if self.rotate_by_tone { self.tone_rotation.to_radians() * tone } else { 0.0 };
        (scale, rotation)
    }
}

/// An RGB sample and the mapping from its pixel coordinates to document points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackdropSample {
    width: usize,
    height: usize,
    to_document: Affine,
    pixels: Arc<Vec<[u8; 3]>>,
}

impl BackdropSample {
    pub fn new(width: usize, height: usize, to_document: Affine, pixels: Vec<[u8; 3]>) -> Option<Self> {
        let sample = Self { width, height, to_document, pixels: Arc::new(pixels) };
        sample.valid().then_some(sample)
    }

    fn valid(&self) -> bool {
        (1..=BACKDROP_SIDE).contains(&self.width)
            && (1..=BACKDROP_SIDE).contains(&self.height)
            && self.pixels.len() == self.width * self.height
            && self.to_document.is_finite()
            && self.to_document.inverse().is_finite()
    }

    pub(super) fn transform(&mut self, transform: Affine) -> bool {
        self.to_document = transform * self.to_document;
        self.valid()
    }

    /// Read sRGB at a document point. Outside the sampled rectangle the backdrop is white.
    pub(super) fn color(&self, point: Point) -> [u8; 3] {
        let pixel = self.to_document.inverse() * point;
        if !(pixel.x >= 0.0 && pixel.y >= 0.0 && pixel.x < self.width as f64 && pixel.y < self.height as f64) {
            return [255; 3];
        }
        self.pixels.get(pixel.y as usize * self.width + pixel.x as usize).copied().unwrap_or([255; 3])
    }
}
