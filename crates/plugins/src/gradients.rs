//! The gradient settings a plug-in may return: a placement's aspect and a contour's distance.
//!
//! The commands keep both within a range, but a document can hold a value past it: a transform
//! stretches an aspect as far as it goes, and a file keeps the numbers written in it. A plug-in
//! may return such a value where its input held it ([`GivenGradients`]).

use std::collections::{HashMap, HashSet};

use vectorcraft_color::{ContourGradient, GradientGeom, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::Node;

use crate::Result;
use crate::objects::{given_paints, out_err};

/// The aspects and contour distances in the paints a plug-in was given.
#[derive(Debug, Default)]
pub struct GivenGradients {
    aspects: Values,
    distances: Values,
}

/// Values of one setting. A negative one given on a conic gradient, which mirrors its sweep, is
/// kept apart (the `bool` of each key), since no other kind may be given it.
#[derive(Debug, Default)]
struct Values {
    exact: HashSet<(bool, u64)>,
    /// By the nearest finite `f32`: a plug-in's JSON reader may keep fewer digits or change the last one.
    near: HashMap<(bool, u32), f64>,
}

impl Values {
    fn insert(&mut self, conic: bool, v: f64) {
        let mirrored = conic && v.is_sign_negative();
        self.exact.insert((mirrored, v.to_bits()));
        let rounded = v as f32;
        if rounded.is_finite() {
            self.near.insert((mirrored, rounded.to_bits()), v);
        }
    }

    /// Finds an exact match before a rounded match. For zero, each lookup tries the returned
    /// sign first, then the opposite sign, since JavaScript writes -0 as 0.
    fn get(&self, conic: bool, v: f64) -> Option<f64> {
        let mirrored = |v: f64| conic && v.is_sign_negative();
        let exact = |v: &f64| self.exact.contains(&(mirrored(*v), v.to_bits()));
        let near = |v: f64| self.near.get(&(mirrored(v), (v as f32).to_bits())).copied();
        let other_zero = Some(-v).filter(|z| *z == 0.0);
        Some(v).filter(exact).or_else(|| other_zero.filter(exact)).or_else(|| near(v)).or_else(|| other_zero.and_then(near))
    }
}

fn is_conic(kind: GradientKind) -> bool {
    kind == GradientKind::Conic
}

/// Whether the commands could give a gradient of `kind` the aspect `a`: a conic's may be negative,
/// which mirrors its sweep.
fn in_range(kind: GradientKind, a: f64) -> bool {
    GradientGeom::ASPECT_RANGE.contains(&if is_conic(kind) { a.abs() } else { a })
}

impl GivenGradients {
    /// The settings of the gradients of the objects `nodes`, as a plug-in is given them.
    pub fn of_objects<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Self {
        Self::of(nodes.into_iter().flat_map(given_paints))
    }

    /// The settings of the gradients in `paints`.
    pub(crate) fn of<'a>(paints: impl IntoIterator<Item = &'a Paint>) -> Self {
        let mut out = Self::default();
        for p in paints {
            let Paint::Gradient(g) = p else { continue };
            for geom in [g.geom, g.shape].into_iter().flatten() {
                out.aspects.insert(is_conic(g.gradient.kind), geom.aspect);
            }
            if let Some(c) = g.contour {
                out.distances.insert(false, c.distance);
            }
        }
        out
    }

    /// Checks gradient `g` of a plug-in's output (`at` names it in errors): an aspect or a contour
    /// distance out of range is an error, unless the input held it, which it then has exactly. A
    /// gradient of another kind, which does not use its contour, loses such a contour instead.
    pub(crate) fn check(&self, g: &mut GradientPaint, at: &str) -> Result<()> {
        let kind = g.gradient.kind;
        for (key, geom) in [("geom", &mut g.geom), ("shape", &mut g.shape)] {
            let Some(geom) = geom.as_mut().filter(|geom| !in_range(kind, geom.aspect)) else { continue };
            geom.aspect = self.aspects.get(is_conic(kind), geom.aspect).ok_or_else(|| {
                let (lo, hi) = GradientGeom::ASPECT_RANGE.into_inner();
                let at = format!("{at}.{key}.aspect");
                if is_conic(kind) {
                    out_err(&at, format!("`aspect` must be from {lo} to {hi}, or from -{hi} to -{lo}"))
                } else {
                    out_err(&at, format!("`aspect` must be from {lo} to {hi}"))
                }
            })?;
        }
        if let Some(c) = g.contour.filter(|c| !c.valid()) {
            let given = self.distances.get(false, c.distance);
            if given.is_none() && kind == GradientKind::Contour {
                let most = ContourGradient::MAX_DISTANCE;
                return Err(out_err(&format!("{at}.contour.distance"), format!("`distance` must be above 0 and at most {most}")));
            }
            g.contour = given.map(|distance| ContourGradient { distance, ..c });
        }
        Ok(())
    }

    /// Paint `p` of a filter's, tool's, generator's or importer's output as it may enter the
    /// document: [`Self::check`]ed, but with an aspect out of range that the input did not hold
    /// clamped, as the commands clamp it.
    pub(crate) fn admit(&self, p: &mut Paint, at: &str) -> Result<()> {
        let Paint::Gradient(g) = p else { return Ok(()) };
        let kind = g.gradient.kind;
        let conic = is_conic(kind);
        for geom in [g.geom.as_mut(), g.shape.as_mut()].into_iter().flatten() {
            if in_range(kind, geom.aspect) || self.aspects.get(conic, geom.aspect).is_some() {
                continue;
            }
            let (lo, hi) = GradientGeom::ASPECT_RANGE.into_inner();
            geom.aspect = if conic { GradientGeom::clamp_aspect(geom.aspect) } else { geom.aspect.clamp(lo, hi) };
        }
        self.check(g, at)
    }
}
