//! The color policies for the solid color shapes of an RGB or CMYK PSD or PSB file, which come in as
//! paths ([`ShapeColors`]). A path carries no profile. It gets the color that the policies give an
//! image with the same numbers and profile:
//!
//! * RGB numbers that a policy keeps are the path's numbers in the document's RGB space, and so are
//!   those of a file whose profile is that space, and those of a placed file without a profile that has 8
//!   or 16 bits per channel. Convert to Working Space converts them as pixels are converted. Under
//!   Preserve Embedded Profiles, and when the profile has no conversion for the rendering intent, the
//!   path has the color that the profile gives the numbers, in the document's RGB space. When nothing can
//!   convert them, and in a placed file without a profile that has 32 bits per channel, it has the sRGB
//!   color that the file was read with. So does a CMYK, Lab or Grayscale color in a file without a
//!   profile, also when a profile is assigned to that file.
//! * Ink amounts stay, or Convert to Working Space converts them. Under Preserve Embedded Profiles they
//!   show through the document's CMYK profile, and not through the file's.

use std::collections::BTreeMap;
use std::sync::Arc;

use vectorcraft_color::cms::{self, IccProfile, Intent};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{ColorMode, Document, Node, NodeId};

use super::super::psdlayers::{ShapeColor, ShapeColors};
use super::{ImagePolicies, NO_TRANSFORM, Plan, is_rgb_space, unusable_note, usable_rgb};
use crate::cancel;
use crate::cmd::Result;
use crate::cmd::colormgmt::{CMYK_BPC_WARNING, Grays, mode_converter};

/// The id of a path with an RGB color, the color's numbers and its sRGB color ([`ShapeColor::Rgb`]).
type RgbShape = (NodeId, Option<[f32; 3]>, [f32; 3]);

/// The colors that the policies give the paths of a file's solid color shapes
/// ([`ImagePolicies::shapes_of`]).
#[derive(Default)]
pub(crate) struct TakenShapes {
    /// Each path's color, by the path's id.
    fills: BTreeMap<NodeId, Color>,
    /// The color model of the shapes, when a policy or an answer converted their numbers or left out
    /// the profile they are in.
    pub(super) changed: Option<ColorMode>,
    /// What the policies warn of.
    pub(crate) note: Option<String>,
}

impl TakenShapes {
    /// The fill that `n` gets, when it is one of the paths and has another one.
    fn new_fill(&self, n: &Node) -> Option<Paint> {
        let paint = Paint::solid(*self.fills.get(&n.id)?);
        (n.appearance.fill()?.paint != paint).then_some(paint)
    }

    /// Whether [`Self::recolor`] changes `n`.
    pub(crate) fn recolors(&self, n: &Node) -> bool {
        self.new_fill(n).is_some()
    }

    /// Give `n` its color, when it is one of the paths.
    pub(crate) fn recolor(&self, n: &mut Node) {
        if let Some(paint) = self.new_fill(n) {
            n.appearance.set_fill(paint);
        }
    }
}

impl ImagePolicies {
    /// The colors that the policies give `shapes`, the solid color shapes of a file (see the module
    /// documentation). With `untagged_rgb`, RGB numbers are the ones of the document's RGB space, as
    /// those of an image without a profile are ([`super::RasterImage::untagged`]). An error when the
    /// work is canceled.
    pub(crate) fn shapes_of(&self, shapes: &ShapeColors, untagged_rgb: bool) -> Result<TakenShapes> {
        let (mut rgb, mut inks) = (vec![], vec![]);
        for (id, color) in &shapes.fills {
            match color {
                ShapeColor::Rgb { numbers, srgb } => rgb.push((*id, *numbers, *srgb)),
                ShapeColor::Cmyk(amounts) => inks.push((*id, *amounts)),
            }
        }
        if !rgb.is_empty() {
            return self.rgb_shapes(&rgb, &shapes.icc, untagged_rgb);
        }
        if inks.is_empty() { Ok(TakenShapes::default()) } else { self.cmyk_shapes(&inks, &shapes.icc) }
    }

    /// [`Self::shapes_of`] for RGB `shapes` with their numbers in the profile `icc` (empty for none). A
    /// path without numbers has its sRGB color under every policy.
    fn rgb_shapes(&self, shapes: &[RgbShape], icc: &[u8], untagged_rgb: bool) -> Result<TakenShapes> {
        let mut numbers: Vec<[f32; 3]> = shapes.iter().map(|(_, numbers, srgb)| numbers.unwrap_or(*srgb)).collect();
        let (mut changed, mut note) = (!untagged_rgb, None);
        let plan = if untagged_rgb { Plan::RgbNumbers } else { self.plan_rgb(icc) };
        // Whether `numbers` are the ones of the document's RGB space.
        let own = match plan {
            Plan::RgbNumbers => true,
            Plan::AssignRgb(why) => {
                note = why.map(|why| unusable_note("RGB", &why));
                true
            }
            Plan::ConvertRgb(from) => {
                changed = self.convert(numbers.as_flattened_mut(), 3, &from, |v| v, |v| v.clamp(0.0, 1.0)).is_some();
                // A cancel stops a conversion part way.
                cancel::check()?;
                note = (!changed).then(|| self.unchanged_note("RGB", NO_TRANSFORM));
                changed || self.show_in_document(&mut numbers, &from)
            }
            plan => {
                changed = false;
                if let Plan::Unusable(space, why) = plan {
                    note = Some(unusable_note(space, &why));
                }
                usable_rgb(icc).is_ok_and(|own| is_rgb_space(&self.cms, &own, icc) || self.show_in_document(&mut numbers, &own))
            }
        };
        let fills = shapes.iter().zip(numbers).map(|((id, stored, srgb), numbers)| {
            let [r, g, b] = if own && stored.is_some() { numbers } else { self.cms.srgb_to_rgb(*srgb) };
            (*id, Color::rgb(r, g, b))
        });
        Ok(TakenShapes { fills: fills.collect(), changed: changed.then_some(ColorMode::Rgb), note })
    }

    /// Convert `numbers` from the profile `own` into the document's RGB space, where they show as an image
    /// with `own` shows. The conversion does not go through sRGB: a color outside it can be inside the
    /// document's space. False, with `numbers` as they were, in an sRGB document, whose paths take the sRGB
    /// colors, and when there is no transform.
    fn show_in_document(&self, numbers: &mut [[f32; 3]], own: &IccProfile) -> bool {
        if self.cms.rgb_is_srgb() {
            return false;
        }
        let Some(space) = self.cms.rgb_icc_bytes().ok().and_then(|icc| usable_rgb(&icc).ok()) else { return false };
        let mut shown = vec![[0.0; 3]; numbers.len()];
        let made = own.to_rgb_pixels_of(&space, numbers.as_flattened(), shown.as_flattened_mut(), Intent::RelativeColorimetric, false);
        if made.is_some() {
            numbers.copy_from_slice(&shown);
        }
        made.is_some()
    }

    /// [`Self::shapes_of`] for CMYK `shapes`, each path's id and its ink amounts in the profile `icc`
    /// (empty for none).
    fn cmyk_shapes(&self, shapes: &[(NodeId, [f32; 4])], icc: &[u8]) -> Result<TakenShapes> {
        let (mut changed, mut note, mut converted) = (false, None, None);
        match self.plan_inks(icc.to_vec()) {
            Plan::CmykNumbers => changed = true,
            Plan::ConvertCmyk(from, _) => {
                let mut bpc_skipped = false;
                let convert = |(id, inks): &(NodeId, [f32; 4])| {
                    cancel::check().ok()?;
                    let (color, skipped) = self.cms.tagged_cmyk_with_status(&from, *inks)?;
                    bpc_skipped |= skipped;
                    Some((*id, color))
                };
                converted = shapes.iter().map(convert).collect::<Option<BTreeMap<_, _>>>();
                cancel::check()?;
                changed = converted.is_some();
                note = if changed { bpc_skipped.then(|| CMYK_BPC_WARNING.to_owned()) } else { Some(self.unchanged_note("CMYK", NO_TRANSFORM)) };
            }
            Plan::Unusable(space, why) => note = Some(unusable_note(space, &why)),
            _ => {}
        }
        let kept = || shapes.iter().map(|(id, [c, m, y, k])| (*id, Color::cmyk(*c, *m, *y, *k))).collect();
        Ok(TakenShapes { fills: converted.unwrap_or_else(kept), changed: changed.then_some(ColorMode::Cmyk), note })
    }

    /// Give the paths of `d`, a document that opens, their colors in `shapes`. In CMYK mode they are
    /// converted as Document Color Mode converts colors, with `grays` for the grays.
    pub(super) fn color_shapes(&self, d: &mut Document, shapes: &mut TakenShapes, grays: Grays) {
        if shapes.fills.is_empty() {
            return;
        }
        if d.color_mode == ColorMode::Cmyk {
            cms::with_active(Arc::clone(&self.cms), || {
                let in_mode = mode_converter(ColorMode::Cmyk, None, grays);
                for color in shapes.fills.values_mut() {
                    *color = in_mode(color);
                }
            });
        }
        d.edit_nodes_where(|n| shapes.recolors(n), |n| shapes.recolor(n));
    }
}
