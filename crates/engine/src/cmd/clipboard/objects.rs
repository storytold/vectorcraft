//! VectorCraft objects as craft-objects payloads, the format other Craft apps copy and paste.
//!
//! Copy ([`to_objects`]) writes the objects in source page points (the source artboard's top-left
//! at the origin) with no transforms, as VectorCraft holds them. What the format's core can't
//! carry (effects, brushes, width profiles, opacity masks, patterns, live objects, ...) is listed
//! in the node's `requires` under a VectorCraft name no reader knows, so every reader draws the
//! node's fallback: the node expanded as Object › Expand expands it, or, where that still holds
//! something the core can't carry, a rendered PNG. A node without a fallback can't have `requires`, so
//! a copy with an object that draws something and gets no fallback, in itself or in an object that
//! holds it, goes without this format, and other apps paste one of the copy's other formats.
//!
//! Paste ([`from_objects`]) bakes each node's transform into its geometry (VectorCraft has no
//! per-node transform; images keep theirs) and returns a [`Clipboard`] the existing paste path
//! takes as it takes a same-app copy.

mod budget;
mod images;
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
    /// Visible effects on an object or paint item.
    Effects,
    /// An enabled opacity mask.
    OpacityMask,
    /// A fill or stroke's blend mode.
    PaintBlend,
    /// Fills stacked after strokes.
    PaintOrder,
    /// Paint applied to a layer, group, image, or text object.
    ContainerPaint,
    /// A pattern used as paint.
    Pattern,
    /// A freeform gradient used as paint.
    FreeformGradient,
    /// A gradient following the object's outline.
    ContourGradient,
    /// A gradient sweeping around a center.
    ConicGradient,
    /// A gradient with diamond-shaped bands.
    DiamondGradient,
    /// How a gradient extends beyond its stops.
    GradientSpread,
    /// How a gradient interpolates colors.
    GradientMethod,
    /// A gradient's smooth mix through its midpoints.
    GradientMidpoints,
    /// How a gradient follows or crosses a stroke.
    StrokeGradient,
    /// A brush applied to a stroke.
    Brush,
    /// A stroke's variable width profile.
    WidthProfile,
    /// Dash alignment at path corners.
    DashCorners,
    /// A stroke's arrowhead shape.
    ArrowheadShape,
    /// Arrowhead tip alignment at a path endpoint.
    ArrowheadTip,
    /// An end arrowhead on a subpath before the last.
    ArrowheadSubpath,
    /// An editable blend, envelope, mesh, repeat, placed document, or intertwine.
    LiveObject,
    /// Text that could not be outlined.
    Text,
    /// Vertically set text.
    VerticalText,
    /// Rotation of individual characters.
    CharRotation,
    /// East Asian character and paragraph settings.
    EastAsianType,
    /// Middle Eastern character and paragraph settings.
    MiddleEasternType,
    /// Ruby annotations on text.
    Ruby,
    /// Character, paragraph, and frame layout settings.
    TextLayout,
    /// List formatting on paragraphs.
    Lists,
    /// Artwork embedded in a text run.
    InlineArt,
    /// An alternate glyph chosen for a character.
    GlyphAlternate,
    /// The reference used to measure font height.
    FontHeight,
    /// Fonts carried by the text object's source file.
    FileFonts,
    /// Stroke styling on characters.
    CharStrokeStyle,
    /// Area text fitting, rows, and baseline settings.
    AreaTypeOptions,
    /// Text placement and layout along a path.
    PathTypeOptions,
    /// Objects that text wraps around.
    TextWrap,
    /// Paint on a text object's underlying path.
    TypePathPaint,
    /// An image's pixel data.
    ImagePixels,
    /// Color applied to an image.
    ImageColorize,
    /// A color mask on an image.
    ImageColorMask,
    /// An image's distortion quadrilateral.
    ImageDistort,
    /// An image's pixelated rendering setting.
    ImagePixelated,
    /// Paint on a clipping path.
    ClipPaint,
    /// Clipping to the overlap of paths.
    ClipOverlap,
    /// Perspective projection on text.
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
        needs::GRADIENT_MIDPOINTS => Requirement::GradientMidpoints,
        needs::STROKE_GRADIENT => Requirement::StrokeGradient,
        needs::BRUSH => Requirement::Brush,
        needs::WIDTH_PROFILE => Requirement::WidthProfile,
        needs::DASH_CORNERS => Requirement::DashCorners,
        needs::ARROWHEAD_SHAPE => Requirement::ArrowheadShape,
        needs::ARROWHEAD_TIP => Requirement::ArrowheadTip,
        needs::ARROWHEAD_SUBPATH => Requirement::ArrowheadSubpath,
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
#[cfg(test)]
fn to_objects(clip: &Clipboard) -> Payload {
    to_objects_with_limit(clip, usize::MAX).unwrap()
}

/// [`payload_or_note`]'s payload.
#[cfg(test)]
fn to_objects_with_limit(clip: &Clipboard, offer_limit: usize) -> Option<Payload> {
    payload_or_note(clip, offer_limit).ok()
}

/// What Copy says when the art is more than this format or the clipboard takes.
pub(super) const TOO_MUCH_FOR_OBJECTS: &str = "The art is too large to copy as objects for the other Craft apps: they paste a different format of it";
/// What Copy says when an object that the format can't carry has no fallback either.
pub(super) const NO_FALLBACK_FOR_OBJECTS: &str =
    "The format that the Craft apps share can't show one of the objects: the other Craft apps paste a different format of the art";
/// What Copy says when the encoder refuses the objects for a reason other than their size.
const NOT_MADE_FOR_OBJECTS: &str = "The art could not be copied as objects for the other Craft apps: they paste a different format of it";

/// What Copy says when the encoder refuses the objects with `e`. A bundle that can't be written is over one of the
/// bundle's own limits.
pub(super) fn encode_note(e: &craft_objects::Error) -> &'static str {
    match e {
        craft_objects::Error::Limit { .. } | craft_objects::Error::Bundle(_) => TOO_MUCH_FOR_OBJECTS,
        _ => NOT_MADE_FOR_OBJECTS,
    }
}

/// The copy as a craft-objects payload. The note a Copy gives instead when its stored images are over
/// `offer_limit` bytes, its fallbacks draw too much symbol art, an object that needs a fallback has
/// none, or it would hold the opacity masks that the objects share too many times
/// ([`Clipboard::mask_note`]).
pub(super) fn payload_or_note(clip: &Clipboard, offer_limit: usize) -> Result<Payload, String> {
    if let Some(note) = clip.mask_note() {
        return Err(note);
    }
    // Another app draws the objects as their document does (VectorCraft's own copy keeps the fills).
    let drawn = clip.dont_fill_open_paths.then(|| clip.with_document(&clip.own_document().with_open_fills_hidden()));
    let writer = write::Writer::new(drawn.as_ref().unwrap_or(clip), offer_limit);
    let _profiles = vectorcraft_render::keep_cmyk_profiles();
    vectorcraft_color::cms::with_active(writer.color_spaces(), || writer.payload()).map_err(String::from)
}

/// The engine snapshot a craft-objects payload pastes as, and what the paste drops or replaces:
/// the decode report merged with the converter's own losses.
pub fn from_objects(decoded: Decoded) -> (Clipboard, Report) {
    from_objects_in(decoded, &vectorcraft_color::cms::active())
}

pub(super) fn from_objects_in(decoded: Decoded, destination: &vectorcraft_color::cms::Cms) -> (Clipboard, Report) {
    read::read(decoded, destination)
}
