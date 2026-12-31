//! The `SpotColor`, `GradientColor` and `PatternColor` a script assigns to type, to a character or
//! paragraph style or to the default fill and stroke of a document, checked, with the paint each
//! stands for, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/SpotColor/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GradientColor/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PatternColor/> describe them.

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_js::{Data, HostError};

use super::matrix::Matrix;
use super::resources::{assigned_gradient, assigned_pattern, assigned_spot};
use super::{Doc, Host, colors, gradients, patterns, with_doc};
use crate::cmd::gradient::paint_for_each;
use crate::cmd::paint_from;

/// A `SpotColor`, a `GradientColor` or a `PatternColor`, with the name of the resource it uses.
pub(super) enum Linked {
    /// The Spot `name` at `tint`, 0 to 100.
    Spot { name: String, tint: f64 },
    /// The Gradient of that name, or the default gradient when it is `None`.
    Gradient(Option<String>),
    /// The Pattern `name` placed by `matrix`.
    Pattern { name: String, matrix: Matrix },
}

impl Linked {
    /// The color `d` when it is of one of the three classes, else `None`. Its resource must be one
    /// of the document `doc`; a bad tint, matrix or resource throws.
    pub(super) fn assigned(h: &Host, doc: Doc, d: &Data) -> std::result::Result<Option<Self>, HostError> {
        if let Some((spot, tint)) = colors::spot_parts(d)? {
            return Ok(Some(Self::Spot { name: assigned_spot(h, spot, doc)?, tint }));
        }
        if let Some(gradient) = colors::gradient_part(d) {
            return Ok(Some(Self::Gradient(assigned_gradient(h, gradient, doc)?)));
        }
        if let Some((pattern, matrix)) = patterns::parts(d)? {
            return Ok(Some(Self::Pattern { name: assigned_pattern(h, pattern, doc)?, matrix }));
        }
        Ok(None)
    }

    /// The params `paint.setFill` takes to paint with this color in `doc`, or `None` when `now` is
    /// that paint already. `now` lies in a space that `space` maps to the document, the identity for
    /// a paint placed in document coordinates.
    pub(super) fn params(&self, h: &Host, doc: Doc, now: &Paint, space: Affine) -> std::result::Result<Option<Value>, HostError> {
        match self {
            Self::Spot { name, tint } => {
                // New art can hold the color of another document's spot of the same name.
                let paint = with_doc(h, doc, |_, st| st.doc.tint_paint(name, colors::unit(*tint, 100.0)));
                Ok((paint.as_ref() != Some(now)).then(|| json!({"swatch": name, "tint": tint})))
            }
            Self::Gradient(name) => {
                let same = gradients::draws(h, doc, name.as_deref(), now);
                Ok((!same).then(|| name.as_ref().map_or_else(gradients::default_paint, |name| json!({"swatch": name}))))
            }
            Self::Pattern { name, matrix } => Ok(patterns::paint_params_in(name, *matrix, now, space, patterns::origin(h, doc)?)),
        }
    }

    /// The params [`style_paint`] takes to give a character or paragraph style of `doc` this color,
    /// or `None` when the style's paint `now` is that already. A pattern is placed in the type that
    /// uses the style ([`patterns::TYPE_ORIGIN`]).
    pub(super) fn style_params(&self, h: &Host, doc: Doc, now: &Paint) -> std::result::Result<Option<Value>, HostError> {
        match self {
            Self::Pattern { name, matrix } => Ok(patterns::paint_params_in(name, *matrix, now, Affine::IDENTITY, patterns::TYPE_ORIGIN)),
            Self::Spot { .. } | Self::Gradient(_) => self.params(h, doc, now, Affine::IDENTITY),
        }
    }
}

/// The paint a style of the active document stores for `params` ([`Linked::style_params`]). Many
/// type objects share it, so a gradient holds no vector and fits each of them, with the aspect ratio
/// and focal point of its swatch.
pub(super) fn style_paint(h: &Host, params: &Value) -> std::result::Result<Paint, HostError> {
    let paint = paint_from(&h.session.borrow(), params).map_err(|e| HostError::Error(e.to_string()))?;
    Ok(paint.map_or(Paint::None, |p| paint_for_each(&p, params)))
}
