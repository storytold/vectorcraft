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
    /// Accumulated grid-axis stretch ratio around the copy turn in every layout and the tone turn
    /// in Grid and guide layouts.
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

    /// Whether the backdrop values and any stored sample are within the layout limits.
    pub fn valid(&self) -> bool {
        self.tone_aspect.is_finite()
            && self.tone_aspect > 0.0
            && self.tone_aspect.recip().is_finite()
            && (0.0..=1000.0).contains(&self.scale_min)
            && (self.scale_min..=1000.0).contains(&self.scale_max)
            && (-360.0..=360.0).contains(&self.tone_rotation)
            && self.sample.as_deref().is_none_or(BackdropSample::valid)
    }

    /// The scale multiplier and rotation in degrees for the backdrop's darkness at a cell.
    pub(super) fn modifiers(&self, rgb: [u8; 3]) -> (f64, f64) {
        let tone = f64::from((1.0 - rgb_lightness(rgb)).clamp(0.0, 1.0));
        let scale =
            if self.scaling == BackdropMode::BackdropContent { (self.scale_min + (self.scale_max - self.scale_min) * tone) / 100.0 } else { 1.0 };
        let rotation = if self.rotate_by_tone { self.tone_rotation * tone } else { 0.0 };
        (scale, rotation)
    }
}

pub(super) fn rgb_lightness(rgb: [u8; 3]) -> f32 {
    let lightness = vectorcraft_color::blend::MASK_LUM.into_iter().zip(rgb).map(|(weight, channel)| weight * f32::from(channel) / 255.0).sum::<f32>();
    lightness.clamp(0.0, 1.0)
}

/// An RGB sample and the mapping from its pixel coordinates to document points.
#[derive(Clone, Debug, PartialEq, Serialize)]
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

    /// The bytes that the list of pixels takes.
    pub(crate) fn pixel_bytes(&self) -> usize {
        self.pixels.capacity() * size_of::<[u8; 3]>()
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

    /// Read sRGB at a document point. A point on an edge, within a millionth of a pixel of
    /// rounding, reads the outermost pixel there. Outside the sampled rectangle the backdrop is
    /// white.
    pub(super) fn color(&self, point: Point) -> [u8; 3] {
        const EDGE_SLACK: f64 = 1e-6;
        let pixel = self.to_document.inverse() * point;
        let (w, h) = (self.width as f64 + EDGE_SLACK, self.height as f64 + EDGE_SLACK);
        if !(pixel.x >= -EDGE_SLACK && pixel.y >= -EDGE_SLACK && pixel.x <= w && pixel.y <= h) {
            return [255; 3];
        }
        let x = (pixel.x as usize).min(self.width.saturating_sub(1));
        let y = (pixel.y as usize).min(self.height.saturating_sub(1));
        self.pixels.get(y * self.width + x).copied().unwrap_or([255; 3])
    }
}

impl<'de> Deserialize<'de> for BackdropSample {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            width: usize,
            height: usize,
            to_document: Affine,
            #[serde(deserialize_with = "pixels")]
            pixels: Vec<[u8; 3]>,
        }
        fn pixels<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<[u8; 3]>, D::Error> {
            struct Pixels;
            impl<'de> serde::de::Visitor<'de> for Pixels {
                type Value = Vec<[u8; 3]>;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a bounded RGB sample")
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                    let mut out = Vec::new();
                    while let Some(pixel) = seq.next_element()? {
                        if out.len() == BACKDROP_SIDE * BACKDROP_SIDE {
                            return Err(serde::de::Error::custom("backdrop sample is too large"));
                        }
                        out.push(pixel);
                    }
                    Ok(out)
                }
            }
            d.deserialize_seq(Pixels)
        }
        let w = Wire::deserialize(deserializer)?;
        Self::new(w.width, w.height, w.to_document, w.pixels).ok_or_else(|| serde::de::Error::custom("invalid backdrop sample"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backdrop_sample_read_validates_shape_and_mapping() {
        let sample = BackdropSample::new(1, 1, Affine::IDENTITY, vec![[0; 3]]).unwrap();
        let value = serde_json::to_value(&sample).unwrap();
        assert_eq!(serde_json::from_value::<BackdropSample>(value.clone()).unwrap(), sample);
        for (key, bad) in [
            ("width", serde_json::json!(0)),
            ("height", serde_json::json!(257)),
            ("pixels", serde_json::json!([[0, 0, 0], [1, 1, 1]])),
            ("toDocument", serde_json::json!([0, 0, 0, 0, 0, 0])),
        ] {
            let mut v = value.clone();
            v[key] = bad;
            assert!(serde_json::from_value::<BackdropSample>(v).is_err(), "{key}");
        }
        let mut large = value;
        large["pixels"] = serde_json::json!(vec![[0u8; 3]; BACKDROP_SIDE * BACKDROP_SIDE + 1]);
        let err = serde_json::from_value::<BackdropSample>(large).unwrap_err();
        assert!(err.to_string().contains("backdrop sample is too large"));
        assert!(serde_json::from_str::<RepeaterBackdrop>("{}").unwrap().sample.is_none());
    }

    #[test]
    fn backdrop_limit_stops_reading_the_repeat_kind_immediately() {
        let pixels = "[0,0,0],".repeat(BACKDROP_SIDE * BACKDROP_SIDE + 1);
        let input = format!(r#"{{"type":"repeater","backdrop":{{"sample":{{"width":256,"height":256,"toDocument":[1,0,0,1,0,0],"pixels":[{pixels}?"#);
        let err = serde_json::from_str::<crate::RepeatKind>(&input).unwrap_err();
        assert!(err.to_string().contains("backdrop sample is too large"), "{err}");
    }

    #[test]
    fn the_right_and_bottom_edges_read_the_last_pixels() {
        let sample = BackdropSample::new(2, 2, Affine::IDENTITY, vec![[0; 3], [10; 3], [20; 3], [30; 3]]).unwrap();
        assert_eq!(sample.color(Point::new(2.0, 0.5)), [10; 3], "the right edge");
        assert_eq!(sample.color(Point::new(0.5, 2.0)), [20; 3], "the bottom edge");
        assert_eq!(sample.color(Point::new(2.0, 2.0)), [30; 3], "the corner");
        assert_eq!(sample.color(Point::new(2.001, 0.5)), [255; 3], "outside the sample");
        assert_eq!(sample.color(Point::new(-0.001, 0.5)), [255; 3], "outside the sample");
    }

    #[test]
    fn edges_read_the_last_pixels_through_a_rounding_mapping() {
        // A 1 by 19 pt rectangle sampled as 14 by 256 pixels: the right edge maps back a hair past
        // column 14.
        let (w, h) = (14, 256);
        let mut pixels = vec![[0; 3]; w * h];
        pixels[(h / 2) * w + w - 1] = [10; 3];
        pixels[(h - 1) * w + w / 2] = [20; 3];
        let sample = BackdropSample::new(w, h, Affine::scale_non_uniform(1.0 / 14.0, 19.0 / 256.0), pixels).unwrap();
        assert!((sample.to_document.inverse() * Point::new(1.0, 9.5)).x > 14.0, "the mapping rounds past the edge");
        assert_eq!(sample.color(Point::new(1.0, 9.5)), [10; 3], "the right edge");
        assert_eq!(sample.color(Point::new(0.5, 19.0)), [20; 3], "the bottom edge");
        assert_eq!(sample.color(Point::new(1.01, 9.5)), [255; 3], "outside the sample");
    }
}
