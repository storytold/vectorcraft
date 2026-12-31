mod bitmap;
pub(crate) mod bitmap_placement;
mod blend;
mod blur;
mod blur_axis;
mod box_filter;
mod channels_shuffle;
mod curve;
mod directional_blur;
mod directional_warp;
mod distance;
mod dot;
mod emboss;
mod font;
mod gradient_dynamic;
mod gradient_map;
mod grayscale_conversion;
mod hsl;
mod input_color;
mod input_grayscale;
pub(crate) mod input_resize;
mod input_value;
mod levels;
mod normal;
mod output;
mod pattern_map;
mod pixel_processor;
mod sharpen;
mod svg;
mod text;
mod transformation;
mod uniform;
mod value_processor;
mod warp;

mod catalog;
mod direction;

pub(crate) use catalog::defs;
use direction::direction;

pub const ATOMIC: &str = "Atomic nodes";
pub const GRAPH_ITEMS: &str = "Graph items";

pub use bitmap::{bitmap_image, bitmap_image_with_cancel};
pub use bitmap_placement::BitmapPlacement;
pub use blend::{blend_crop, blend_selected_input, blend_with_opacity};
use blur_axis::BlurAxis;
pub use font::text_with_font;
#[cfg(test)]
pub(crate) use levels::levels_fn;
pub use output::EXPORT_FORMAT_CODES;
pub use text::BUILTIN_STROKE_FONT;

/// Map unit interval endpoints to the first and last texel centers before addressing the lookup.
pub(crate) fn lookup_coordinate(value: f32, width: f32, repeat: bool) -> f32 {
    let driver = if repeat && value.is_finite() { value } else { value.clamp(0.0, 1.0) };
    driver * ((width - 1.0) / width) + 0.5 / width
}
