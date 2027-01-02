//! Translate VectorCraft's drawing operations to the shared metafile writers (EMF, WMF) and to
//! the PICT writer.
use craft_geom::{FillRule, Rect};
use craft_metafile::{
    Cap, Join,
    write::{self, Dash, Op, Pen},
};
use vectorcraft_doc::{LineCap, LineJoin};

use crate::{Kind, scene};

/// The warning for open paths that Document Setup leaves unfilled and that have no stroke.
pub(crate) const UNPAINTED: &str = "open paths left without a fill or stroke are not written to metafiles";
/// The warning for inversions past what one WMF record holds
/// ([`write::Wmf::oversized_inversions`]).
pub(crate) const OVERSIZED_INVERSIONS: &str =
    "WMF inverted shapes with more than 65,535 points in one outline or 2,000,000 points in all were left out";
/// The warning for an outline with more points than a PICT polygon holds ([`crate::pict::Pict::thinned_fills`]).
pub(crate) const THINNED_OUTLINES: &str = "outlines with more than 8,187 points are written with fewer points";
/// The warning for a non-zero fill that a PICT holds as an even-odd one ([`crate::pict::Pict::unresolved_fills`]).
pub(crate) const UNRESOLVED_FILLS: &str = "non-zero fills too complex to resolve are written even-odd, which may leave overlaps unfilled";
/// The warning for a PICT fill that cannot be cut to the frame and reaches beyond the coordinate range.
pub(crate) const UNCUT_FILLS: &str = "fills too complex to cut to the artboard that reach far outside it may be written distorted";

/// The device units a point in a picture of `region`, as its writer calculates them. The points of a path are
/// rounded to these units.
pub(crate) fn units_per_point(region: Rect, kind: Kind) -> f64 {
    match kind {
        // 0.01 mm.
        Kind::Emf => 2540.0 / 72.0,
        // 1440 units an inch, or as many as keep the longer side within 16 bits.
        Kind::Wmf => (f64::from(i16::MAX) / (region.width().max(region.height()) / 72.0)).floor().clamp(1.0, 1440.0) / 72.0,
        Kind::Pict => crate::pict::units_per_point(region.width().round(), region.height().round()),
    }
}

/// The largest coordinate in device units that the writer of `kind` gives a point of a path: it limits each
/// one to that. Infinite for a PICT, whose art is cut to the frame first.
pub(crate) fn most_units(kind: Kind) -> f64 {
    match kind {
        Kind::Emf => 1e9,
        Kind::Wmf => f64::from(i16::MAX),
        Kind::Pict => f64::INFINITY,
    }
}

pub(crate) fn write(ops: Vec<scene::Op>, region: Rect, kind: Kind, title: &str, warnings: &mut Vec<String>) -> Result<Vec<u8>, String> {
    if ops.iter().any(|op| matches!(op, scene::Op::Unpainted { .. })) {
        warnings.push(UNPAINTED.into());
    }
    let invalid = || "the export region is empty".to_string();
    let mut note = |lost: bool, warning: &str| {
        if lost && !warnings.iter().any(|w| w == warning) {
            warnings.push(warning.to_string());
        }
    };
    match kind {
        Kind::Pict => {
            let out = crate::pict::write(&ops, region)?;
            note(out.translucent_images, "PICT has no transparency: images are written over white");
            note(out.turned_images, "PICT turns images only by quarter turns: other turns and skews are written upright, filling their bounds");
            note(out.coarsened_fills, "fills with more points than one polygon holds are written with their curves flattened more coarsely");
            note(out.split_fills, "fills with more than 8,189 points are written as several polygons, which may fill their holes");
            note(out.thinned_fills, THINNED_OUTLINES);
            note(out.unresolved_fills, UNRESOLVED_FILLS);
            note(out.uncut_fills, UNCUT_FILLS);
            Ok(out.bytes)
        }
        Kind::Emf => {
            let ops: Vec<_> = ops.into_iter().filter_map(|op| convert(op, kind)).collect();
            write::emf(&ops, region, "VectorCraft", title).ok_or_else(invalid)
        }
        Kind::Wmf => {
            let ops: Vec<_> = ops.into_iter().filter_map(|op| convert(op, kind)).collect();
            let out = write::wmf(&ops, region).ok_or_else(invalid)?;
            for (lost, warning) in [
                (out.translucent_images, "WMF has no transparency: images are written over white"),
                (out.turned_images, "WMF can't rotate or skew images: they are written upright, filling their bounds"),
                (out.clips_ignored, "clipping masks are not applied: the art they clip is written whole"),
                (out.oversized_images, "WMF images with a side over 32,767 pixels were left out"),
                (out.oversized_inversions, OVERSIZED_INVERSIONS),
            ] {
                note(lost, warning);
            }
            Ok(out.bytes)
        }
    }
}

/// `op` for the shared writers; `None` for one they have no operation for, and for a clip of a WMF, which the
/// scene has given a warning for where it cuts art.
fn convert(op: scene::Op, kind: Kind) -> Option<Op> {
    Some(match op {
        scene::Op::Unpainted { .. } => return None,
        scene::Op::Clip { .. } | scene::Op::Unclip if kind == Kind::Wmf => return None,
        scene::Op::Fill { path, rule, rgb, .. } => Op::Fill { path, even_odd: rule == FillRule::EvenOdd, rgb },
        scene::Op::Invert { path, rule } => Op::Invert { path, even_odd: rule == FillRule::EvenOdd },
        scene::Op::Stroke { mut path, pen } => {
            let dash = pen.dash.and_then(|dash| {
                let native = Dash { pattern: dash.pattern.clone(), offset: dash.offset };
                if kind == Kind::Emf && native.emf_pen_draws() {
                    Some(native)
                } else {
                    // Keep VectorCraft's own dash placement for strokes that cannot use an
                    // EMF native pen, including adjusted dashes around corners in WMF.
                    if let Some(dashed) = vectorcraft_effects::stroke::dash(&path, &dash) {
                        path = dashed.path;
                    }
                    None
                }
            });
            let cap = match pen.cap {
                LineCap::Butt => Cap::Flat,
                LineCap::Round => Cap::Round,
                LineCap::Square => Cap::Square,
            };
            let join = match pen.join {
                LineJoin::Miter => Join::Miter,
                LineJoin::Round => Join::Round,
                LineJoin::Bevel => Join::Bevel,
            };
            Op::Stroke { path, pen: Pen { rgb: pen.rgb, width: pen.width, cap, join, miter: pen.miter, dash } }
        }
        scene::Op::Image { image, xf, opacity } => Op::Image { image, xf, opacity },
        scene::Op::Clip { path, rule } => Op::Clip { path, even_odd: rule == FillRule::EvenOdd },
        scene::Op::Unclip => Op::Unclip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonnative_metafile_pens_keep_vectorcraft_corner_alignment() {
        let mut path = kurbo::BezPath::new();
        path.move_to((7.0, 8.0));
        path.line_to((42.0, 8.0));
        path.line_to((42.0, 45.0));
        path.line_to((7.0, 45.0));
        path.close_path();
        let dash = vectorcraft_doc::Dash { pattern: vec![5.0, 3.0], offset: 1.25, align_corners: true };
        let plain = scene::Pen { rgb: [30, 60, 90], paint: None, width: 1.0, cap: LineCap::Round, join: LineJoin::Round, miter: 4.0, dash: None };
        let with_dash = scene::Pen { dash: Some(dash.clone()), ..plain.clone() };
        let segments = vectorcraft_effects::stroke::dash(&path, &dash).unwrap().path;
        let region = Rect::new(0.0, 0.0, 50.0, 50.0);
        for kind in [Kind::Emf, Kind::Wmf] {
            let actual = write(vec![scene::Op::Stroke { path: path.clone(), pen: with_dash.clone() }], region, kind, "", &mut Vec::new()).unwrap();
            let already_dashed =
                write(vec![scene::Op::Stroke { path: segments.clone(), pen: plain.clone() }], region, kind, "", &mut Vec::new()).unwrap();
            let unsplit = write(vec![scene::Op::Stroke { path: path.clone(), pen: plain.clone() }], region, kind, "", &mut Vec::new()).unwrap();
            assert_eq!(actual, already_dashed, "the wire writer must receive the app-aligned segments: {kind:?}");
            assert_ne!(actual, unsplit, "the fixture must distinguish a lost dash pattern: {kind:?}");
        }
    }
}
