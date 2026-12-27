//! Object › Path › Smooth's slider: the strip of Simplify's slider (`simplify_slider::Strip`)
//! with a vertical move grip to reposition it on the canvas, Auto-Smooth, minimum/maximum
//! smoothing endpoint icons, a slider from `0` (untouched) to `100` (maximum smoothing), a
//! percentage readout, and a Close button. While it is open the canvas previews
//! `object.path.smooth {level}`; Enter, Close, or a click outside the strip keeps the result as
//! one undo step (or none when unchanged at `0`), and Escape puts the paths back. It opens at `0`
//! so paths stay untouched until the user moves the slider or clicks Auto-Smooth.

use serde_json::Value;

use super::simplify_slider::{self, StripKind};
use crate::VectorcraftApp;

/// Opens the Smooth slider at `0` (untouched).
pub fn open(app: &mut VectorcraftApp) {
    simplify_slider::open(app, StripKind::Smooth);
}

/// Whether the Smooth slider is open.
pub fn showing(app: &VectorcraftApp) -> bool {
    simplify_slider::showing_of(app, StripKind::Smooth)
}

/// Auto-Smooth (`ui.smoothAuto`): the open slider moves to the level `object.path.smooth {auto:
/// true}` picks, and the canvas previews it → {level}.
pub fn auto(app: &mut VectorcraftApp) -> Result<Value, String> {
    simplify_slider::auto_of(app, StripKind::Smooth)
}
