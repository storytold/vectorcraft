//! The canvas a document draws on: a standard canvas, whose coordinates stay within
//! [`MAX_COORD`] of the origin, or an infinite canvas, whose coordinates reach
//! [`MAX_COORD_INFINITE`] and whose view zooms further in and out.
//!
//! Coordinates are absolute `f64` points, so an infinite canvas still has an end: at
//! [`MAX_COORD_INFINITE`] (about 350 km) an `f64` resolves about 1e-7 pt, which keeps
//! [`ZOOM_INFINITE`]'s largest zoom free of visible jumps anywhere on the canvas.

use serde::{Deserialize, Deserializer, Serialize};

use crate::MAX_COORD;

/// Coordinates of an infinite canvas stay within this distance of the origin (points): about
/// 350 km.
pub const MAX_COORD_INFINITE: f64 = 1.0e9;

/// The zoom range of a standard canvas, as factors: 3.13% to 64,000%.
pub const ZOOM_STANDARD: (f64, f64) = (0.0313, 640.0);

/// The zoom range of a Large Canvas standard document, as factors: 0.313% to 64,000%.
pub const ZOOM_LARGE: (f64, f64) = (0.00313, 640.0);

/// The zoom range of an infinite canvas, as factors: 0.0001% (a view about 2,000 px wide then
/// shows the whole canvas) to 10,000,000% (neighboring coordinates at the edge of the canvas are
/// then about 0.012 px apart on screen).
pub const ZOOM_INFINITE: (f64, f64) = (1.0e-6, 1.0e5);

thread_local! {
    /// The coordinate limit [`coord_limit`] gives: set by a [`CoordLimit`] while the app works on a
    /// document, [`MAX_COORD`] otherwise.
    static COORD_LIMIT: std::cell::Cell<f64> = const { std::cell::Cell::new(MAX_COORD) };
}

/// The coordinate limit for checks made without the document at hand (a tool's geometry, a
/// command's parameters): the limit of the document the app is working on
/// ([`CanvasKind::coord_limit`], set by [`CoordLimit`]), else a standard canvas's.
pub fn coord_limit() -> f64 {
    COORD_LIMIT.with(std::cell::Cell::get)
}

/// Sets [`coord_limit`] on this thread, for work that [`crate::depth::with_deep_stack`] hands to
/// another thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_coord_limit(limit: f64) {
    COORD_LIMIT.set(limit);
}

/// Sets [`coord_limit`] on this thread while it lives, and puts the limit before it back when
/// dropped, on an early return or a panic as well.
#[must_use = "the limit applies only while the guard lives"]
pub struct CoordLimit {
    before: f64,
    /// Keeps the guard on its thread: dropped on another, it would change that thread's limit.
    _thread: std::marker::PhantomData<*const ()>,
}

impl CoordLimit {
    /// [`coord_limit`] is `limit` until the guard is dropped.
    pub fn set(limit: f64) -> Self {
        Self { before: COORD_LIMIT.with(|c| c.replace(limit)), _thread: std::marker::PhantomData }
    }
}

impl Drop for CoordLimit {
    fn drop(&mut self) {
        COORD_LIMIT.with(|c| c.set(self.before));
    }
}

/// The kind of canvas a document draws on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CanvasKind {
    /// Coordinates within [`MAX_COORD`]; zoom in [`ZOOM_STANDARD`]. Every document made before
    /// infinite canvases existed is one.
    #[default]
    Standard,
    /// Coordinates within [`MAX_COORD_INFINITE`]; zoom in [`ZOOM_INFINITE`].
    Infinite,
}

impl<'de> Deserialize<'de> for CanvasKind {
    /// A value other than `"standard"` or `"infinite"` reads as a standard canvas, so a damaged
    /// file still opens.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(v.as_str().and_then(Self::from_key).unwrap_or_default())
    }
}

impl CanvasKind {
    /// The name commands and files use: `"standard"` or `"infinite"`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Infinite => "infinite",
        }
    }

    /// The kind `key` names, or `None` for any other text.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "standard" => Some(Self::Standard),
            "infinite" => Some(Self::Infinite),
            _ => None,
        }
    }

    /// Is this an infinite canvas?
    pub fn is_infinite(self) -> bool {
        self == Self::Infinite
    }

    /// Is this a standard canvas? (By reference, for `skip_serializing_if`.)
    pub fn is_standard(&self) -> bool {
        *self == Self::Standard
    }

    /// How far from the origin coordinates may lie (points).
    pub fn coord_limit(self) -> f64 {
        match self {
            Self::Standard => MAX_COORD,
            Self::Infinite => MAX_COORD_INFINITE,
        }
    }

    /// The smallest and the largest zoom, as factors.
    pub fn zoom_range(self) -> (f64, f64) {
        match self {
            Self::Standard => ZOOM_STANDARD,
            Self::Infinite => ZOOM_INFINITE,
        }
    }

    /// The smallest and the largest zoom, as factors, accounting for Large Canvas mode on a
    /// standard canvas. An infinite canvas always uses [`ZOOM_INFINITE`].
    pub fn zoom_range_for(self, large: bool) -> (f64, f64) {
        match self {
            Self::Standard if large => ZOOM_LARGE,
            Self::Standard => ZOOM_STANDARD,
            Self::Infinite => ZOOM_INFINITE,
        }
    }

    /// `zoom` within [`Self::zoom_range`]; a zoom that is not a number becomes 1.
    pub fn clamp_zoom(self, zoom: f64) -> f64 {
        let (lo, hi) = self.zoom_range();
        if zoom.is_finite() { zoom.clamp(lo, hi) } else { 1.0 }
    }

    /// `zoom` within [`Self::zoom_range_for`]; a zoom that is not a number becomes 1.
    pub fn clamp_zoom_for(self, zoom: f64, large: bool) -> f64 {
        let (lo, hi) = self.zoom_range_for(large);
        if zoom.is_finite() { zoom.clamp(lo, hi) } else { 1.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_name_the_kinds_and_other_values_read_as_standard() {
        assert_eq!(CanvasKind::from_key("infinite"), Some(CanvasKind::Infinite));
        assert_eq!(CanvasKind::from_key("standard"), Some(CanvasKind::Standard));
        assert_eq!(CanvasKind::from_key("Infinite"), None);
        assert_eq!(serde_json::to_value(CanvasKind::Infinite).ok(), Some(serde_json::json!("infinite")));
        let read = |json: &str| serde_json::from_str::<CanvasKind>(json).ok();
        assert_eq!(read("\"infinite\""), Some(CanvasKind::Infinite));
        assert_eq!(read("\"spiral\""), Some(CanvasKind::Standard));
        assert_eq!(read("7"), Some(CanvasKind::Standard));
    }

    #[test]
    fn an_infinite_canvas_reaches_further_and_zooms_further() {
        assert_eq!(CanvasKind::Standard.coord_limit(), MAX_COORD);
        assert!(CanvasKind::Infinite.coord_limit() > MAX_COORD);
        let (lo, hi) = CanvasKind::Infinite.zoom_range();
        assert!(lo < ZOOM_STANDARD.0 && hi > ZOOM_STANDARD.1);
        assert_eq!(CanvasKind::Standard.clamp_zoom(1e4), ZOOM_STANDARD.1);
        assert_eq!(CanvasKind::Infinite.clamp_zoom(1e4), 1e4);
        assert_eq!(CanvasKind::Infinite.clamp_zoom(1e-9), ZOOM_INFINITE.0);
        assert_eq!(CanvasKind::Infinite.clamp_zoom(f64::NAN), 1.0);
        // At the largest zoom, neighboring coordinates at the canvas's edge stay under 0.05 px apart.
        assert!(MAX_COORD_INFINITE * f64::EPSILON * ZOOM_INFINITE.1 < 0.05);
    }

    #[test]
    fn the_limit_guard_puts_the_limit_before_it_back() {
        assert_eq!(coord_limit(), MAX_COORD);
        {
            let _outer = CoordLimit::set(MAX_COORD_INFINITE);
            assert_eq!(coord_limit(), MAX_COORD_INFINITE);
            {
                let _inner = CoordLimit::set(MAX_COORD);
                assert_eq!(coord_limit(), MAX_COORD);
            }
            assert_eq!(coord_limit(), MAX_COORD_INFINITE, "the inner guard restores the outer limit");
        }
        assert_eq!(coord_limit(), MAX_COORD);
        let unwound = std::panic::catch_unwind(|| {
            let _limit = CoordLimit::set(MAX_COORD_INFINITE);
            panic!("unwinds");
        });
        assert!(unwound.is_err());
        assert_eq!(coord_limit(), MAX_COORD, "a panic restores the limit too");
    }
}
