//! What the `.ai` reader knows editing data VectorCraft wrote by, and the entries of its own that
//! data holds. The writer is `vectorcraft-eps`'s `ai_editing`.

use serde_json::Value;
use vectorcraft_doc::{FirstBaseline, LineShift};

/// Private Boolean key in an AI9_Mask dictionary whose unlinked art uses the layer's units.
pub const COMPACT_UNLINKED_MASK: &str = "VectorCraftCompactUnlinkedMask";

/// Private Boolean key in the dictionary of a group that is all of a layer's art: the group's opacity
/// mask is the layer's.
pub const LAYER_MASK_KEY: &str = "VectorCraftLayerMask";

/// Private Boolean key in the dictionary right after a layer's name (`Ln`): on a template layer
/// with Dim Images enabled, fade all of its art instead of only its images.
pub const LAYER_DIM_ALL_ART_KEY: &str = "VectorCraftLayerDimAllArt";

/// Private string key in the dictionary of a group that is a sublayer in the group of a masked layer's
/// art: the settings that only layers have, as JSON (`[color, template, print, preview, dim images]`).
pub const SUBLAYER_KEY: &str = "VectorCraftSublayer";

/// `%%Creator`: the creator line VectorCraft writes in the header of the editing data. It names
/// VectorCraft and the format's app, and holds no version number; the version is written on its
/// own in `%%AI8_CreatorVersion`. In an older version's data the version number
/// follows it. The reader reads the symbols of data with this creator at their own
/// size, as the writer writes them on a large canvas.
pub const CREATOR_TEXT: &str = "VectorCraft, editing data for Illustrator"; // brand-ok: the creator line VectorCraft writes

/// Is `creator` the creator line of data VectorCraft wrote: [`CREATOR_TEXT`], or it and a version
/// number?
pub(crate) fn own_creator(creator: &[u8]) -> bool {
    creator.strip_prefix(CREATOR_TEXT.as_bytes()).is_some_and(|rest| matches!(rest, [] | [b' ', ..]))
}

/// The header comment (after the `%` the reader's lexer takes off) that marks VectorCraft's data
/// whose pattern tiles' images are written about the canvas point of art space's origin, as
/// Illustrator writes them. Data VectorCraft wrote without it has them in the tile's own space.
pub const PATTERN_RASTER_CANVAS: &str = "%VectorCraftPatternRasterSpace: CanvasOrigin";

/// The header comment (after the `%` the reader's lexer takes off) that marks an EPS's data whose
/// template layers have the template flag. Data VectorCraft wrote without it can have them as dimmed
/// layers that don't print.
pub const TEMPLATE_LAYERS_FLAGGED: &str = "%VectorCraftTemplateLayers: Flagged";

/// Private integer key, 1, beside the ICC profile of the `/Document` dictionary: the samples of all
/// the RGB images are numbers in that profile. VectorCraft's data with a profile and without this
/// key can have images in sRGB.
pub const IMAGES_IN_PROFILE: &str = "VectorCraftImagesInProfile";

/// The header comment (after its first `%`) that marks data whose right-to-left paragraphs have the
/// left and right of a justified paragraph's last line as each other's, as Illustrator writes them.
/// Data VectorCraft wrote without it has them the other way round.
pub const LAST_LINES_BY_DIRECTION: &str = "%VectorCraftLastLines: Direction";

/// The start of a header comment (after its first `%`) that says how much lower the lines of area type
/// go than its First Baseline and its vertical alignment put them. After it come a [`LineShift`] as
/// JSON and the index of each frame in the text document that has it.
pub const LINE_SHIFT: &str = "%VectorCraftLineShift:";

/// The comment (after its first `%`) that marks area type whose First Baseline measures an Ascent and an
/// Em Box Height by the font's letters ([`vectorcraft_doc::FirstBaselineMeasure::Letters`]). In the
/// header of editing data it holds for every frame that no [`FONT_BASELINE`] comment names; data
/// VectorCraft wrote without it measures both by the font's metrics. In a legacy file, whose type is text
/// objects ([`crate::legacy_ai`]), it stands before each text object that it holds for.
pub const BASELINES_BY_LETTERS: &str = "%VectorCraftFirstBaseline: Letters";

/// The start of a header comment (after its first `%`) for area type whose Ascent or Em Box Height is
/// measured by the font's metrics, which the text document has no option for. After it come the First
/// Baseline and its minimum, in the units of the text document, as a JSON array, and the index of each
/// frame in the text document that has them.
pub const FONT_BASELINE: &str = "%VectorCraftFontBaseline:";

/// The comments in the header of the editing data `data`, each without its first `%`.
fn header_comments(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|b| matches!(b, b'\r' | b'\n'))
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.is_empty())
        .map_while(|line| line.strip_prefix(b"%").filter(|c| *c != b"%EndComments"))
}

/// The frames that the comments starting with `mark` in the header of the editing data `data` name, each
/// with what `read` makes, once for the comment, of the JSON value that stands before them. A comment
/// without such a value, or one that `read` makes nothing of, names none.
fn frames_named<T: Copy>(data: &[u8], mark: &'static str, read: fn(Value) -> Option<T>) -> impl Iterator<Item = (usize, T)> {
    header_comments(data)
        .filter_map(move |comment| {
            let said = std::str::from_utf8(comment.strip_prefix(mark.as_bytes())?).ok()?;
            let mut json = serde_json::Deserializer::from_str(said).into_iter::<Value>();
            let value = read(json.next()?.ok()?)?;
            let frames = said.get(json.byte_offset()..)?.split_ascii_whitespace();
            Some(frames.map_while(|frame| frame.parse::<usize>().ok()).map(move |frame| (frame, value)))
        })
        .flatten()
}

/// The frames that the [`LINE_SHIFT`] comments in the header of the editing data `data` name, each with
/// its line shift. A comment whose shift can't be read names none.
pub(crate) fn line_shifts(data: &[u8]) -> impl Iterator<Item = (usize, LineShift)> {
    frames_named(data, LINE_SHIFT, |shift| serde_json::from_value(shift).ok())
}

/// The frames that the [`FONT_BASELINE`] comments in the header of the editing data `data` name, each with
/// its First Baseline and its minimum. A comment whose values can't be read, with another First Baseline
/// than an Ascent or an Em Box Height, or with a minimum below 0, names none.
pub(crate) fn font_baselines(data: &[u8]) -> impl Iterator<Item = (usize, (FirstBaseline, f64))> {
    frames_named(data, FONT_BASELINE, |baseline| {
        let (kind, min): (FirstBaseline, f64) = serde_json::from_value(baseline).ok()?;
        (matches!(kind, FirstBaseline::Ascent | FirstBaseline::EmBoxHeight) && min >= 0.0).then_some((kind, min))
    })
}

/// Is the editing data `data` VectorCraft's without [`LAST_LINES_BY_DIRECTION`] in its header?
pub(crate) fn last_lines_by_page(data: &[u8]) -> bool {
    own_without(data, LAST_LINES_BY_DIRECTION)
}

/// Is the editing data `data` VectorCraft's without [`BASELINES_BY_LETTERS`] in its header?
pub(crate) fn baselines_by_font(data: &[u8]) -> bool {
    own_without(data, BASELINES_BY_LETTERS)
}

/// Is the editing data `data` VectorCraft's without the comment `mark` in its header?
fn own_without(data: &[u8], mark: &str) -> bool {
    let mut own = false;
    for comment in header_comments(data) {
        if comment == mark.as_bytes() {
            return false;
        }
        if let Some(creator) = comment.strip_prefix(b"%Creator:") {
            own = own_creator(creator.trim_ascii());
        }
    }
    own
}

/// The header comment (after the `%` the reader's lexer takes off) that marks VectorCraft's data
/// whose Scribble effects have their `Angle` counterclockwise, as Illustrator writes it. Data
/// VectorCraft wrote without it has the angle clockwise.
pub const SCRIBBLE_ANGLES: &str = "%VectorCraftScribbleAngles: Counterclockwise";

/// The header comment (after the `%` the reader's lexer takes off) that marks VectorCraft's data
/// whose previews of placed files have straight alpha, as the format has them. Data VectorCraft wrote
/// without it has their colors multiplied by the alpha.
pub const STRAIGHT_PREVIEWS: &str = "%VectorCraftPlacedPreviews: StraightAlpha";

/// The entry in an ink image's dictionary that marks it opaque ([`Node::colorize_opaque`]): 1, or 2
/// when its white pixels are clear on the canvas ([`Node::colorize_clear_on_screen`]).
///
/// [`Node::colorize_opaque`]: vectorcraft_doc::Node::colorize_opaque
/// [`Node::colorize_clear_on_screen`]: vectorcraft_doc::Node::colorize_clear_on_screen
pub const OPAQUE_INK_KEY: &str = "VectorCraftOpaqueInk";

/// The entry that marks a symbol whose instances can be changed (a dynamic symbol).
pub const DYNAMIC_KEY: &str = "VectorCraftDynamicSymbol";
/// The entry of a dynamic symbol's instance that holds its changes, as hexadecimal digits.
pub const OVERRIDES_KEY: &str = "VectorCraftSymbolOverrides";
/// What makes a symbol the base symbol's art with nested symbols replaced ([`vectorcraft_doc::SymbolVariant`]).
pub const VARIANT_KEY: &str = "VectorCraftSymbolVariant";
/// Version 1 declares that pattern matrices in this definition use its art coordinates.
/// Foreign definitions without that declaration retain the reader's conservative fallback.
pub const PATTERN_SPACE_KEY: &str = "VectorCraftSymbolPatternSpace";
/// The most bytes an instance's changes may take.
pub const MAX_OVERRIDES_BYTES: usize = 1 << 20;

/// The bytes the hexadecimal digits `s` give, at most [`MAX_OVERRIDES_BYTES`].
pub(crate) fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.len() / 2 > MAX_OVERRIDES_BYTES {
        return None;
    }
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}
