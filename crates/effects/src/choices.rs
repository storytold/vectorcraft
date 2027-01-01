//! The words that an effect reads for a parameter with a list of choices. An effect draws with its
//! default for any other word, so a file that holds one still opens. The commands that apply and edit
//! effects refuse one ([`choice_words`]).

use serde_json::Value;

use crate::addons::{halftone::HALFTONE, path};
use crate::pixel;

/// The words of one parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceWords {
    /// The words the effect's description names, in the order of its dialog.
    pub words: Vec<&'static str>,
    /// Other words that the effect reads as one of [`ChoiceWords::words`].
    also: &'static [&'static str],
    /// Whether the effect reads its words in any letter case.
    any_case: bool,
}

impl ChoiceWords {
    /// Does the effect read `v` as one of its choices?
    pub fn takes(&self, v: &Value) -> bool {
        let Some(given) = v.as_str() else { return false };
        self.words.iter().chain(self.also).any(|word| if self.any_case { word.eq_ignore_ascii_case(given) } else { *word == given })
    }
}

/// The words that built-in effect `effect` reads for its parameter `key`. `None` when that is no list
/// of choices, and for the parameters whose words the commands check by themselves: those of the 3D
/// effects, Vector Bevel and Crop Marks, the `style` and `screening` of Vector Halftone, the
/// `stackOrder` of Transform, the `channel` of Levels and Curves, and the blend modes.
pub fn choice_words(effect: &str, key: &str) -> Option<ChoiceWords> {
    let any_case = |words: &[&'static str], also| Some(ChoiceWords { words: words.to_vec(), also, any_case: true });
    let menu =
        |table: &[(&str, &'static str)], also| Some(ChoiceWords { words: table.iter().map(|(_, word)| *word).collect(), also, any_case: true });
    let exact = |words: &[&'static str]| Some(ChoiceWords { words: words.to_vec(), also: &[], any_case: false });
    match (effect, key) {
        ("path.offsetPath", "joins") => any_case(&["miter", "round", "bevel"], &[]),
        ("distort.roughen" | "distort.zigZag", "points") => any_case(&["smooth", "corner"], &[]),
        ("stylize.dropShadow", "shade") => any_case(&["color", "darkness"], &[]),
        ("stylize.innerGlow", "source") => any_case(&["center", "edge"], &[]),
        (_, "orientation") if effect.starts_with("warp.") => any_case(&["horizontal", "vertical"], &[]),
        (crate::RASTERIZE, "colorModel") => any_case(&["document", "grayscale", "bitmap"], &["gray"]),
        (crate::RASTERIZE, "background") => any_case(&["white", "transparent"], &[]),
        (crate::RASTERIZE, "antiAlias") => any_case(&["none", "art", "type"], &[]),
        (HALFTONE, "shape") => {
            any_case(&["circle", "ellipse", "square", "diamond", "line", "euclidean", "elliptical", "merging"], &["round", "dot", "lines"])
        }
        (HALFTONE, "mode") => any_case(&["mono", "cmyk"], &[]),
        ("blur.radial", "method") => any_case(&["spin", "zoom"], &[]),
        ("blur.radial", "quality") => any_case(&["draft", "good", "best"], &[]),
        ("blur.smart", "quality") => any_case(&["low", "medium", "high"], &[]),
        ("blur.smart", "blurMode") => menu(&pixel::SMART_BLUR_MODES, &[]),
        ("brushStrokes.sprayedStrokes" | "sketch.graphicPen", "strokeDirection") => menu(&pixel::STROKE_DIRECTIONS, &[]),
        // An effect whose image is missing draws a built-in texture, so `loaded` is taken without one.
        ("distort.glass", "texture") => menu(&pixel::GLASS_TEXTURES_LOADED, &[]),
        ("texture.texturizer" | "artistic.roughPastels", "texture") => menu(&pixel::TEXTURES_LOADED, &[]),
        ("artistic.underpainting" | "sketch.conteCrayon", "texture") => menu(&pixel::TEXTURES, &[]),
        (
            "sketch.basRelief" | "sketch.plaster" | "texture.texturizer" | "artistic.underpainting" | "artistic.roughPastels" | "sketch.conteCrayon",
            "lightDirection",
        ) => menu(&pixel::LIGHT_DIRECTIONS, &[]),
        ("pixelate.mezzotint", "type") => menu(&pixel::MEZZOTINT_TYPES, &[]),
        ("artistic.paintDaubs", "brushType") => menu(&pixel::PAINT_DAUB_BRUSH_TYPES, &["wideRough", "hue"]),
        ("sketch.halftonePattern", "patternType") => menu(&pixel::HALFTONE_TYPES, &[]),
        ("texture.grain", "grainType") => menu(&pixel::GRAIN_TYPES, &[]),
        ("video.deinterlace", "eliminate") => any_case(&["odd", "even"], &[]),
        ("video.deinterlace", "create") => any_case(&["duplication", "interpolation"], &[]),
        (path::ADD_ANCHORS, "target") => exact(&["all", "curved", "straight"]),
        (path::ADD_ANCHORS, "spacing") => exact(&["count", "distance"]),
        (path::EXTEND, "startShape" | "endShape") => exact(&["straight", "arc"]),
        (path::CLOSE, "mode") => exact(&["straight", "smooth"]),
        (path::RETRACT, "handles") => exact(&["all", "shorter"]),
        (path::SPLIT, "anchors") => exact(&["corner", "smooth", "both"]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_choice_is_read_as_its_effect_reads_it() {
        let takes = |effect: &str, key: &str, v: Value| choice_words(effect, key).map(|words| words.takes(&v));
        assert_eq!(takes("path.offsetPath", "joins", json!("Round")), Some(true));
        for unknown in [json!("rounded"), json!(""), json!(null), json!(["round"]), json!(1)] {
            assert_eq!(takes("path.offsetPath", "joins", unknown.clone()), Some(false), "{unknown}");
        }
        assert_eq!(takes("warp.arc", "orientation", json!("vertical")), Some(true));
        assert_eq!(takes("artistic.paintDaubs", "brushType", json!("wideRough")), Some(true));
        assert_eq!(takes("distort.glass", "texture", json!("loaded")), Some(true));
        // The path effects read their words in lower case only.
        assert_eq!(takes(path::CLOSE, "mode", json!("smooth")), Some(true));
        assert_eq!(takes(path::CLOSE, "mode", json!("Smooth")), Some(false));
        assert_eq!(takes("path.offsetPath", "offset", json!("round")), None);
    }
}
