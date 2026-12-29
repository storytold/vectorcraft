//! The midpoints of the gradients the legacy `.ai` writer ([`crate::legacy_ai`]) and the editing
//! data writer ([`crate::ai_editing`]) write: a gradient of the format mixes its colors along a
//! smooth curve through a midpoint off center.

use std::borrow::Cow;

use vectorcraft_color::gradient::RunColors;
use vectorcraft_color::{Gradient, GradientStop};
use vectorcraft_doc::Document;

use crate::import::MAX_GRADIENT_STOPS;

/// `g`, a classic gradient, with the midpoints the format draws as `g` does: as it is when they are
/// drawn Smooth or none is off center. A midpoint drawn Straight becomes a stop of its own. One
/// between a spot ink of `doc` and another ink stays a midpoint, since a stop holds one spot ink
/// alone, and so does one between two stops at the same place, which draws nothing. All of them stay
/// midpoints when the stops would be more than the `.ai` reader reads, so `g` keeps every stop it
/// has. One that repeats or reflects is as it is too: the stops added to each run would count
/// against the ones it may have, so its runs are written out first ([`written_runs`]).
/// [`rounds_midpoints`] tells of a gradient that the midpoints left change. `on_screen` is whether the
/// canvas mixes `g` in screen colors also in a CMYK document, as in the art of an opacity mask.
pub(crate) fn written_midpoints<'a>(g: &'a Gradient, doc: &Document, on_screen: bool) -> Cow<'a, Gradient> {
    if g.is_spread() || !g.painted_midpoints().is_straight() {
        return Cow::Borrowed(g);
    }
    let spot = |s: &GradientStop| s.swatch.as_deref().and_then(|n| doc.swatch(n)).is_some_and(|w| w.spot);
    let gray_ink = written_run_colors(doc, on_screen) == RunColors::Inks;
    match g.with_midpoint_stops(gray_ink, |a, b| a.offset >= b.offset || (!a.shares_ink(b) && (spot(a) || spot(b)))) {
        Cow::Owned(written) if written.stops.len() > MAX_GRADIENT_STOPS => Cow::Borrowed(g),
        written => written,
    }
}

/// The colors of the stops that the runs of a gradient get on the curves of its midpoints: the canvas of a CMYK
/// document mixes a gray and a CMYK color in inks, unless it mixes in screen colors (`on_screen`, as in
/// [`written_midpoints`]).
pub(crate) fn written_run_colors(doc: &Document, on_screen: bool) -> RunColors {
    if doc.color_mode == vectorcraft_doc::ColorMode::Cmyk && !on_screen { RunColors::Inks } else { RunColors::Model }
}

/// The runs of `g`, a classic gradient, written out as the `.ai` reader's stops allow
/// ([`Gradient::unrolled_in`]), with their [`written_midpoints`].
pub(crate) fn written_runs<'a>(g: &'a Gradient, doc: &Document, on_screen: bool) -> Cow<'a, Gradient> {
    match g.unrolled_in(MAX_GRADIENT_STOPS, written_run_colors(doc, on_screen)) {
        Cow::Borrowed(g) => written_midpoints(g, doc, on_screen),
        Cow::Owned(runs) => Cow::Owned(written_midpoints(&runs, doc, on_screen).into_owned()),
    }
}

/// Does the format draw `g` with a smooth curve where `g` mixes in straight lines, once it has
/// [`written_midpoints`]?
pub(crate) fn rounds_midpoints(g: &Gradient) -> bool {
    g.painted_midpoints().is_straight() && g.moves_midpoints()
}
