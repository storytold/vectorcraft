//! Integration tests: one test binary for the crate, one module per area.
// Unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod conic;
mod contour;
mod dash_align;
mod diamond;
mod envelope_ink;
mod golden;
mod gradient_alpha;
mod radial_focal;
mod spread;
mod stroke_geometry;
