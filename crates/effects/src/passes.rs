//! How a list of raster effects divides into drawing passes.
//!
//! One pass draws its shadows and outer glows below the content, then the effects that change the
//! content's pixels, then its inner glows above it. A list whose effects come in another order is
//! drawn in several passes, each around what the passes before it painted, so that every effect
//! works on what the effects listed before it painted.

use craft_geom::Rect;
use vectorcraft_doc::color::BlendMode;

use crate::pixel::{PixelFx, SmartBlurMode};
use crate::raster::RasterFx;

/// The part of a list that one pass can draw, read from its last effect to its first.
#[derive(Clone, Copy)]
enum Tail {
    /// Only effects that paint nothing so far.
    Empty,
    /// Shadows and outer glows.
    Below,
    /// Inner glows.
    Above,
    /// Effects that change pixels, with any inner glows after them. `cuts` when one of these effects
    /// cuts to the silhouette it is given.
    Pixels { cuts: bool },
}

impl Tail {
    /// The part with `fx`, the effect listed before it, or `None` when `fx` needs a pass of its own.
    fn with(self, fx: &RasterFx) -> Option<Self> {
        match fx {
            RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } if *opacity > 0.0 => {
                matches!(self, Self::Empty | Self::Below).then_some(Self::Below)
            }
            RasterFx::InnerGlow { opacity, .. } if *opacity > 0.0 => matches!(self, Self::Empty | Self::Above).then_some(Self::Above),
            RasterFx::DropShadow { .. } | RasterFx::OuterGlow { .. } | RasterFx::InnerGlow { .. } => Some(self),
            RasterFx::GaussianBlur { radius, .. } if *radius <= 0.0 => Some(self),
            RasterFx::Feather { .. } | RasterFx::GaussianBlur { .. } | RasterFx::Pixel(_) | RasterFx::Rasterize(_) => {
                let cuts = match self {
                    Self::Below => return None,
                    Self::Empty => false,
                    Self::Above => true,
                    Self::Pixels { cuts } => cuts,
                };
                if cuts && reshapes(fx) {
                    return None;
                }
                // What a Rasterize on white leaves is its image, whatever the effects before it do.
                let cuts = matches!(fx, RasterFx::Feather { .. }) || (cuts && !matches!(fx, RasterFx::Rasterize(r) if r.white));
                Some(Self::Pixels { cuts })
            }
        }
    }
}

/// Where the last drawing pass of `fx`, raster effects in stack order, starts: the effects from
/// there on draw in one pass around what those before it paint. 0 when one pass draws them all.
/// `painted` when the art before `fx` has the silhouette that other effects painted
/// ([`paints_silhouette`]). An inner glow there follows the alpha of what it falls on, which an inner
/// glow before it can raise, so it is a pass of its own. The caller splits the list at Rasterize
/// boundaries before calling this function.
pub fn last_pass(painted: bool, fx: &[RasterFx]) -> usize {
    let mut tail = Tail::Empty;
    let mut start = 0;
    for (i, fx) in fx.iter().enumerate().rev() {
        match tail.with(fx) {
            Some(with) => tail = with,
            None => {
                start = i + 1;
                break;
            }
        }
    }
    let mut glows = fx.iter().enumerate().skip(start).rev().filter(|(_, fx)| glows_inside(fx)).map(|(i, _)| i);
    match (glows.next(), glows.next()) {
        (Some(last), Some(_)) if fx.get(..last).is_some_and(|before| paints_silhouette(painted, before)) => last,
        _ => start,
    }
}

/// Whether `fx` is an inner glow that shows.
fn glows_inside(fx: &RasterFx) -> bool {
    matches!(fx, RasterFx::InnerGlow { opacity, .. } if *opacity > 0.0)
}

/// Whether `fx` changes the art's silhouette by spreading, fading, or clearing pixels.
fn reshapes(fx: &RasterFx) -> bool {
    match fx {
        RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } => *opacity > 0.0,
        RasterFx::Feather { radius, .. } | RasterFx::GaussianBlur { radius, .. } => *radius > 0.0,
        RasterFx::Pixel(PixelFx::Svg(_) | PixelFx::DeInterlace { .. }) => true,
        // It draws in black and white within the art's coverage.
        RasterFx::Pixel(PixelFx::SmartBlur { mode: SmartBlurMode::EdgeOnly, .. }) => false,
        RasterFx::Pixel(p) => p.outset(Rect::new(0.0, 0.0, 100.0, 100.0)) > 0.0,
        RasterFx::InnerGlow { .. } | RasterFx::Rasterize(_) => false,
    }
}

/// Whether the silhouette that the effects after `fx` cut to is what `fx` painted, not the outline of
/// the art or of a Rasterize image on white. `painted` says the same of the art before `fx`.
pub fn paints_silhouette(painted: bool, fx: &[RasterFx]) -> bool {
    fx.iter().fold(painted, |painted, fx| match fx {
        RasterFx::Rasterize(r) if r.white => false,
        fx => painted || reshapes(fx),
    })
}

/// The effects of `fx` that draw beside the pixels the others make: those after the last effect that
/// changes pixels ([`crate::changes_pixels`]), which takes what the effects before it paint into its
/// pixels. The shadows and glows among them blend with the art behind the object.
pub fn beside_pixels(fx: &[RasterFx]) -> &[RasterFx] {
    let start = fx.iter().rposition(crate::changes_pixels).map_or(0, |i| i + 1);
    fx.get(start..).unwrap_or_default()
}

/// Whether an Inner Glow with a blend mode other than Normal draws beside the pixels and follows
/// a silhouette changed by earlier effects.
pub fn inner_glow_over_soft_paint(fx: &[RasterFx]) -> bool {
    let beside = beside_pixels(fx);
    let start = fx.len() - beside.len();
    let blends = |fx: &RasterFx| matches!(fx, RasterFx::InnerGlow { mode, opacity, .. } if *mode != BlendMode::Normal && *opacity > 0.0);
    beside.iter().rposition(blends).is_some_and(|i| paints_silhouette(false, &fx[..start + i]))
}

/// Whether drawing `fx` draws the art again: for a shadow or an outer glow, and for an inner glow that
/// follows what earlier effects painted.
pub fn draws_art_again(fx: &[RasterFx]) -> bool {
    let mut painted = false;
    fx.iter().any(|fx| {
        let again = fx.is_below() || (painted && glows_inside(fx));
        painted = paints_silhouette(painted, std::slice::from_ref(fx));
        again
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::Effect;
    use crate::raster::RASTERIZE;

    const SHADOW: &str = "stylize.dropShadow";
    const OUTER: &str = "stylize.outerGlow";
    const INNER: &str = "stylize.innerGlow";
    const FEATHER: &str = "stylize.feather";
    const BLUR: &str = "blur.gaussian";
    const SHARPEN: &str = "sharpen.unsharpMask";

    /// The raster effects with these ids and params.
    fn read(list: &[(&str, Value)]) -> Vec<RasterFx> {
        let effect = |(id, params): &(&str, Value)| Effect { id: (*id).into(), params: params.clone(), visible: true };
        let effects: Vec<Effect> = list.iter().map(effect).collect();
        let read = crate::raster_effects_of(&effects, 0);
        assert_eq!(read.len(), list.len(), "every effect is a raster effect: {list:?}");
        read
    }

    /// The raster effects with these ids and their default params.
    fn plain(ids: &[&str]) -> Vec<RasterFx> {
        let list: Vec<_> = ids.iter().map(|id| (*id, json!({}))).collect();
        read(&list)
    }

    #[test]
    fn a_pass_takes_shadows_then_pixel_effects_then_inner_glows() {
        let cases: [(&[&str], usize); _] = [
            (&[], 0),
            (&[SHADOW, OUTER, SHADOW], 0),
            (&[BLUR, SHARPEN], 0),
            (&[FEATHER, SHARPEN, INNER], 1),
            (&[SHARPEN, INNER, INNER], 0),
            // A shadow or glow after an effect that changes pixels, or after an inner glow.
            (&[BLUR, SHADOW], 1),
            (&[FEATHER, OUTER], 1),
            (&[INNER, SHADOW], 1),
            // A pixel effect takes the shadow before it into its pixels.
            (&[SHADOW, BLUR], 1),
            (&[SHADOW, FEATHER], 1),
            (&[SHADOW, INNER], 1),
            (&[INNER, BLUR], 1),
            // What cuts to a silhouette that the effect before it changed.
            (&[BLUR, FEATHER], 1),
            (&[BLUR, INNER], 1),
            (&["video.deinterlace", INNER], 1),
            (&[FEATHER, FEATHER], 1),
            (&[BLUR, SHARPEN, FEATHER], 1),
            // The last pass alone.
            (&[BLUR, SHADOW, BLUR, SHADOW, OUTER], 3),
        ];
        for (ids, start) in cases {
            assert_eq!(last_pass(false, &plain(ids)), start, "{ids:?}");
        }
    }

    #[test]
    fn an_inner_glow_over_another_on_painted_art_is_a_pass_of_its_own() {
        let two = plain(&[INNER, INNER]);
        assert_eq!(last_pass(false, &two), 0, "both follow the outline of the art");
        assert_eq!(last_pass(true, &two), 1);
        let blurred = plain(&[BLUR, INNER, INNER]);
        assert_eq!(last_pass(false, &blurred), 2);
        assert_eq!(last_pass(false, blurred.get(..2).unwrap()), 1);
        // The edges that Smart Blur draws alone stay within the art's own coverage.
        for (mode, start) in [("edgeOnly", 0), ("normal", 2)] {
            let smart = read(&[("blur.smart", json!({"blurMode": mode})), (INNER, json!({})), (INNER, json!({}))]);
            assert_eq!(last_pass(false, &smart), start, "{mode}");
        }
    }

    #[test]
    fn effects_that_paint_nothing_need_no_pass() {
        let clear = |id| (id, json!({"opacity": 0}));
        let still = || (BLUR, json!({"radius": 0}));
        let on = |id| (id, json!({}));
        for list in [
            vec![on(BLUR), clear(SHADOW)],
            vec![clear(SHADOW), on(FEATHER)],
            vec![on(BLUR), clear(INNER)],
            vec![still(), on(SHADOW)],
            vec![on(SHADOW), still(), on(OUTER)],
        ] {
            assert_eq!(last_pass(false, &read(&list)), 0, "{list:?}");
        }
    }

    #[test]
    fn a_rasterize_on_white_gives_the_silhouette_back() {
        let white = || (RASTERIZE, json!({"background": "white"}));
        let clear = || (RASTERIZE, json!({"background": "transparent"}));
        let on = |id| (id, json!({}));
        assert!(paints_silhouette(false, &read(&[on(BLUR)])));
        assert!(paints_silhouette(false, &read(&[on(SHADOW), clear()])));
        assert!(!paints_silhouette(true, &read(&[on(BLUR), white()])));
        assert!(!paints_silhouette(false, &read(&[on(SHARPEN), on(INNER), clear()])));
        assert!(paints_silhouette(true, &[]));
        // Feather after it cuts to the image, so the blur before it needs no pass of its own.
        assert_eq!(last_pass(false, &read(&[on(BLUR), white(), on(FEATHER)])), 0);
        assert_eq!(last_pass(false, &read(&[on(BLUR), clear(), on(FEATHER)])), 1);
    }

    #[test]
    fn effects_after_the_last_pixel_effect_draw_beside_the_pixels() {
        assert_eq!(beside_pixels(&plain(&[SHADOW, BLUR, OUTER, INNER])), plain(&[OUTER, INNER]));
        assert_eq!(beside_pixels(&plain(&[SHADOW, BLUR])), []);
        assert_eq!(beside_pixels(&plain(&[SHADOW, OUTER])), plain(&[SHADOW, OUTER]));
    }

    #[test]
    fn shadows_and_inner_glows_over_painted_art_draw_the_art_again() {
        let cases: [(&[&str], bool); _] = [
            (&[SHADOW], true),
            (&[BLUR, OUTER], true),
            (&[BLUR, INNER], true),
            (&[INNER, BLUR], false),
            (&[SHARPEN, INNER], false),
            (&[BLUR, FEATHER], false),
        ];
        for (ids, again) in cases {
            assert_eq!(draws_art_again(&plain(ids)), again, "{ids:?}");
        }
    }
}
