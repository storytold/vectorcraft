//! VectorCraft objects as craft-objects payloads, the format other Craft apps copy and paste.
//!
//! Copy ([`to_objects`]) writes the objects in source page points (the source artboard's top-left
//! at the origin) with no transforms, as VectorCraft holds them. What the format's core can't
//! carry (effects, brushes, width profiles, opacity masks, patterns, live objects, ...) is listed
//! in the node's `requires` under a VectorCraft name no reader knows, so every reader draws the
//! node's fallback: the node expanded as Object › Expand expands it, or, where that still holds
//! something the core can't carry, a rendered PNG.
//!
//! Paste ([`from_objects`]) bakes each node's transform into its geometry (VectorCraft has no
//! per-node transform; images keep theirs) and returns a [`Clipboard`] the existing paste path
//! takes as it takes a same-app copy.

mod read;
mod text;
mod write;

#[cfg(test)]
mod tests;

use craft_objects::{Decoded, Payload, Report};

use super::Clipboard;
use write::needs;

/// A clipboard requirement that the core objects format represents through a fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requirement {
    Effects,
    OpacityMask,
    PaintBlend,
    PaintOrder,
    ContainerPaint,
    Pattern,
    FreeformGradient,
    ContourGradient,
    ConicGradient,
    DiamondGradient,
    GradientSpread,
    GradientMethod,
    StrokeGradient,
    Brush,
    WidthProfile,
    DashCorners,
    ArrowheadShape,
    ArrowheadTip,
    LiveObject,
    Text,
    VerticalText,
    CharRotation,
    EastAsianType,
    MiddleEasternType,
    Ruby,
    TextLayout,
    Lists,
    InlineArt,
    GlyphAlternate,
    FontHeight,
    FileFonts,
    CharStrokeStyle,
    AreaTypeOptions,
    PathTypeOptions,
    TextWrap,
    TypePathPaint,
    ImagePixels,
    ImageColorize,
    ImageColorMask,
    ImageDistort,
    ImagePixelated,
    ClipPaint,
    ClipOverlap,
    Perspective,
}

/// Look up a requirement by the name the clipboard writer stores in the payload.
pub fn requirement(name: &str) -> Option<Requirement> {
    Some(match name {
        needs::EFFECTS => Requirement::Effects,
        needs::OPACITY_MASK => Requirement::OpacityMask,
        needs::PAINT_BLEND => Requirement::PaintBlend,
        needs::PAINT_ORDER => Requirement::PaintOrder,
        needs::CONTAINER_PAINT => Requirement::ContainerPaint,
        needs::PATTERN => Requirement::Pattern,
        needs::FREEFORM_GRADIENT => Requirement::FreeformGradient,
        needs::CONTOUR_GRADIENT => Requirement::ContourGradient,
        needs::CONIC_GRADIENT => Requirement::ConicGradient,
        needs::DIAMOND_GRADIENT => Requirement::DiamondGradient,
        needs::GRADIENT_SPREAD => Requirement::GradientSpread,
        needs::GRADIENT_METHOD => Requirement::GradientMethod,
        needs::STROKE_GRADIENT => Requirement::StrokeGradient,
        needs::BRUSH => Requirement::Brush,
        needs::WIDTH_PROFILE => Requirement::WidthProfile,
        needs::DASH_CORNERS => Requirement::DashCorners,
        needs::ARROWHEAD_SHAPE => Requirement::ArrowheadShape,
        needs::ARROWHEAD_TIP => Requirement::ArrowheadTip,
        needs::LIVE_OBJECT => Requirement::LiveObject,
        needs::TEXT => Requirement::Text,
        needs::VERTICAL_TEXT => Requirement::VerticalText,
        needs::CHAR_ROTATION => Requirement::CharRotation,
        needs::EAST_ASIAN_TYPE => Requirement::EastAsianType,
        needs::MIDDLE_EASTERN_TYPE => Requirement::MiddleEasternType,
        needs::RUBY => Requirement::Ruby,
        needs::TEXT_LAYOUT => Requirement::TextLayout,
        needs::LISTS => Requirement::Lists,
        needs::INLINE_ART => Requirement::InlineArt,
        needs::GLYPH_ALTERNATE => Requirement::GlyphAlternate,
        needs::FONT_HEIGHT => Requirement::FontHeight,
        needs::FILE_FONTS => Requirement::FileFonts,
        needs::CHAR_STROKE_STYLE => Requirement::CharStrokeStyle,
        needs::AREA_TYPE_OPTIONS => Requirement::AreaTypeOptions,
        needs::PATH_TYPE_OPTIONS => Requirement::PathTypeOptions,
        needs::TEXT_WRAP => Requirement::TextWrap,
        needs::TYPE_PATH_PAINT => Requirement::TypePathPaint,
        needs::IMAGE_PIXELS => Requirement::ImagePixels,
        needs::IMAGE_COLORIZE => Requirement::ImageColorize,
        needs::IMAGE_COLOR_MASK => Requirement::ImageColorMask,
        needs::IMAGE_DISTORT => Requirement::ImageDistort,
        needs::IMAGE_PIXELATED => Requirement::ImagePixelated,
        needs::CLIP_PAINT => Requirement::ClipPaint,
        needs::CLIP_OVERLAP => Requirement::ClipOverlap,
        needs::PERSPECTIVE => Requirement::Perspective,
        _ => return None,
    })
}

/// The copy as a craft-objects payload. What the format can't carry gets a per-node fallback.
pub fn to_objects(clip: &Clipboard) -> Payload {
    write::Writer::new(clip).payload()
}

/// The engine snapshot a craft-objects payload pastes as, and what the paste drops or replaces:
/// the decode report merged with the converter's own losses.
pub fn from_objects(decoded: Decoded) -> (Clipboard, Report) {
    read::read(decoded)
}
