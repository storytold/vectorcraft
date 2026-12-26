//! AI Enlarge: a small image is enlarged before Image Trace traces it. The engine has no model of its
//! own: the app gives it a [`TraceEnlarger`]. Whatever the enlarging comes to, the image is traced.

use super::{EngineError, Result, tr};

/// What enlarges an image for Image Trace. It is called on the thread that traces.
pub trait TraceEnlarger: Send + Sync {
    /// `image` a whole number of times larger, as straight RGBA. It asks `go_on` now and then, and
    /// stops with [`EnlargeFault::Cancelled`] once that is `false`.
    fn enlarge(&self, image: &tr::Raster, go_on: &(dyn Fn() -> bool + Sync)) -> std::result::Result<tr::Raster, EnlargeFault>;
}

/// Why a [`TraceEnlarger`] gave no larger image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnlargeFault {
    /// The trace was canceled. The only one that ends it: the others trace the image as it is.
    Cancelled,
    /// Nobody is signed in to use it.
    SignedOut,
    /// It could not be done.
    Failed,
    /// It could not be done before, and was not tried again. The trace has no warning for it.
    FailedBefore,
}

/// What AI Enlarge did for one trace that asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnlargeOutcome {
    /// The paths were traced from the enlarged image.
    Used,
    /// The image is larger than AI Enlarge takes ([`tr::ENLARGE_MAX_SIDE`]).
    TooLarge,
    /// The settings trace a photo ([`tr::TraceParams::for_photos`]).
    Photo,
    /// The enlarged image could not be traced with these settings (Flat Logo refuses one that is
    /// not flat art, for example), so the image was traced as it is.
    Refused,
    /// Nobody is signed in to use it.
    SignedOut,
    /// It failed, with this trace or before it.
    Failed,
}

impl EnlargeOutcome {
    /// Its name in the reply of `imageTrace.make` and in the info the Image Trace object keeps.
    pub fn id(self) -> &'static str {
        match self {
            Self::Used => "used",
            Self::TooLarge => "tooLarge",
            Self::Photo => "photo",
            Self::Refused => "refused",
            Self::SignedOut => "signedOut",
            Self::Failed => "failed",
        }
    }

    /// The outcome named `id` ([`Self::id`]).
    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Used, Self::TooLarge, Self::Photo, Self::Refused, Self::SignedOut, Self::Failed].into_iter().find(|o| o.id() == id)
    }
}

/// Why AI Enlarge leaves an image of `size` pixels at its own size with the trace settings `params`
/// (as `imageTrace.make` takes them, complete); `None` when it enlarges it, or when `params` are no
/// trace settings.
pub fn trace_not_enlarged(params: &serde_json::Value, size: (u32, u32)) -> Option<tr::NotEnlarged> {
    serde::Deserialize::deserialize(params).ok().and_then(|params: tr::TraceParams| params.not_enlarged(size))
}

/// The warning of a trace whose image could not be enlarged.
pub const ENLARGE_FAILED: &str = "The picture could not be enlarged, so it was traced at its own size.";

/// The warning of a trace whose enlarged image could not be traced ([`EnlargeOutcome::Refused`]).
pub const ENLARGE_REFUSED: &str = "These settings can't trace the enlarged picture, so it was traced at its own size.";

/// What [`trace_enlarged`] did.
pub(super) struct Enlarged {
    pub outcome: EnlargeOutcome,
    /// The trace's warning of it. A failure before this trace has none.
    pub warning: Option<&'static str>,
    /// The enlarged image's size, the settings it was traced with and its trace.
    pub trace: Option<((u32, u32), tr::TraceParams, tr::TraceResult)>,
}

impl Enlarged {
    fn not(outcome: EnlargeOutcome) -> Self {
        Self { outcome, warning: None, trace: None }
    }
}

/// How many times larger than `small` `large` is, when it is a whole number of at least 2, the same
/// across and down.
fn times_larger(small: (u32, u32), large: (u32, u32)) -> Option<u32> {
    let times = large.0.checked_div(small.0)?;
    let whole = small.0.checked_mul(times) == Some(large.0) && small.1.checked_mul(times) == Some(large.1);
    (whole && times > 1).then_some(times)
}

/// Enlarge `image` with `enlarger` and trace it with `params`, scaled to match. `source` is the size of
/// the picture in the document, which `image` can be a smaller preview of; one too large is not
/// enlarged, whatever the preview's size. Only a cancel is an error: when the image is not enlarged, or
/// the enlarged one cannot be traced, the caller traces it as it is.
pub(super) fn trace_enlarged(
    image: &tr::Raster,
    source: (u32, u32),
    params: &tr::TraceParams,
    enlarger: Option<&dyn TraceEnlarger>,
    max_anchors: usize,
    steps: &(dyn Fn(u64, u64) -> bool + Sync),
) -> Result<Enlarged> {
    let size = (image.width, image.height);
    match params.not_enlarged((size.0.max(source.0), size.1.max(source.1))) {
        Some(tr::NotEnlarged::TooLarge) => return Ok(Enlarged::not(EnlargeOutcome::TooLarge)),
        Some(tr::NotEnlarged::Photo) => return Ok(Enlarged::not(EnlargeOutcome::Photo)),
        None => {}
    }
    let Some(enlarger) = enlarger else { return Ok(Enlarged::not(EnlargeOutcome::SignedOut)) };
    let failed = Enlarged { outcome: EnlargeOutcome::Failed, warning: Some(ENLARGE_FAILED), trace: None };
    let large = match enlarger.enlarge(image, &|| steps(0, 0)) {
        Ok(large) => large,
        Err(EnlargeFault::Cancelled) => return Err(EngineError::Cancelled),
        Err(EnlargeFault::SignedOut) => return Ok(Enlarged::not(EnlargeOutcome::SignedOut)),
        Err(EnlargeFault::Failed) => return Ok(failed),
        Err(EnlargeFault::FailedBefore) => return Ok(Enlarged::not(EnlargeOutcome::Failed)),
    };
    let large_size = (large.width, large.height);
    let Some(times) = times_larger(size, large_size) else { return Ok(failed) };
    let scaled = params.enlarged(times);
    match tr::trace_watched(&large, &scaled, max_anchors, steps) {
        // (The size Flat Logo works at says nothing about the picture the person traced.)
        Ok(res) => {
            let trace = Some((large_size, scaled, tr::TraceResult { worked_at: None, ..res }));
            Ok(Enlarged { outcome: EnlargeOutcome::Used, warning: None, trace })
        }
        Err(tr::TraceError::Cancelled) => Err(EngineError::Cancelled),
        Err(_) => Ok(Enlarged { outcome: EnlargeOutcome::Refused, warning: Some(ENLARGE_REFUSED), trace: None }),
    }
}

#[cfg(test)]
mod tests;
