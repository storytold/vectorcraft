//! How a gradient's mix runs on either side of a midpoint off center: in two straight lines, or on
//! one smooth curve.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::spot::prints_source;
use super::{Gradient, GradientMethod, GradientStop, PERCEPTUAL_DEPTH, TintSource, curve_mixes, curve_stops, mix_position};
use crate::Color;

/// How the mix between two stops passes through a midpoint off center (the Gradient panel's
/// Midpoints). A centered midpoint gives the same mix either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum MidpointCurve {
    /// Evenly from the first stop to the midpoint and evenly on to the next stop.
    #[default]
    Straight,
    /// On one curve through the midpoint, without a bend there.
    Smooth,
}

/// Most midpoints off center a gradient mixes on a smooth curve: one with more mixes them all in
/// straight lines, so its curves add at most a few thousand stops.
pub const MAX_SMOOTH_MIDPOINTS: usize = 256;

impl MidpointCurve {
    /// Parse a curve name (`straight`, `smooth`; any case).
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Straight, Self::Smooth].into_iter().find(|c| c.label().eq_ignore_ascii_case(s))
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Straight => "Straight",
            Self::Smooth => "Smooth",
        }
    }
    /// The curve's name in command params (`straight`, `smooth`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Straight => "straight",
            Self::Smooth => "smooth",
        }
    }
    pub fn is_straight(&self) -> bool {
        *self == Self::Straight
    }
    /// How far the mix has gone from stop `a` to stop `b` (0..1; ½ at `a`'s midpoint) at `t`
    /// between them.
    pub fn mix_at(self, a: &GradientStop, b: &GradientStop, t: f32) -> f32 {
        self.shape(a, mix_position(a, b, t))
    }
    /// The mix after stop `a` where the straight lines through its midpoint give `w` (0..1): `w`
    /// for Straight. Smooth, at `u` of the way to the next stop, with `m` the midpoint: `u` to the
    /// power that gives ½ at `m`, or for a midpoint before the center the same curve turned
    /// around, so a mirrored midpoint gives the mirrored mix.
    pub(super) fn shape(self, a: &GradientStop, w: f32) -> f32 {
        if self.is_straight() || w <= 0.0 || w >= 1.0 || w == 0.5 || !a.has_moved_midpoint() {
            return w;
        }
        let (m, w) = (f64::from(a.half_mix()), f64::from(w));
        let u = if w < 0.5 { 2.0 * w * m } else { m + (2.0 * w - 1.0) * (1.0 - m) };
        let half = 0.5f64.ln();
        let v = if m > 0.5 { u.powf(half / m.ln()) } else { 1.0 - (1.0 - u).powf(half / (1.0 - m).ln()) };
        v as f32
    }
    /// The stops between `a` and `b`, as (offset, mix), whose straight mixes follow this one:
    /// none for a centered midpoint, one at a Straight midpoint off center, and for Smooth as many
    /// as keep the mix within half a color level.
    pub fn stops_between(self, a: &GradientStop, b: &GradientStop) -> Vec<(f32, f32)> {
        if !a.has_moved_midpoint() {
            return Vec::new();
        }
        if self.is_straight() || a.offset >= b.offset {
            return vec![(a.half_mix_offset(b), 0.5)];
        }
        let mixes = curve_mixes(&|w| [self.shape(a, w)], PERCEPTUAL_DEPTH);
        curve_stops(a, b, mixes, self).into_iter().map(|(t, v, _)| (t, v)).collect()
    }
}

impl<'de> Deserialize<'de> for MidpointCurve {
    /// A curve name; a file's unknown name or other value reads as Straight.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Name(String),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Name(s) => Self::parse(&s).unwrap_or_default(),
            Raw::Other(_) => Self::Straight,
        })
    }
}

impl GradientStop {
    /// Is the midpoint after this stop off center?
    pub fn has_moved_midpoint(&self) -> bool {
        (self.midpoint - 0.5).abs() > 1e-3
    }

    /// Is it paper white, 0% of any ink?
    fn is_paper(&self) -> bool {
        self.swatch.is_none() && self.color == self.color.tinted(0.0)
    }

    /// Can one stop hold the inks of a mix of this stop and `next`: do they link to one swatch, or
    /// neither to any, or is one of them paper white?
    pub fn shares_ink(&self, next: &GradientStop) -> bool {
        self.swatch == next.swatch || self.is_paper() || next.is_paper()
    }

    /// The source ([`Self::tint_source`]) of the tint `tint` between this stop and `next`, for a stop that
    /// holds the ink of the two ([`Self::shares_ink`]): both are tints mixed from one RGB color, or one is
    /// beside paper white. `None` for any other two stops, beside process plates and for an ink whose own
    /// color is paper white.
    pub fn source_between(&self, next: &GradientStop, tint: f32) -> Option<TintSource> {
        if !self.shares_ink(next) || self.plates.is_some() || next.plates.is_some() {
            return None;
        }
        let linked = || [self, next].into_iter().filter(|s| s.swatch.is_some());
        let ink = linked().find(|s| prints_source(s))?.tint_source()?;
        // An ink that is paper white itself shows no color, whatever its RGB color is. A 0% tint is white too.
        if linked().any(|s| s.tint_source() != Some(ink) || (s.tint > 0.0 && !prints_source(s))) {
            return None;
        }
        if tint < 1.0 {
            return Some(TintSource { shown: ink.tinted(tint), ink });
        }
        // At 100% the ink shows in its own color, which a stop at 100% has. A file can give two such
        // stops of one ink different colors.
        let mut full = [self, next].into_iter().filter(|s| s.swatch.is_some() && s.tint >= 1.0).map(|s| s.color);
        let shown = full.next()?;
        full.all(|color| color == shown).then_some(TintSource { shown, ink })
    }

    /// The stop at `offset` where this stop and `next` mix at `v` (0..1), with a centered
    /// midpoint: its color mixed as `method` does (with `keep_model`, Classic in a color model the
    /// two share, as [`Gradient::sample_keep_model`] mixes them, and with `gray_ink` a gray beside a
    /// CMYK color in inks, as [`Gradient::with_ink_midpoints`] does), and the swatch the two link to,
    /// or one links to beside paper white, at the tint and process plates between theirs. With
    /// `keep_model`, the tint of an ink mixed from an RGB color is mixed from it ([`Self::source_between`]).
    pub(super) fn mixed_with(
        &self,
        next: &GradientStop,
        method: GradientMethod,
        (keep_model, gray_ink): (bool, bool),
        offset: f32,
        v: f32,
    ) -> GradientStop {
        let color: Color = match method {
            _ if self.color == next.color => self.color,
            GradientMethod::Classic if keep_model => {
                let inks = if gray_ink { self.color.lerp_inks(&next.color, v) } else { None };
                inks.unwrap_or_else(|| self.color.lerp_keep_model(&next.color, v))
            }
            m => m.mix(&self.color, &next.color, v),
        };
        let lerp = |a: f32, b: f32| a + (b - a) * v;
        let mut stop = GradientStop { opacity: lerp(self.opacity, next.opacity), ..GradientStop::new(offset, color) };
        if self.shares_ink(next)
            && let Some(swatch) = self.swatch.as_ref().or(next.swatch.as_ref())
        {
            let tint = |s: &GradientStop| if s.swatch.is_some() { s.tint } else { 0.0 };
            stop.swatch = Some(swatch.clone());
            stop.tint = lerp(tint(self), tint(next));
            if self.plates.is_some() || next.plates.is_some() {
                let (a, b) = (self.plates.unwrap_or_default(), next.plates.unwrap_or_default());
                stop.plates = Some(std::array::from_fn(|i| lerp(a[i], b[i])));
            }
            if keep_model
                && method.is_classic()
                && let Some(source) = self.source_between(next, stop.tint)
            {
                (stop.color, stop.tints) = (source.shown, Some(source));
            }
        }
        stop
    }
}

/// How many pairs of neighboring `stops` with room between them have a midpoint off center.
pub(super) fn moved_midpoints(stops: &[GradientStop]) -> usize {
    stops.windows(2).filter(|w| w[0].offset < w[1].offset && w[0].has_moved_midpoint()).count()
}

impl Gradient {
    /// Does a midpoint off center change its mix? The last stop's midpoint isn't used, nor is that
    /// of a stop the next one shares its place with.
    pub fn moves_midpoints(&self) -> bool {
        moved_midpoints(&self.stops) > 0
    }

    /// The curve its midpoints are drawn with: [`Self::midpoints`], but Straight when no midpoint
    /// is off center and when more than [`MAX_SMOOTH_MIDPOINTS`] are. Equal for two gradients
    /// whose settings paint alike.
    pub fn painted_midpoints(&self) -> MidpointCurve {
        if self.midpoints.is_straight() || !(1..=MAX_SMOOTH_MIDPOINTS).contains(&moved_midpoints(&self.stops)) {
            return MidpointCurve::Straight;
        }
        self.midpoints
    }

    /// The gradient with stops of its own in place of its midpoints off center
    /// ([`MidpointCurve::stops_between`]), which its method mixes between with centered midpoints.
    /// A midpoint stays where `keeps` says so of the stops on either side of it. The stops of a
    /// Classic gradient keep a color model the two share ([`Self::sample_keep_model`]), and with
    /// `gray_ink`, for a CMYK document, those between a gray and a CMYK color mix their inks
    /// ([`Self::with_ink_midpoints`]).
    pub fn with_midpoint_stops(&self, gray_ink: bool, keeps: impl Fn(&GradientStop, &GradientStop) -> bool) -> Cow<'_, Gradient> {
        self.midpoint_stops_on(self.painted_midpoints(), (true, gray_ink), keeps)
    }

    /// [`Self::with_midpoint_stops`] with the midpoints on `curve`, a Classic gradient's colors
    /// mixed as [`Self::sample`] shows them unless `keep_model` (and `gray_ink`, as in
    /// [`Self::with_midpoint_stops`]).
    pub(super) fn midpoint_stops_on(
        &self,
        curve: MidpointCurve,
        (keep_model, gray_ink): (bool, bool),
        keeps: impl Fn(&GradientStop, &GradientStop) -> bool,
    ) -> Cow<'_, Gradient> {
        if !self.stops.windows(2).any(|w| w[0].has_moved_midpoint() && !keeps(&w[0], &w[1])) {
            return Cow::Borrowed(self);
        }
        let mut stops = Vec::with_capacity(self.stops.len());
        for (i, s) in self.stops.iter().enumerate() {
            match self.stops.get(i + 1).filter(|n| s.has_moved_midpoint() && !keeps(s, n)) {
                Some(n) => {
                    stops.push(GradientStop { midpoint: 0.5, ..s.clone() });
                    stops.extend(curve.stops_between(s, n).into_iter().map(|(t, v)| s.mixed_with(n, self.method, (keep_model, gray_ink), t, v)));
                }
                None => stops.push(s.clone()),
            }
        }
        Cow::Owned(Gradient { stops, midpoints: curve, ..self.clone() })
    }
}

#[cfg(test)]
mod tests;
