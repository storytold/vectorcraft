//! What the dialogs and panels of this crate use of the app's `screen_color`.

use vectorcraft_color::Color;
use vectorcraft_color::cms::Cms;

/// The color a display sRGB value stands for in `cms`'s working RGB space: it shows as that sRGB
/// value. Components outside 0 to 1 are clamped, and a component that is not a number reads as 0.
pub fn sampled(cms: &Cms, srgb: [f32; 3]) -> Color {
    let [r, g, b] = cms.srgb_to_rgb(srgb.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }));
    Color::rgb(r, g, b)
}
