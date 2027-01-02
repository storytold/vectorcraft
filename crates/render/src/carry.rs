//! What the drawing of an operation counts on a thread, carried to another thread that does part of the
//! operation's work ([`vectorcraft_doc::depth::with_deep_stack`]): the counts that an export compares
//! before and after it draws, the most work for a contour gradient, and the images that hold a fallback.

use crate::contour::ContourCounts;
use crate::paint::DecodeState;

/// The counts of this thread that [`carried`] reads and [`Carried::set`] puts on another one.
#[derive(Clone)]
pub struct Carried {
    decodes: DecodeState,
    contours: ContourCounts,
    contour_work: (usize, usize),
    opened_sizes: u64,
    uncut_strokes: u64,
    band_work_fallbacks: u64,
    rasterize_band_fallbacks: u64,
    band_fallback_images: Option<crate::fx::BandFallbackImages>,
}

/// The counts of this thread.
pub fn carried() -> Carried {
    Carried {
        decodes: crate::paint::decode_state(),
        contours: crate::contour::counted_contours(),
        contour_work: crate::contour::work_limits(),
        opened_sizes: crate::encode::opened_sizes(),
        uncut_strokes: crate::addons::halftone::uncut_strokes(),
        band_work_fallbacks: crate::fx::band_work_fallbacks(),
        rasterize_band_fallbacks: crate::fx::rasterize_band_fallbacks(),
        band_fallback_images: crate::fx::band_fallback_images(),
    }
}

impl Carried {
    /// Puts these counts on the calling thread.
    pub fn set(&self) {
        crate::paint::set_decode_state(&self.decodes);
        crate::contour::set_counted_contours(self.contours);
        crate::contour::set_work_limits(self.contour_work);
        crate::encode::set_opened_sizes(self.opened_sizes);
        crate::addons::halftone::restore_uncut_strokes(self.uncut_strokes);
        crate::fx::restore_band_work_fallbacks(self.band_work_fallbacks);
        crate::fx::restore_rasterize_band_fallbacks(self.rasterize_band_fallbacks);
        crate::fx::set_band_fallback_images(self.band_fallback_images.clone());
    }
}

#[cfg(test)]
mod tests {
    use crate::contour::{with_contour_work_limit, work_limits};

    #[test]
    fn a_contour_gradient_gets_no_more_work_on_the_thread_the_work_moves_to() {
        let carried = with_contour_work_limit(1 << 14, super::carried);
        let there = move || {
            carried.set();
            work_limits()
        };
        assert_eq!(std::thread::spawn(there).join().unwrap(), (1 << 14, 1 << 14));
        assert_ne!(work_limits(), (1 << 14, 1 << 14));
    }
}
