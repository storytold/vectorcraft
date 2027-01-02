//! Edit → Edit Colors: invert, convert to CMY/CMYK/Grayscale/RGB, saturate, adjust colour balance and the
//! three Blend commands. They recolour the selected objects and everything inside them through the
//! shared colour visitor [`Recolor`]: fills and strokes (solid colours, gradient stops and text
//! runs), gradient meshes, embedded images and pattern fills. Colours linked to a global swatch are
//! unlinked when they change; Adjust Color Balance's Global mode shifts their tints instead.
//!
//! Convert to Indexed Color uses the same visitor for embedded images only, and stores each one as
//! a palette PNG.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::blend::{cmyk_planes, planes_cmyk};
use vectorcraft_color::cms::{self, Model, ProfileKind};
use vectorcraft_color::css;
use vectorcraft_color::harmony::{self, Guide, GuideOptions, Harmony};
use vectorcraft_color::wcag::{self, Category};
use vectorcraft_color::{BlendMode, Color, Paint, hsb_to_rgb, keep_model, swatch};
use vectorcraft_doc::cmyk::{TooLarge, extra_samples_tiff_inks};
use vectorcraft_doc::color_mask::ColorMask;
use vectorcraft_doc::live::lerp_color;
use vectorcraft_doc::pattern::PatternDef;
pub(crate) use vectorcraft_doc::recolor::map_paint;
use vectorcraft_doc::recolor::{ColorVisitor, Reach, map_links, recolor_node, replace_links};
use vectorcraft_doc::{Appearance, Document, ImageBlob, MAX_RASTER_ALLOC, Node, NodeId, NodeKind, NotCmyk, source_icc};
use vectorcraft_render::effects;
use vectorcraft_render::encode::png::{PngOptions, encode_indexed};
use vectorcraft_render::encode::quantize::{Dither, Indexed, PaletteOptions, Reduction, quantize, quantize_to};
use vectorcraft_tools::builder::{edges, faces, is_live_paint};

use super::edit::selected_roots;
use super::{
    CommandSpec, EngineError, Result, Session, always, bad, check_numbers, cmd, color_value, f64_or, f64_req, has_selection, ids_param, switch_or,
    text_param, unique_name,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "edit.colors.invert",
            "Invert Colors",
            ["Edit", "Edit Colors"],
            None,
            "{fill?: true, stroke?: true, includeImages?: true, includePatterns?: true, ids?} replace each colour by its RGB inverse (keeps the colour model; a CMYK color takes the inks of its inverse through the document's CMYK profile, and black ink alone at k becomes black ink alone at 1 - k) in fills, strokes, text, gradient meshes (with fills), colorized image fills (their pixels stay unchanged), other embedded images (a recoloured copy) and pattern tiles (a new pattern swatch; the original stays), as one undo step (none when nothing changes). On a path directly in a graph series, the graph also stores the new paint of the topmost visible fill and stroke, and on a graph label the new paint of its characters and rows for every label of its kind, and on a graph's axis line, tick mark or radar ring its rows for every line of its kind (docs/mcp.md) → {changed, notChanged: {locked, hidden} (when the selection is everything select.all takes: the locked and hidden objects it left out whose colors would have changed; an object both hidden and locked counts as hidden), warning?: set when notChanged counts any object}",
            has_selection,
            |s, p| recolor(s, p, "edit.colors.invert", "Invert Colors", &invert)
        ),
        cmd!(
            "edit.colors.toCMY",
            "Convert to CMY",
            ["Edit", "Edit Colors"],
            None,
            "{fill?, stroke?, includeImages?, includePatterns?, ids?} (as edit.colors.invert) store each color as a CMYK color with no black (K = 0) that looks as close to it as cyan, magenta and yellow can print in the document's CMYK space (a CMYK image shown with its embedded profile: in that profile); black and very dark colors come out lighter where that space's three inks print lighter than its black. A CMYK color without black keeps its inks and its swatch link; a color that changes loses its link, that of a spot swatch included; [Registration] stays. An opaque embedded image is stored as a CMYK image; one that can't be, such as an RGB image with transparent pixels or with pixels a color mask hides, stays as it is and is counted in the warning. Colors in effects, such as a shadow's, the art of brushes and symbols, and linked images stay → {changed, notChanged, warning?: set when notChanged counts any object or an image stayed as it is, warningDetails? (with images that stayed: the same warnings as separate strings)}",
            has_selection,
            to_cmy
        ),
        cmd!(
            "edit.colors.toCMYK",
            "Convert to CMYK",
            ["Edit", "Edit Colors"],
            None,
            "{fill?, stroke?, includeImages?, includePatterns?, ids?} (as edit.colors.invert) store each color as a CMYK color: an RGB color takes the inks file.documentColorMode gives it, through the document's CMYK profile, or the working CMYK space, with the rendering intent of the color settings, so an RGB black takes the inks of that space; a CMYK color keeps its inks, a Lab color is separated the same way and a gray becomes black ink alone (file.documentColorMode leaves Lab and gray colors as they are); pixels are read from a table of the same separations, so theirs can differ slightly (an RGB image with transparent pixels, or with pixels a Color Mask hides, can't be stored as CMYK, stays as it is and is counted in the warning) → {changed, notChanged, warning?: set when notChanged counts any object or an image stayed as it is, warningDetails? (with images that stayed: the same warnings as separate strings)}",
            has_selection,
            |s, p| recolor_to_cmyk(s, p, "edit.colors.toCMYK", "Convert to CMYK", &to_cmyk)
        ),
        cmd!(
            "edit.colors.toGrayscale",
            "Convert to Grayscale",
            ["Edit", "Edit Colors"],
            None,
            "{fill?, stroke?, includeImages?, includePatterns?, ids?} (as edit.colors.invert; an embedded image is stored with one gray channel) → {changed, notChanged, warning?}",
            has_selection,
            |s, p| recolor_gray(s, p, "edit.colors.toGrayscale", "Convert to Grayscale", &to_gray)
        ),
        cmd!(
            "edit.colors.toRGB",
            "Convert to RGB",
            ["Edit", "Edit Colors"],
            None,
            "{fill?, stroke?, includeImages?, includePatterns?, ids?} (as edit.colors.invert) → {changed, notChanged, warning?}",
            has_selection,
            |s, p| { recolor(s, p, "edit.colors.toRGB", "Convert to RGB", &|c| c.in_model(Model::Rgb)) }
        ),
        cmd!(
            "edit.colors.toIndexed",
            "Convert to Indexed Color…",
            ["Edit", "Edit Colors"],
            None,
            "{reduction?: \"selective\" (default)|\"perceptual\"|\"adaptive\"|\"web\"|\"gray\"|\"blackWhite\" (chosen as for a PNG-8 export)|\"uniform\" (evenly spaced levels of red, green and blue: the most levels, 2 to 6, whose cube fits in `colors` with one entry left for transparency)|\"document\" (the colors of the document's swatches, at most 255), colors?: 2..256 (default 256; the most palette entries, the transparent one included; at least 9 for uniform; refused for blackWhite and document), dither?: \"diffusion\" (default)|\"pattern\"|\"noise\"|\"none\", ditherAmount?: 0..100 (default 100), ids?} store each embedded image in the selection (in groups too) as an indexed-color PNG: a palette of at most 256 RGB colors, each pixel the index of one; pixels under half opacity become one transparent entry and the others opaque, keeping their color; linked images, colorized images and the images of color glyphs in outlined type keep their pixels; each image changed becomes a new image, one undo step for all; an image that is an indexed PNG already and would show the same pixels is left as it is, and no undo step is recorded when no image changes; an image of more than 134,217,728 pixels (33,554,432 in the web app) is refused with an error and nothing changes; reduction and dither ids are read as for a PNG-8 export, ignoring case → {changed: images changed, notChanged: the locked and hidden objects Select All left out that hold an image that is not an indexed PNG yet, warning?} (as edit.colors.invert)",
            has_selection,
            to_indexed
        ),
        cmd!(
            "edit.colors.saturate",
            "Saturate…",
            ["Edit", "Edit Colors"],
            None,
            "{intensity: -100..100 (%; a number outside the range is an error), fill?, stroke?, includeImages?, includePatterns?, ids?} scale saturation by (1 + intensity/100) (a CMYK color takes its new inks through the document's CMYK profile, and black ink alone stays as it is), reaching what edit.colors.invert does → {changed, notChanged, warning?} (as edit.colors.invert)",
            has_selection,
            saturate
        ),
        cmd!(
            "edit.colors.adjustBalance",
            "Adjust Color Balance…",
            ["Edit", "Edit Colors"],
            None,
            "{mode?: \"rgb\"|\"cmyk\"|\"gray\"|\"global\" (default: from the channels given), r?, g?, b?, c?, m?, y?, k?, gray?, tint? (global mode: shifts the tints of colors and gradient stops linked to global and spot swatches, which stay linked, and leaves other colors and images alone), convert?: false (true: the results stay in the adjusted model; false: each color keeps its own), fill?, stroke?, includeImages?, includePatterns?, ids?} each channel, including tint, takes -100 to 100 (% added, default 0). Reaches what edit.colors.invert does; with mode \"cmyk\" the inks a color starts from are those edit.colors.toCMYK gives it, and without convert a color of another model goes the same share of the way to black or white as those inks' look, so it stays as it is when none of them move → {changed, notChanged, warning?} (as edit.colors.invert; with mode \"cmyk\", convert true and no ink moved, images are converted and the reply is as for edit.colors.toCMYK)",
            has_selection,
            adjust_balance
        ),
        cmd!(
            "edit.colors.blendFrontToBack",
            "Blend Front to Back",
            ["Edit", "Edit Colors"],
            None,
            "{} ≥3 filled objects (solid fills or gradient meshes, which keep their shading): intermediate fills graded between the frontmost and backmost fill. On a path directly in a graph series, the graph also stores the new fill, as for the other Blend commands (docs/mcp.md); no undo step when no fill changes → {changed}",
            has_selection,
            |s, _| blend(s, BlendOrder::Stack)
        ),
        cmd!(
            "edit.colors.blendHorizontally",
            "Blend Horizontally",
            ["Edit", "Edit Colors"],
            None,
            "{} ≥3 filled objects or meshes: fills graded between the leftmost and rightmost; no undo step when no fill changes → {changed}",
            has_selection,
            |s, _| blend(s, BlendOrder::Horizontal)
        ),
        cmd!(
            "edit.colors.blendVertically",
            "Blend Vertically",
            ["Edit", "Edit Colors"],
            None,
            "{} ≥3 filled objects or meshes: fills graded between the topmost and bottommost; no undo step when no fill changes → {changed}",
            has_selection,
            |s, _| blend(s, BlendOrder::Vertical)
        ),
        cmd!(
            query "color.harmony",
            "Color Guide",
            [],
            None,
            "{color (#rrggbbaa and #rgba are refused), rule: complementary|complementary2|splitComplementary|leftComplement|rightComplement|analogous|analogous2|monochromatic|shades|triad|triad2|triad3|tetrad|tetrad2|tetrad3|compound|compound2|highContrast|highContrast2|highContrast3|pentagram (or its label), steps?: 1..20 (4), variation?: \"tintsShades\"|\"warmCool\"|\"vividMuted\", amount?: 0..100 (50; how far the outermost steps go), limitTo?: swatch library id or name; or \"document\" (the document's swatches): every colour snaps to its nearest colour there (ΔE 2000)} the Color Guide for a base colour → {rule, colors: [\"#rrggbb\", the base first], grid: [per colour, 2·steps+1 variations from shades/cool/muted to tints/warm/vivid with the colour itself in the centre]}",
            always,
            harmony
        ),
        cmd!(
            query "color.parse",
            "Parse Color",
            [],
            None,
            "{text: a hex color or a CSS color (a hex color is #rgb, #rgba, #rrggbb or #rrggbbaa, and the # may be left out; a CSS color is rgb() or rgba() or hsl() or hsla(), space-separated with an optional / alpha or in the comma-separated legacy form, or oklch(), as CSS Color 4 defines them: https://www.w3.org/TR/css-color-4/#hex-notation, https://www.w3.org/TR/css-color-4/#rgb-functions, https://www.w3.org/TR/css-color-4/#the-hsl-notation, https://www.w3.org/TR/css-color-4/#specifying-oklab-oklch; this is a subset of CSS: a function's arguments are literal numbers, percentages, angles (deg, grad, rad or turn) and none, so calc(), var(), color-mix() and every other function, named colors and the other color spaces are errors; at most 48 characters, the spaces, tabs, line breaks and form feeds around it not counted)} the color the text gives → {color: an RGB color, the numbers written for a hex color, rgb() or hsl() and the sRGB of an oklch() color, whose chroma is lowered to fit sRGB; hex: \"#rrggbb\" of it; opacity: 0..100, the text's alpha, or null when the text gives none (CSS reads that as 100)}; values are clamped where CSS clamps them when it parses them, and an hsl() channel outside 0..255 is clipped; an hsl() color whose saturation and lightness are so large that a channel overflows to an infinity is an error, as is any other text, and so is oklch() while the working RGB space is not sRGB",
            always,
            parse_color
        ),
        cmd!(
            query "color.format",
            "Format Color",
            [],
            None,
            "{color (#rrggbbaa and #rgba are refused), opacity?: 0..100 (100), notation: \"hex\"|\"hexAlpha\"|\"rgb\"|\"hsl\"|\"oklch\"|\"cmyk\"} the color as text → {text}: hex is #rrggbb and hexAlpha #rrggbbaa (ff at 100) of the working RGB numbers, the same numbers the Color panel's hex field shows, in lowercase; rgb, hsl and oklch are CSS Color 4's rgb(), hsl() and oklch() of the same numbers (https://www.w3.org/TR/css-color-4/#rgb-functions, https://www.w3.org/TR/css-color-4/#the-hsl-notation, https://www.w3.org/TR/css-color-4/#specifying-oklab-oklch), each in the space-separated form with ` / opacity%` added when the opacity rounded to two decimal places is under 100 (99.999 writes no suffix), hsl() and oklch() to two decimal places (chroma to four), and oklch() takes up to two more where fewer would read back to another color; cmyk is \"C=0 M=50 Y=100 K=0\", as a new swatch is named, of the color in the working CMYK space through the color settings (a CMYK color keeps its own values); hex and cmyk leave the opacity out. color.parse reads every notation but cmyk back to the same #rrggbb; oklch is an error while the working RGB space is not sRGB",
            always,
            format_color
        ),
        cmd!(
            query "color.contrast",
            "Contrast",
            [],
            None,
            "{color?: a color (#rrggbbaa and #rgba are refused; default the active Fill or Stroke proxy's color, or its selected gradient stop or freeform point, or a gradient mesh's first picked point; a picked object's solid color mixed towards the fill that stains its dynamic symbol instance; recolored by the live color adjustments of its fill or stroke row, the object, and its groups and layer, as the canvas draws it; with nothing selected, new art's paint, drawn as a new path would draw it: its appearance, opacity and blend mode, in the group or layer it would go into), against?: a color or \"below\" (default: the color VectorCraft draws at the center of the selection's bounds with the selected objects hidden, as the canvas shows it without template layers and guides, also in the fills, strokes and effects of the layers around a template sublayer; with `color` omitted or null, an active fill or stroke row of a targeted layer is measured at the layer's center (without its template sublayers, unless it holds nothing else), including when the layer has measurable bounds but no objects selected, with Contents and the layer's other rows classified by paint order; a picked object of a dynamic symbol instance hides only itself and is measured at its own center; needs artwork to measure), opacity?: 0..100 (default the opacity the proxy's color is drawn with: the object's opacity times that of its groups and layer (for a picked symbol object, also of its instance and the groups of the symbol's art around it), its fill's or stroke's row (not for type's character paint) and a stop's or point's own, a colorized image's color as strongly as its pixels are dark (averaged over the 1 pt square the background is read in; an error for one picked in a symbol instance), a translucent group or layer drawing the art inside it, the art behind the object included, over what is outside it; 100 for a given `color` or while the active tool paints with the proxy's color), for?: normalText|largeText|graphics (default normalText: the category `fix` answers for)} (with \"below\", a color drawn with a blend mode other than Normal over art that is not one color where it is read is an error, and so is art drawn after the topmost selected object (or after a measured layer row or a picked object in its instance's art) that draws where the background is read) the WCAG 2 contrast ratio (https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio) of the color, drawn at that opacity over the background with the blend modes the proxy's color is drawn with (its row's, the object's and those of its groups and layer, innermost first, each blending the result with the art below it inside the object, groups and layer around it, the object's rows below its row included, and not with the paper, which the canvas puts under the art afterwards (with `against` or `opacity` given, with the background); inside an object, group or layer that isolates its blending, the modes blend only with the art it holds; Normal for a given `color` or while the active tool paints with the proxy's color), against the background, in display sRGB (in a CMYK document the color, the background and the art below each level composite as inks, as the canvas draws the document; sampled pixels convert to display colors before averaging): normal text needs 4.5:1 for AA and 7:1 for AAA, large text 3:1 and 4.5:1, and graphics 3:1 for AA; a level passes when it is met both by the unrounded ratio and by the ratio with the color, the background, the art below each group or layer, the opacities, and the color and alpha each level gives rounded to 8 bits per channel, as the canvas paints them; `ratio` is the unrounded one → {ratio, against: \"#rrggbb\" (the background in working RGB, as `against` takes it; the sampled one rounded to 8 bits (CMYK measures the display average before that rounding), so giving it back answers the same ratio unless `opacity` is omitted and a group or layer around the object is translucent, has a blend mode or isolates its blending, or a blend mode mixes with transparent art, or the measured row is translucent or blends over rows below it, since a given background includes the paper and stands for the art below each such level, or in a CMYK document, since the given background loses the individual pixels and is separated into inks again), normalText: {aa, aaa}, largeText: {aa, aaa}, graphics: {aa}, for, fix: {aa, aaa (not for graphics)}: for each level of `for`, the closest color that meets it, drawn the same way, in the model of the measured color (as the Color Wheel stores a pick): the same OKLCH hue with the lightness raised or lowered, whichever takes the smaller step, and the chroma lowered where sRGB cannot show it, that also meets the level with the color, the background, the art below each group or layer, the opacities, and the color and alpha each level gives rounded to 8 bits per channel (16 lightnesses are tested on each side and the first that passes is narrowed down, so where the passing ones fall apart in more than one stretch, a nearer one between two tested can be missed); null when the color already meets the level, or when no lightness of its hue does}",
            always,
            contrast
        ),
    ]
}

fn format_color(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.format";
    let col = p.get("color").and_then(color_value).ok_or_else(|| bad(C, "missing or invalid `color`"))?;
    let opacity = super::paint::opacity_param(p, C)?;
    let notation = match text_param(p, "notation", C)? {
        Some("hex") => Some(css::Notation::Hex),
        Some("hexAlpha") => Some(css::Notation::HexAlpha),
        Some("rgb") => Some(css::Notation::Rgb),
        Some("hsl") => Some(css::Notation::Hsl),
        Some("oklch") => Some(css::Notation::Oklch),
        Some("cmyk") => None,
        _ => return Err(bad(C, "`notation` must be hex, hexAlpha, rgb, hsl, oklch or cmyk")),
    };
    let cms = vectorcraft_color::cms::active();
    let intent = cms.settings().intent;
    let text = match notation {
        None => vectorcraft_doc::swatches::color_name(cms.convert(&col, Model::Cmyk, intent)),
        Some(css::Notation::Oklch) if !cms.rgb_is_srgb() => return Err(bad(C, "OKLCH needs sRGB as the working RGB space")),
        // The working RGB numbers, as the Color panel's hex field and color.parse read them; for
        // oklch() the working RGB space is sRGB.
        Some(n) => css::format(cms.convert(&col, Model::Rgb, intent).to_rgb_uncalibrated(), opacity, n),
    };
    Ok(json!({ "text": text }))
}

fn parse_color(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.parse";
    let text = text_param(p, "text", C)?.ok_or_else(|| bad(C, "missing `text`"))?;
    let parsed = css::parse(text).ok_or_else(|| {
        bad(C, "`text` must be a hex color (#rgb, #rgba, #rrggbb or #rrggbbaa) or a CSS rgb(), hsl() or oklch() color of at most 48 characters")
    })?;
    if parsed.space == css::Space::Oklch && !vectorcraft_color::cms::active().rgb_is_srgb() {
        return Err(bad(C, "OKLCH needs sRGB as the working RGB space"));
    }
    let [r, g, b] = parsed.rgb;
    // As paint.proxies answers an opacity: a percentage to two places.
    let opacity = parsed.alpha.map(|a| (f64::from(a) * 10_000.0).round() / 100.0);
    Ok(json!({ "color": Color::rgb(r, g, b), "hex": css::hex_of(parsed.rgb), "opacity": opacity }))
}

/// The RGB inverse of `c`, expressed in `c`'s colour model.
pub(crate) fn invert(c: Color) -> Color {
    c.invert_keep_model()
}

/// Edit › Edit Colors › Convert to CMYK: each color separated through the active color settings.
pub(crate) fn to_cmyk(c: Color) -> Color {
    c.separated()
}

/// Edit › Edit Colors › Convert to CMY: [`recolor`] into CMYK colors with no black
/// ([`cms::Cms::without_black`]). [Registration] keeps printing on every plate.
fn to_cmy(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.colors.toCMY";
    let color = |c: Color| {
        let cms = cms::active();
        cms.without_black(&c, cms.settings().intent)
    };
    let paint = |c: &mut Color, link: &mut Option<String>, _: &mut f32| {
        let new = color(*c);
        if new == *c || link.as_deref() == Some(swatch::REGISTRATION) {
            return false;
        }
        (*c, *link) = (new, None);
        true
    };
    // An image can carry the profile its own inks are read through, so the table follows the
    // settings active while the image is converted.
    let table: RefCell<Option<cms::NoBlackTable>> = RefCell::new(None);
    let pixel = |c: Color| {
        let cms = cms::active();
        let mut table = table.borrow_mut();
        if table.as_ref().is_none_or(|t| !t.is_for(&cms)) {
            *table = Some(cms::NoBlackTable::new(cms));
        }
        table.as_mut().map_or(c, |t| t.convert(&c))
    };
    let kept = Cell::new(0);
    let images = InkImages { pixel: &pixel, kept: Some(&kept) };
    let out = run_pass(s, p, C, "Convert to CMY", Recolor { ink_images: Some(images), ..Recolor::with_links(Scope::of(p, C)?, &color, &paint) })?;
    Ok(with_kept_images(out, kept.get()))
}

pub(crate) fn to_gray(c: Color) -> Color {
    c.in_model(Model::Gray)
}

/// Grayscale ink amount (0 = white, 1 = black) of a colour.
fn gray_level(c: Color) -> f32 {
    match to_gray(c) {
        Color::Gray { k } => k,
        // `in_model(Gray)` always yields Gray.
        _ => 0.0,
    }
}

/// What a recolouring pass applies to a colour that can link to a swatch (a solid colour or a
/// gradient stop): `(colour, link, tint)`, true when it changed them.
pub(crate) type LinkMap<'a> = dyn Fn(&mut Color, &mut Option<String>, &mut f32) -> bool + 'a;

/// What a pass that remakes whole images makes of one: its new copy, `None` when it stays as it is.
/// The flag says that a CMYK image shows its inks through the profile it embeds. [`TooLarge`] when
/// there isn't enough memory for those inks.
type Remake<'a> = dyn Fn(&ImageBlob, bool) -> std::result::Result<Option<ImageBlob>, TooLarge> + 'a;

/// The width, the height and the pixels, straight RGBA in sRGB, that the image of `blob` shows on the
/// canvas: a CMYK image's inks through the profile it embeds with `use_embedded_profile`, else through
/// the document's. One whose inks can't be read has the colors its file decodes to. `None` when the
/// image can't be decoded, [`TooLarge`] when there isn't enough memory for its inks.
pub(crate) fn shown_rgba(blob: &ImageBlob, use_embedded_profile: bool) -> std::result::Result<Option<(u32, u32, Vec<u8>)>, TooLarge> {
    if blob.is_cmyk() {
        if let Some(shown) = vectorcraft_render::cmyk_rgba(blob, use_embedded_profile)? {
            return Ok(Some(shown));
        }
        blob.try_cmyk()?;
    }
    Ok(blob.rgba())
}

/// How a pass stores images only as CMYK images.
#[derive(Clone, Copy)]
struct InkImages<'a> {
    /// Maps a pixel to a CMYK color, in place of the pass's color map.
    pixel: &'a dyn Fn(Color) -> Color,
    /// Counts the images that stay as they are because they can't be stored as CMYK (`None`: not
    /// counted).
    kept: Option<&'a Cell<usize>>,
}

impl InkImages<'_> {
    /// The CMYK copy of `blob`, `Ok(None)` when it prints no black already and [`NotCmyk`] when it
    /// stays as it is because it can't be stored without black. [`TooLarge`] when there isn't enough
    /// memory for its inks.
    fn convert(self, blob: &ImageBlob, use_embedded_profile: bool) -> std::result::Result<std::result::Result<Option<ImageBlob>, NotCmyk>, TooLarge> {
        // A CMYK file whose inks can't be read is taken by the colors it shows, to drop its black.
        let new = if blob.is_cmyk() {
            blob.try_map_colors(use_embedded_profile, self.pixel)?
        } else {
            match blob.try_convert_to_cmyk(use_embedded_profile, self.pixel)? {
                Ok(new) => new,
                Err(e) => return Ok(Err(e)),
            }
        };
        Ok(match new {
            Some(new) if new.is_cmyk() => Ok(Some(new)),
            // The transparent pixels of a CMYK image made it an RGB copy.
            Some(_) => Err(NotCmyk),
            None if blob.has_black() == Some(false) => Ok(None),
            None => Self::without_faint_black(blob).map(Some).ok_or(NotCmyk),
        })
    }

    /// The copy of an opaque CMYK image whose black is too faint for 8-bit inks, which have none of
    /// it. It keeps the image's CMYK profile and the resolution its file declares. `None` for other
    /// images.
    fn without_faint_black(blob: &ImageBlob) -> Option<ImageBlob> {
        let inks = match extra_samples_tiff_inks(&blob.bytes).ok()? {
            Some((inks, alpha)) => alpha.iter().all(|&a| a == 255).then_some(inks),
            None => blob.cmyk(),
        }?;
        if inks.data.as_chunks::<4>().0.iter().any(|px| px[3] > 0) {
            return None;
        }
        ImageBlob::cmyk_tiff_with_icc_at(&inks, blob.cmyk_icc_profile().as_deref(), vectorcraft_doc::ppi::resolution(&blob.bytes))
    }
}

/// The objects a pass recolors, and the locked and hidden objects the selection left out, each
/// with whether it is hidden ([`pass_targets`]).
type Targets = (Vec<NodeId>, Vec<(NodeId, bool)>);

/// Apply `f`, which moves linked colors to other tints of their swatches, to `p` ([`map_links`]). A gradient stop that
/// prints a spot ink with process plates takes the color of its mix at the new tint, and the other stops the source of
/// their tints. True when `p` changed.
fn shift_tints(d: &Document, p: &mut Paint, f: &LinkMap) -> bool {
    let tints: Vec<f32> = match &*p {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.tint).collect(),
        _ => vec![],
    };
    let changed = map_links(p, f);
    if changed && let Paint::Gradient(g) = p {
        let cms = cms::active();
        for (stop, _) in g.gradient.stops.iter_mut().zip(tints).filter(|(stop, was)| stop.tint != *was) {
            if let (Some(name), Some(plates)) = (&stop.swatch, stop.plates)
                && let Some(mix) = vectorcraft_doc::inks::mixed_stop_color(d, &cms, name, stop.tint, plates, cms.settings().intent)
            {
                stop.color = mix;
            }
        }
        d.source_stops(&mut g.gradient);
    }
    changed
}

/// The identity colour map (a pass that only maps linked colours).
fn same(c: Color) -> Color {
    c
}

/// What a recolouring pass covers: fills (with the points of gradient meshes), strokes, the pixels
/// of embedded images and the art of patterns (params `fill`, `stroke`, `includeImages`,
/// `includePatterns`; all on by default).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Scope {
    pub fill: bool,
    pub stroke: bool,
    pub images: bool,
    pub patterns: bool,
}

impl Scope {
    /// The scope `p` gives; each switch left out (or null) is on. A switch that is not true or false,
    /// such as `"false"`, is an error that names `cmd`.
    pub(crate) fn of(p: &Value, cmd: &str) -> Result<Self> {
        Ok(Self {
            fill: switch_or(p, "fill", true, cmd)?,
            stroke: switch_or(p, "stroke", true, cmd)?,
            images: switch_or(p, "includeImages", true, cmd)?,
            patterns: switch_or(p, "includePatterns", true, cmd)?,
        })
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many passes over the document [`Recolor::run`] made on this thread.
    static RECOLOR_PASSES: Cell<usize> = const { Cell::new(0) };
}

/// Object → what [`Recolor`] does to its colors.
type EachMap = HashMap<NodeId, Box<dyn Fn(Color) -> Color>>;

/// One recolouring pass, the colour visitor Edit Colors and Recolor Artwork share: `f` maps the
/// solid colours and gradient stops of fills, strokes and text runs, gradient-mesh points, the
/// pixels of embedded images without a colorize paint and the art of patterns used as fills or
/// strokes. A recoloured image becomes a new image and a recoloured pattern a new pattern swatch
/// ("Dots 2"); the originals stay as they are for other objects. A CMYK image gives `f` its inks,
/// and an image whose new colors are all CMYK is stored as a CMYK image
/// ([`ImageBlob::map_colors`]). Colours that change lose their
/// swatch link. Only nodes that change are kept as copies.
pub(crate) struct Recolor<'a> {
    f: &'a dyn Fn(Color) -> Color,
    /// Maps the colors of each recolored object that it lists in place of `f`. Only for a scope without
    /// images and patterns: the pass makes one copy of each of those for all objects.
    each: Option<&'a EachMap>,
    /// Maps solid colours and gradient stops with their link and tint in place of `f`.
    links: Option<&'a LinkMap<'a>>,
    /// `links` moves colors to other tints of their swatches, which gradient stops follow ([`shift_tints`]).
    source_stops: bool,
    scope: Scope,
    /// Recolored images are stored with one gray channel ([`ImageBlob::map_gray`]).
    gray_images: bool,
    /// `f` only converts colors to CMYK: an image that can't be stored as a CMYK image keeps its
    /// pixels ([`ImageBlob::convert_to_cmyk`]), so running the pass again changes nothing, and is
    /// counted here, except in a [`Self::trial`] pass.
    to_cmyk: Option<&'a Cell<usize>>,
    /// Makes each embedded image's new copy in place of `f` (`None`: it stays as it is).
    remake: Option<&'a Remake<'a>>,
    /// Stores embedded images only as CMYK images, mapped in place of `f`.
    ink_images: Option<InkImages<'a>>,
    /// Image key, embedded-profile policy and whether a color mask hides pixels → the key of its
    /// recolored copy (`None`: unchanged, [`NotCmyk`]: unchanged and counted in `to_cmyk` or by
    /// `ink_images`).
    images: HashMap<(String, bool, bool), std::result::Result<Option<String>, NotCmyk>>,
    /// Key of a recolored image and the color mask its original had (as text) → its new color mask.
    masks: HashMap<(String, String), ColorMask>,
    /// The pass only finds out what it would change ([`Self::would_change`]): color masks stay.
    trial: bool,
    /// Pattern name → the name of its recoloured copy (`None`: unchanged, or being recoloured).
    patterns: HashMap<String, Option<String>>,
    new_images: Vec<(String, ImageBlob)>,
    new_patterns: Vec<PatternDef>,
    /// Objects inside the recolored ones that keep their colors, with everything inside them.
    skip: HashSet<NodeId>,
    changed: usize,
    /// There wasn't enough memory for the inks of one of the images: [`Self::run`] refuses.
    too_large: Option<TooLarge>,
}

impl<'a> Recolor<'a> {
    pub(crate) fn new(scope: Scope, f: &'a dyn Fn(Color) -> Color) -> Self {
        Self {
            f,
            each: None,
            links: None,
            source_stops: false,
            scope,
            gray_images: false,
            to_cmyk: None,
            remake: None,
            ink_images: None,
            images: HashMap::new(),
            masks: HashMap::new(),
            trial: false,
            patterns: HashMap::new(),
            new_images: vec![],
            new_patterns: vec![],
            skip: HashSet::new(),
            changed: 0,
            too_large: None,
        }
    }

    /// A pass that maps only solid colours and gradient stops, with their swatch link and tint
    /// (`links`); meshes and images keep their colours.
    pub(crate) fn links(scope: Scope, links: &'a LinkMap<'a>) -> Self {
        Self { links: Some(links), source_stops: true, ..Self::new(Scope { images: false, ..scope }, &same) }
    }

    /// A pass that maps solid colours and gradient stops with their swatch link and tint
    /// (`links`), and meshes, images and patterns through `f`.
    pub(crate) fn with_links(scope: Scope, f: &'a dyn Fn(Color) -> Color, links: &'a LinkMap<'a>) -> Self {
        Self { links: Some(links), ..Self::new(scope, f) }
    }

    /// A pass that maps colors as this one does, with nothing recolored yet. It counts no kept images.
    fn again(&self) -> Self {
        Self {
            each: self.each,
            links: self.links,
            source_stops: self.source_stops,
            gray_images: self.gray_images,
            to_cmyk: self.to_cmyk,
            remake: self.remake,
            ink_images: self.ink_images.map(|i| InkImages { kept: None, ..i }),
            skip: self.skip.clone(),
            ..Self::new(self.scope, self.f)
        }
    }

    /// The entries of `objects` (ids, each with a flag) whose object this pass would change, other
    /// than by swatch links alone, its patterns' tiles included. The document stays as it is.
    pub(crate) fn would_change<T: Copy>(mut self, d: &Document, objects: &[(NodeId, T)]) -> Vec<(NodeId, T)> {
        self.trial = true;
        let tried: Vec<(&Node, Node, T)> =
            objects.iter().filter_map(|&(id, flag)| d.node(id).and_then(|n| Some((n, self.subtree(d, n)?, flag)))).collect();
        let same = self.link_only_copies(d);
        tried.into_iter().filter_map(|(n, m, flag)| (without_links(m, &same) != without_links(n.clone(), &same)).then_some((n.id, flag))).collect()
    }

    /// The patterns this pass has copied whose copy differs from the original only by swatch
    /// links: the copy's name → the original's. A copy whose tile uses other copies counts when
    /// those copies do.
    fn link_only_copies(&self, d: &Document) -> HashMap<String, String> {
        let art = |v: &[Arc<Node>], same: &HashMap<String, String>| v.iter().map(|n| without_links((**n).clone(), same)).collect::<Vec<_>>();
        let copies: HashMap<&str, &PatternDef> = self.new_patterns.iter().map(|p| (p.name.as_str(), p)).collect();
        let pairs: Vec<(&String, &String, &PatternDef, &PatternDef)> = self
            .patterns
            .iter()
            .filter_map(|(old, new)| {
                let new = new.as_ref()?;
                Some((new, old, d.pattern(old)?, *copies.get(new.as_str())?))
            })
            .collect();
        let mut same = HashMap::new();
        loop {
            let found: Vec<(String, String)> = pairs
                .iter()
                .filter(|(new, _, original, copy)| !same.contains_key(*new) && art(&original.art, &same) == art(&copy.art, &same))
                .map(|(new, old, _, _)| ((*new).clone(), (*old).clone()))
                .collect();
            if found.is_empty() {
                return same;
            }
            same.extend(found);
        }
    }

    /// Recolour the objects `ids` and everything inside them (each once), add the new images and
    /// pattern swatches, and return the number of paints, meshes and images changed. An error, the
    /// document left as it is, when there isn't enough memory for the inks of one of the images, and when
    /// the new patterns would copy the opacity masks that objects of a tile share into too many objects
    /// ([`super::object::check_shared_masks`]).
    pub(crate) fn run(mut self, d: &mut Document, ids: &[NodeId]) -> Result<usize> {
        #[cfg(test)]
        RECOLOR_PASSES.set(RECOLOR_PASSES.get() + 1);
        let targets: HashSet<NodeId> = ids.iter().copied().collect();
        let layers: Vec<(usize, Node)> = d.layers.iter().enumerate().filter_map(|(i, l)| Some((i, self.find(d, l, &targets)?))).collect();
        if let Some(e) = self.too_large {
            return Err(EngineError::Other(e.to_string()));
        }
        super::object::check_shared_masks(self.new_patterns.iter().flat_map(|p| &p.art).map(|n| &**n))?;
        for (i, l) in layers {
            d.layers[i] = Arc::new(l);
        }
        for (k, b) in self.new_images {
            d.images.entry(k).or_insert(b);
        }
        for mut def in self.new_patterns {
            def.art = d.reid_stored_parts(&def.art).into_iter().map(Arc::new).collect();
            super::patterncmds::add_pattern(d, def);
        }
        Ok(self.changed)
    }

    /// `n` with the targets inside it recoloured, or `None` when nothing changed.
    fn find(&mut self, d: &Document, n: &Arc<Node>, targets: &HashSet<NodeId>) -> Option<Node> {
        if targets.contains(&n.id) {
            if let Some(f) = self.each.and_then(|each| each.get(&n.id)) {
                self.f = &**f;
            }
            return self.subtree(d, n);
        }
        let mut out: Option<Node> = None;
        for (i, c) in n.children()?.iter().enumerate() {
            if let Some(new) = self.find(d, c, targets) {
                out.get_or_insert_with(|| (**n).clone()).children_mut()?[i] = Arc::new(new);
            }
        }
        out
    }

    /// `n` recoloured (through the shared colour visitor), or `None` when nothing changed.
    fn subtree(&mut self, d: &Document, n: &Node) -> Option<Node> {
        let Scope { fill, stroke, images, .. } = self.scope;
        let mut m = n.clone();
        let changed = recolor_node(&mut m, Reach { fill, stroke, images }, &mut Visit { pass: self, d });
        self.changed += changed;
        (changed > 0).then_some(m)
    }

    /// Recolour one paint: true when it changed.
    fn paint(&mut self, d: &Document, p: &mut Paint) -> bool {
        if self.ink_images.is_some()
            && let Paint::Gradient(g) = p
        {
            // Black printed beside a spot ink goes with the link: the stop keeps the color it shows,
            // which `links` then maps.
            for s in &mut g.gradient.stops {
                if s.swatch.as_deref() != Some(swatch::REGISTRATION) && s.plates.is_some_and(|[_, _, _, k]| k > 0.0) {
                    s.swatch = None;
                }
            }
        }
        match p {
            Paint::Pattern { pattern, .. } if self.scope.patterns => self.pattern(d, pattern).map(|new| *pattern = new).is_some(),
            _ => match self.links {
                Some(f) => {
                    // A new tint of a stop's own ink leaves its process plates, and another color takes them off.
                    if self.source_stops { shift_tints(d, p, f) } else { replace_links(p, f) }
                }
                None => map_paint(p, self.f),
            },
        }
    }

    /// The key of image `key` recoloured (one copy per pass), `None` when no pixel changes. An image
    /// with pixels a color mask hides (`masked`) isn't stored as CMYK, which can't be masked.
    fn image(&mut self, d: &Document, key: &str, embedded_profile: bool, masked: bool) -> Option<String> {
        // A CMYK document shows every image's inks through its own profile.
        let use_embedded_profile = embedded_profile && d.color_mode != vectorcraft_doc::ColorMode::Cmyk;
        let cache_key = (key.to_owned(), use_embedded_profile, masked);
        let new = if let Some(done) = self.images.get(&cache_key) {
            done.clone()
        } else {
            let blob = d.images.get(key)?;
            let new = if masked && (self.ink_images.is_some() || self.to_cmyk.is_some()) {
                Ok(Err(NotCmyk))
            } else if let Some(images) = self.ink_images {
                images.convert(blob, use_embedded_profile)
            } else if self.to_cmyk.is_some() {
                cms::with_ink_table(|| blob.try_convert_to_cmyk(use_embedded_profile, self.f))
            } else {
                self.recoloured(blob, use_embedded_profile, masked).map(Ok)
            };
            let new = new.unwrap_or_else(|e| {
                self.too_large = Some(e);
                Ok(None)
            });
            let new = new.map(|copy| {
                copy.map(|blob| {
                    let k = blob.content_key();
                    self.new_images.push((k.clone(), blob));
                    k
                })
            });
            self.images.insert(cache_key, new.clone());
            new
        };
        if new.is_err()
            && !self.trial
            && let Some(kept) = self.to_cmyk.or_else(|| self.ink_images.and_then(|i| i.kept))
        {
            kept.set(kept.get() + 1);
        }
        new.unwrap_or_default()
    }

    /// Image `blob` recoloured, `None` when no pixel changes (`masked`: see [`Self::image`]). An
    /// image that isn't stored as CMYK shows its new inks in RGB. A pass with `ink_images` converts
    /// whole images there ([`InkImages::convert`]), and only the key colors of color masks here.
    /// [`TooLarge`] when there isn't enough memory for the inks of a CMYK image.
    fn recoloured(&self, blob: &ImageBlob, use_embedded_profile: bool, masked: bool) -> std::result::Result<Option<ImageBlob>, TooLarge> {
        let f = self.ink_images.map_or(self.f, |images| images.pixel);
        if let Some(remake) = self.remake {
            remake(blob, use_embedded_profile)
        } else if self.gray_images {
            // The pass makes grays, so it takes each pixel as the gray of the display color it is.
            let gray = |rgb: [u8; 3]| f(Color::from_display_rgb_in(rgb.map(|v| f32::from(v) / 255.0), Model::Gray)).to_rgba8(1.0)[0];
            Ok(shown_rgba(blob, use_embedded_profile)?.and_then(|shown| blob.map_gray(shown, gray)))
        } else {
            let f = |c| match f(c) {
                ink @ Color::Cmyk { .. } if masked => ink.in_model(Model::Rgb),
                new => new,
            };
            cms::with_ink_table(|| blob.try_map_colors(use_embedded_profile, f))
        }
    }

    /// Bring color mask `mask` along when its image's pixels were recoloured from image `own` into
    /// image `new` (each mask once per pass): it hides the same pixels of the new image
    /// ([`super::recolored_color_mask`]), and its key colors are recoloured, for the next time it is
    /// made. A mask whose masked pixels are missing or can't be made, and one that hides nothing
    /// because the image was CMYK, is left for [`super::refresh_color_masks`] to make from the new
    /// pixels.
    fn color_mask(&mut self, d: &Document, mask: &mut ColorMask, own: &str, new: &str) {
        // The image's new key already tells a trial pass that the object changes.
        if self.trial {
            return;
        }
        let at = (new.to_owned(), format!("{mask:?}"));
        if let Some(done) = self.masks.get(&at) {
            *mask = done.clone();
            return;
        }
        let Some(source) = d.images.get(own) else { return };
        // The pass reads the colors as numbers of the image's own pixels.
        if let Some(colors) = super::mask_colors_in_numbers_of(d, source, mask) {
            mask.colors = colors;
        }
        let recolor = |colors: &[[u8; 3]], icc: Option<&[u8]>, gray: bool| self.mask_colors(colors, icc, gray);
        let made = if mask.key == own {
            None
        } else {
            let copy = self.new_images.iter().find(|(k, _)| k == new).map(|(_, copy)| copy);
            d.images.get(&mask.key).zip(copy).and_then(|(shown, copy)| super::recolored_color_mask(mask, &recolor, [source, shown, copy]))
        };
        if let Some((colors, shown)) = made {
            mask.colors = colors;
            mask.from = new.to_owned();
            mask.key = shown.content_key();
            self.new_images.push((mask.key.clone(), shown));
        } else {
            if super::hides_its_colors(mask) {
                let (icc, gray) = source.sample_pixels_with_profile(&[]).map_or((None, false), |(_, icc, kind)| (icc, kind == ProfileKind::Gray));
                mask.colors = self.mask_colors(&mask.colors, icc.as_deref(), gray);
            }
            if mask.key == own && !source.is_cmyk() {
                mask.from = new.to_owned();
            }
            // The colors are numbers of the new image already: the mask made for it takes them as they are.
            mask.key = new.to_owned();
        }
        self.masks.insert(at, mask.clone());
    }

    /// Key colors `colors` of a color mask, recoloured as pixels in those colors are of an image
    /// with ICC profile `icc`, `gray` or not.
    fn mask_colors(&self, colors: &[[u8; 3]], icc: Option<&[u8]>, gray: bool) -> Vec<[u8; 3]> {
        // Every pass reads the image's pixels through its profile ([`ImageBlob::map_colors`],
        // [`shown_rgba`]).
        let profile = source_icc::source_profile(icc, !gray);
        let mut colors = colors.to_vec();
        for c in &mut colors {
            if let Some(p) = &profile {
                let gray = p.kind == ProfileKind::Gray;
                let mut px = [[c[0], c[1], c[2], 255]];
                // A gray profile converts only grays.
                if (!gray || (c[0] == c[1] && c[1] == c[2]))
                    && source_icc::rgba_in_srgb(&mut px, p, gray, &mut source_icc::Scratch::default()).is_some()
                {
                    let [[r, g, b, _]] = px;
                    *c = [r, g, b];
                }
            }
            // One pixel is an RGB image, which no recoloring refuses for want of memory.
            let new = one_pixel(*c).and_then(|px| self.recoloured(&px, false, true).ok().flatten()).and_then(|new| new.rgba());
            if let Some([r, g, b, ..]) = new.as_ref().map(|(_, _, px)| px.as_slice()) {
                *c = [*r, *g, *b];
            }
        }
        colors
    }

    /// The name of pattern `name` recoloured (one copy per pass), `None` when its colours stay.
    fn pattern(&mut self, d: &Document, name: &str) -> Option<String> {
        if let Some(done) = self.patterns.get(name) {
            return done.clone();
        }
        // A pattern inside its own art is left as it is.
        self.patterns.insert(name.to_string(), None);
        let mut def = d.pattern(name)?.clone();
        // The whole tile is recoloured, whichever of the object's paints uses the pattern.
        let (scope, before) = (self.scope, self.changed);
        self.scope = Scope { fill: true, stroke: true, ..scope };
        for n in &mut def.art {
            if let Some(new) = self.subtree(d, n) {
                *n = Arc::new(new);
            }
        }
        let changed = self.changed > before;
        (self.scope, self.changed) = (scope, before);
        if !changed {
            return None;
        }
        def.name = unique_name(name, |n| d.swatch_name_taken(n) || d.pattern(n).is_some() || self.new_patterns.iter().any(|p| p.name == n));
        let new = def.name.clone();
        self.new_patterns.push(def);
        self.patterns.insert(name.to_string(), Some(new.clone()));
        Some(new)
    }
}

/// A PNG of one opaque pixel of color `c`.
fn one_pixel(c: [u8; 3]) -> Option<ImageBlob> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let image = Image::from_raw(1, 1, ChannelLayout::Rgb, SampleType::U8, c.to_vec()).ok()?;
    Some(ImageBlob::png(encode(&image, Format::Png, &EncodeOptions::default()).ok()?))
}

/// `n` with the swatch links of its paints and its children's removed, each color kept as it
/// shows, and each pattern named in `same` (a copy → its original) by its original's name.
fn without_links(mut n: Node, same: &HashMap<String, String>) -> Node {
    for p in vectorcraft_doc::swatches::node_paints_mut(&mut n) {
        map_links(p, &|_, link, _| link.take().is_some());
        match p {
            Paint::Gradient(g) => g.swatch = None,
            Paint::Pattern { pattern, .. } => {
                if let Some(original) = same.get(pattern.as_str()) {
                    *pattern = original.clone();
                }
            }
            _ => {}
        }
    }
    if let NodeKind::Mesh(m) = &mut n.kind {
        m.points.iter_mut().for_each(|p| (p.swatch, p.tint) = (None, 1.0));
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            *c = Arc::new(without_links((**c).clone(), same));
        }
    }
    n
}

/// What a pass over document `d` does to each colour the shared visitor meets.
struct Visit<'p, 'a> {
    pass: &'p mut Recolor<'a>,
    d: &'p Document,
}

impl ColorVisitor for Visit<'_, '_> {
    fn paint(&mut self, p: &mut Paint) -> bool {
        self.pass.paint(self.d, p)
    }
    fn color(&mut self, c: Color) -> Color {
        (self.pass.f)(c)
    }
    fn image(&mut self, key: &str, embedded_profile: bool, masked: bool) -> Option<String> {
        self.pass.image(self.d, key, embedded_profile, masked)
    }
    fn color_mask(&mut self, mask: &mut ColorMask, own: &str, new: &str) {
        self.pass.color_mask(self.d, mask, own, new);
    }
    /// Only the pass that takes out the black reaches them.
    fn type_paths(&self) -> bool {
        self.pass.ink_images.is_some()
    }
    fn enters(&mut self, n: &Node) -> bool {
        !self.pass.skip.contains(&n.id)
    }
}

pub(crate) fn recolor(s: &mut Session, p: &Value, cmd: &str, label: &str, f: &dyn Fn(Color) -> Color) -> Result<Value> {
    run_pass(s, p, cmd, label, Recolor::new(Scope::of(p, cmd)?, f))
}

/// [`recolor`] that leaves the objects `skip` inside the recolored ones, and everything inside them, as they are.
pub(crate) fn recolor_except(s: &mut Session, p: &Value, cmd: &str, label: &str, f: &dyn Fn(Color) -> Color, skip: HashSet<NodeId>) -> Result<Value> {
    run_pass(s, p, cmd, label, Recolor { skip, ..Recolor::new(Scope::of(p, cmd)?, f) })
}

/// [`recolor`] where `f` gives gray colors, so embedded images are stored with one gray channel.
fn recolor_gray(s: &mut Session, p: &Value, cmd: &str, label: &str, f: &dyn Fn(Color) -> Color) -> Result<Value> {
    run_pass(s, p, cmd, label, Recolor { gray_images: true, ..Recolor::new(Scope::of(p, cmd)?, f) })
}

/// [`recolor`] where `f` only converts colors to CMYK, so an embedded image that can't be stored as
/// a CMYK image stays as it is and is counted in the reply ([`with_kept_images`]).
fn recolor_to_cmyk(s: &mut Session, p: &Value, cmd: &str, label: &str, f: &dyn Fn(Color) -> Color) -> Result<Value> {
    let kept = Cell::new(0);
    let out = run_pass(s, p, cmd, label, Recolor { to_cmyk: Some(&kept), ..Recolor::new(Scope::of(p, cmd)?, f) })?;
    Ok(with_kept_images(out, kept.get()))
}

/// The reply `out` of a pass that left `kept` images as they are because they can't be stored as
/// CMYK images: its `warning` counts them, and its `warningDetails` then lists each warning on its
/// own.
fn with_kept_images(mut out: Value, kept: usize) -> Value {
    let images = match kept {
        0 => return out,
        1 => "1 image that can't be stored as CMYK, such as one with transparent pixels, was left unchanged".to_string(),
        n => format!("{n} images that can't be stored as CMYK, such as ones with transparent pixels, were left unchanged"),
    };
    let warnings: Vec<String> = out.get("warning").and_then(Value::as_str).map(str::to_string).into_iter().chain([images]).collect();
    out["warning"] = json!(warnings.join(". "));
    out["warningDetails"] = json!(warnings);
    out
}

/// [`recolor`] with solid colours and gradient stops mapped through `links`, with their swatch
/// link and tint.
pub(crate) fn recolor_links(s: &mut Session, p: &Value, cmd: &str, label: &str, f: &dyn Fn(Color) -> Color, links: &LinkMap) -> Result<Value> {
    run_pass(s, p, cmd, label, Recolor::with_links(Scope::of(p, cmd)?, f, links))
}

/// Run `pass` on the `ids` param's objects (default: the selection) as one undo step named `label`,
/// or none when the pass changes nothing; errors name the command `cmd`. The reply's `notChanged` counts the locked and hidden objects the
/// selection left out ([`left_out`]) that the pass would have changed.
fn run_pass(s: &mut Session, p: &Value, cmd: &str, label: &str, pass: Recolor) -> Result<Value> {
    let (ids, left) = match ids_param(p, "ids", cmd)? {
        Some(v) => (v, vec![]),
        None => {
            let roots = selected_roots(s)?;
            let st = s.doc()?;
            let left = left_out(&st.doc, st.isolation, &roots);
            (roots, left)
        }
    };
    let colorized_ok = super::paint::check_colorized(&s.doc()?.doc).is_ok();
    let (n, not_changed) = edit_if_changed(s, label, |_, d| {
        let not_changed = NotChanged::of(pass.again().would_change(d, &left).into_iter().map(|(_, hidden)| hidden));
        let n = keeping_series_paint(d, &ids, |d| {
            let n = pass.run(d, &ids)?;
            super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(cmd, e))?;
            Ok(n)
        })?;
        Ok(((n, not_changed), n > 0))
    })?;
    let mut out = json!({ "changed": n });
    not_changed.report(&mut out);
    Ok(out)
}

/// [`Session::edit`] for an Edit Colors pass, which may change nothing: `f` runs on a copy of the
/// document (it gets the document as it is too) and returns its result with whether it changed the
/// copy. Only a changed copy becomes the document, as one undo step named `label`; otherwise the
/// undo and redo steps and the saved state stay as they were.
pub(crate) fn edit_if_changed<T>(s: &mut Session, label: &str, f: impl FnOnce(&Document, &mut Document) -> Result<(T, bool)>) -> Result<T> {
    let (value, doc) = prepare_edit_if_changed(s, f)?;
    if let Some(doc) = doc {
        s.edit(label, |d, _| {
            *d = doc;
            Ok(())
        })?;
    }
    Ok(value)
}

/// Prepare a conditional edit for a caller that needs to commit with its own edit method.
pub(crate) fn prepare_edit_if_changed<T>(
    s: &mut Session,
    f: impl FnOnce(&Document, &mut Document) -> Result<(T, bool)>,
) -> Result<(T, Option<Document>)> {
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    // A typing session ends here as `s.edit` would end it, before the copy is taken, so that the
    // copy holds what was typed.
    if !s.previewing && super::typing_in_progress(s) {
        super::settle_interaction(s)?;
    }
    let before = s.doc()?.doc.clone();
    let mut doc = (*before).clone();
    let (v, changed) = f(&before, &mut doc)?;
    Ok((v, changed.then_some(doc)))
}

/// Run `recolor` on `d` (it returns how many objects it changed) over `roots`, then store on their graphs what it changed
/// on the graph series marks and graph labels among `roots` and inside them, so the marks and every label of a kind keep
/// their new paint when the graph is drawn again.
pub(crate) fn keeping_series_paint(d: &mut Document, roots: &[NodeId], recolor: impl FnOnce(&mut Document) -> Result<usize>) -> Result<usize> {
    let marks = super::graph::series_marks_in(d, roots);
    let labels = super::graph::labels_in(d, roots);
    let before = (!marks.is_empty() || !labels.is_empty()).then(|| d.clone());
    let n = recolor(d)?;
    if let Some(before) = before.filter(|_| n > 0) {
        super::appearance::capture_series_changes(&before, d, &marks);
        super::graph::capture_label_changes(&before, d, &labels, true, Some(roots));
    }
    Ok(n)
}

/// The objects a recolor of `roots` leaves out of the art the user meant to recolor, each with
/// whether it is hidden (otherwise it is locked). When `roots` are exactly the objects Select All
/// takes (in isolation mode, those of the isolated group), these are the objects beside them that
/// Select All skips: hidden or locked objects, the objects of hidden or locked layers and
/// sublayers, and, outside isolation mode, objects on locked artboards (counted as locked). The art
/// of template layers and the objects inside a group are not listed. With any other `roots`, none.
pub(crate) fn left_out(d: &Document, iso: Option<NodeId>, roots: &[NodeId]) -> Vec<(NodeId, bool)> {
    fn visit(n: &Node, hidden: bool, locked: bool, all: &HashSet<NodeId>, board_locked: &dyn Fn(&Node) -> bool, out: &mut Vec<(NodeId, bool)>) {
        for c in n.children().into_iter().flatten() {
            if c.is_template() || c.is_ruler_guide() {
                continue;
            }
            let (hidden, locked) = (hidden || !c.visible, locked || c.locked);
            if c.is_layer() {
                visit(c, hidden, locked, all, board_locked, out);
            } else if !all.contains(&c.id) && (hidden || locked || board_locked(c)) {
                out.push((c.id, hidden));
            }
        }
    }
    let all: HashSet<NodeId> = super::select::selectable(d, iso).into_iter().collect();
    let picked: HashSet<NodeId> = roots.iter().copied().collect();
    if picked.is_empty() || picked != all {
        return vec![];
    }
    let mut out = vec![];
    match iso.and_then(|i| d.node(i)) {
        Some(c) => visit(c, false, false, &all, &|_| false, &mut out),
        None => {
            let boards = d.locked_artboards();
            let board_locked = |n: &Node| !boards.is_empty() && boards.holds(n);
            for l in d.layers.iter().filter(|l| !l.is_template()) {
                visit(l, !l.visible, l.locked, &all, &board_locked, &mut out);
            }
        }
    }
    out
}

/// How many locked and hidden objects a recolor left out ([`left_out`]) although it would have
/// changed their colors. An object both hidden and locked counts as hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotChanged {
    pub locked: usize,
    pub hidden: usize,
}

impl NotChanged {
    /// The counts of objects given by whether each is hidden.
    pub(crate) fn of(hidden: impl IntoIterator<Item = bool>) -> Self {
        hidden.into_iter().fold(Self::default(), |n, h| if h { Self { hidden: n.hidden + 1, ..n } } else { Self { locked: n.locked + 1, ..n } })
    }

    /// Add `notChanged` to reply `out`, and a `warning`, which the app shows in its status bar,
    /// when any object is counted.
    pub(crate) fn report(self, out: &mut Value) {
        out["notChanged"] = json!({ "locked": self.locked, "hidden": self.hidden });
        if let Some(w) = self.warning() {
            out["warning"] = json!(w);
        }
    }

    fn warning(self) -> Option<String> {
        let part = |n: usize, kind: &str| match n {
            0 => None,
            1 => Some(format!("1 {kind} object")),
            n => Some(format!("{n} {kind} objects")),
        };
        match (part(self.locked, "locked"), part(self.hidden, "hidden")) {
            (Some(locked), Some(hidden)) => Some(format!("Recolor completed; {locked} and {hidden} were left unchanged")),
            (Some(objects), None) | (None, Some(objects)) if self.locked + self.hidden == 1 => {
                Some(format!("Recolor completed; {objects} was left unchanged"))
            }
            (Some(objects), None) | (None, Some(objects)) => Some(format!("Recolor completed; {objects} were left unchanged")),
            (None, None) => None,
        }
    }
}

/// The objects a pass recolors (the `ids` param's, default: the selection's) and the locked and
/// hidden objects the selection left out ([`left_out`]), each with whether it is hidden.
fn pass_targets(s: &Session, p: &Value, cmd: &str) -> Result<Targets> {
    Ok(match ids_param(p, "ids", cmd)? {
        Some(v) => (v, vec![]),
        None => {
            let roots = selected_roots(s)?;
            let st = s.doc()?;
            let left = left_out(&st.doc, st.isolation, &roots);
            (roots, left)
        }
    })
}

/// Edit › Edit Colors › Convert to Indexed Color: the embedded images of the objects stored as
/// indexed-color PNGs ([`Indexing`]). The pass runs on a copy of the document, so no undo step is
/// recorded when no image changes.
fn to_indexed(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.colors.toIndexed";
    let indexing = Indexing::of(s, p)?;
    let remake = |b: &ImageBlob, use_embedded_profile: bool| indexing.convert(b, use_embedded_profile);
    let images = Scope { fill: false, stroke: false, images: true, patterns: false };
    let pass = Recolor { remake: Some(&remake), ..Recolor::new(images, &same) };
    // A left-out image counts as one the pass would change when it is an image that is not an
    // indexed PNG yet; it is not converted to find out. The empty PNG only gives it a new key.
    let would = |b: &ImageBlob, _: bool| Ok((!b.indexed_png() && b.pixel_size().is_some()).then(|| ImageBlob::png(vec![])));
    let (ids, left) = pass_targets(s, p, C)?;
    let (n, not_changed) = edit_if_changed(s, "Convert to Indexed Color", |now, doc| {
        let colorized_ok = super::paint::check_colorized(now).is_ok();
        let not_changed = NotChanged::of(
            Recolor { remake: Some(&would), ..Recolor::new(images, &same) }.would_change(now, &left).into_iter().map(|(_, hidden)| hidden),
        );
        let n = pass.run(doc, &ids)?;
        if let Some((w, h)) = indexing.too_large.get() {
            return Err(bad(C, format!("an image of {w} × {h} pixels is too large to convert (at most {} pixels)", Indexing::MAX_PIXELS)));
        }
        super::paint::check_colorized_kept(colorized_ok, doc).map_err(|e| bad(C, e))?;
        Ok(((n, not_changed), n > 0))
    })?;
    let mut out = json!({ "changed": n });
    not_changed.report(&mut out);
    Ok(out)
}

/// How Convert to Indexed Color reduces an image's colors: the palette options of a PNG-8
/// export, with transparency kept and no matte, and the fixed palette of the uniform and document
/// reductions.
struct Indexing {
    options: PaletteOptions,
    fixed: Option<Vec<[u8; 3]>>,
    /// The size of an image [`Self::convert`] left as it is because it has more than
    /// [`Self::MAX_PIXELS`] pixels.
    too_large: Cell<Option<(u32, u32)>>,
}

impl Indexing {
    /// The most pixels an image may have. Converting one holds at most about 8 bytes a pixel at
    /// once: decoding (the decoded samples and the RGBA), quantizing (the RGBA, the colors and the
    /// indices) and writing the PNG after the RGBA is freed (the indices, the packed and filtered
    /// rows and the compressed data). 16 bytes a pixel keeps that within [`MAX_RASTER_ALLOC`] twice
    /// over.
    const MAX_PIXELS: u64 = MAX_RASTER_ALLOC / 16;

    /// The reduction `p` asks for (see `edit.colors.toIndexed`); a value out of range or of the
    /// wrong type is an error. Reduction and dither ids are read as a PNG-8 export reads them.
    fn of(s: &Session, p: &Value) -> Result<Self> {
        const C: &str = "edit.colors.toIndexed";
        let reduction = text_param(p, "reduction", C)?.unwrap_or("selective");
        let colors = match p.get("colors") {
            None | Some(Value::Null) => None,
            Some(v) => {
                Some(v.as_u64().filter(|n| (2..=256).contains(n)).ok_or_else(|| bad(C, "`colors` must be a whole number from 2 to 256"))? as u16)
            }
        };
        let dither = match text_param(p, "dither", C)? {
            None => Dither::Diffusion,
            Some(d) => Dither::from_id(d).ok_or_else(|| bad(C, format!("unknown dither `{d}` (diffusion, pattern, noise or none)")))?,
        };
        let dither_amount = match p.get("ditherAmount") {
            None | Some(Value::Null) => 100,
            Some(v) => {
                v.as_f64().filter(|x| (0.0..=100.0).contains(x)).ok_or_else(|| bad(C, "`ditherAmount` must be a number from 0 to 100"))?.round() as u8
            }
        };
        let options = |r: Reduction| PaletteOptions {
            colors: colors.unwrap_or(256),
            reduction: r,
            dither,
            dither_amount,
            transparency: true,
            matte: None,
            ..PaletteOptions::default()
        };
        let refuse_colors = |name: &str| match colors {
            Some(_) => Err(bad(C, format!("`colors` does not apply to the {name} reduction"))),
            None => Ok(()),
        };
        let fixed = |palette: Vec<[u8; 3]>| Self { options: options(Reduction::Adaptive), fixed: Some(palette), too_large: Cell::new(None) };
        Ok(match reduction.to_ascii_lowercase().as_str() {
            "uniform" => {
                let n = colors.unwrap_or(256);
                // One entry is kept for transparent pixels.
                let levels =
                    (2..=6u16).rev().find(|l| l.pow(3) < n).ok_or_else(|| bad(C, "`colors` must be at least 9 for the uniform reduction"))?;
                let level = |i: u16| (u32::from(i) * 255 / u32::from(levels - 1)) as u8;
                let mut palette = Vec::with_capacity(usize::from(levels.pow(3)));
                for r in 0..levels {
                    for g in 0..levels {
                        for b in 0..levels {
                            palette.push([level(r), level(g), level(b)]);
                        }
                    }
                }
                fixed(palette)
            }
            "document" => {
                refuse_colors("document")?;
                let mut palette: Vec<[u8; 3]> = vec![];
                for c in s.doc()?.doc.swatches_iter().filter_map(|sw| sw.paint.color()) {
                    let [r, g, b, _] = c.to_rgba8(1.0);
                    if !palette.contains(&[r, g, b]) {
                        palette.push([r, g, b]);
                    }
                }
                if palette.is_empty() {
                    return Err(bad(C, "the document has no color swatches"));
                }
                if palette.len() > 255 {
                    return Err(bad(C, format!("the document's swatches hold {} colors; the document reduction takes at most 255", palette.len())));
                }
                fixed(palette)
            }
            id => {
                let r = Reduction::from_id(id).ok_or_else(|| {
                    bad(C, format!("unknown reduction `{reduction}` (selective, perceptual, adaptive, web, gray, blackWhite, uniform or document)"))
                })?;
                if r == Reduction::BlackWhite {
                    refuse_colors("blackWhite")?;
                }
                Self { options: options(r), fixed: None, too_large: Cell::new(None) }
            }
        })
    }

    /// Image `b`, as it shows on the canvas ([`shown_rgba`]), as an indexed-color PNG at the
    /// resolution its file declares; `None` when it can't be decoded, when it has more than
    /// [`Self::MAX_PIXELS`] pixels (noted in `too_large`), or when it is an indexed PNG already and
    /// every pixel would show as it does. [`TooLarge`] when there isn't enough memory for the inks of
    /// a CMYK image.
    fn convert(&self, b: &ImageBlob, use_embedded_profile: bool) -> std::result::Result<Option<ImageBlob>, TooLarge> {
        let Some((w, h)) = b.pixel_size() else { return Ok(None) };
        if u64::from(w) * u64::from(h) > Self::MAX_PIXELS {
            self.too_large.set(Some((w, h)));
            return Ok(None);
        }
        let Some((w, h, rgba)) = shown_rgba(b, use_embedded_profile)? else { return Ok(None) };
        let ix = match &self.fixed {
            Some(palette) => quantize_to(&rgba, w, h, &self.options, palette),
            None => quantize(&rgba, w, h, &self.options),
        };
        if b.indexed_png() && shows_same(&ix, &rgba) {
            return Ok(None);
        }
        // The PNG writer's buffers take the place of the pixels.
        drop(rgba);
        Ok(encode_indexed(&ix, &PngOptions::default()).ok().map(|png| b.png_at_own_resolution(png)))
    }
}

/// Whether palette image `ix` shows every pixel of straight RGBA `rgba` as it is: transparent
/// where they are transparent, and the same color where they are opaque.
fn shows_same(ix: &Indexed, rgba: &[u8]) -> bool {
    let px = rgba.as_chunks::<4>().0;
    px.len() == ix.indices.len()
        && px.iter().zip(&ix.indices).all(|(p, &i)| match (p[3], ix.transparent == Some(i)) {
            (0, clear) => clear,
            (255, false) => ix.palette.get(usize::from(i)).is_some_and(|c| c[..] == p[..3]),
            _ => false,
        })
}

fn saturate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.colors.saturate";
    let i = (super::in_range(f64_req(p, "intensity", C)?, "intensity", (-100.0, 100.0), C)? / 100.0) as f32;
    recolor(s, p, C, "Saturate", &move |c| {
        let [h, sat, v] = c.to_hsb();
        let to = (sat * (1.0 + i)).clamp(0.0, 1.0);
        // A color whose saturation stays the same is returned as it is, so it keeps its swatch link.
        if sat <= 0.0 || to == sat {
            return c;
        }
        // Black ink alone is a gray: what saturation it shows is a trace of its profile's black.
        c.inked_gray_or(c, || c.changed_to(hsb_to_rgb([h, to, v])))
    })
}

fn adjust_balance(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.colors.adjustBalance";
    for key in ["r", "g", "b", "c", "m", "y", "k", "gray", "tint"] {
        super::number_in(p, key, 0.0, (-100.0, 100.0), C)?;
    }
    let convert = switch_or(p, "convert", false, C)?;
    let given = |keys: &[&str]| keys.iter().any(|k| p.get(*k).is_some());
    let mode = match text_param(p, "mode", C)? {
        Some(m) => m.to_ascii_lowercase(),
        None if given(&["c", "m", "y", "k"]) => "cmyk".into(),
        None if given(&["gray"]) => "gray".into(),
        None if given(&["r", "g", "b"]) => "rgb".into(),
        None if given(&["tint"]) => "global".into(),
        None => return Err(bad(C, "give a mode or r/g/b, c/m/y/k, gray or tint adjustments")),
    };
    // A saved step can hold a number outside the range, which counts as its nearest end.
    let g = |k: &str| (f64_or(p, k, 0.0).clamp(-100.0, 100.0) / 100.0) as f32;
    let cl = |v: f32| v.clamp(0.0, 1.0);
    let adjust: Box<dyn Fn(Color) -> Color> = match mode.as_str() {
        "rgb" => {
            let (dr, dg, db) = (g("r"), g("g"), g("b"));
            let moved = move |[r, g, b]: [f32; 3]| [cl(r + dr), cl(g + dg), cl(b + db)];
            Box::new(move |c| {
                // The kept model takes the display numbers themselves: the working RGB space may
                // not hold them.
                if convert { c.in_model(Model::Rgb).showing(moved(c.to_rgb())) } else { c.changed_by(moved) }
            })
        }
        "cmyk" => {
            let (dc, dm, dy, dk) = (g("c"), g("m"), g("y"), g("k"));
            Box::new(move |c| {
                let [cc, m, y, k] = c.inks().map(cl);
                let to = Color::cmyk(cl(cc + dc), cl(m + dm), cl(y + dy), cl(k + dk));
                if convert || c.model() == Model::Cmyk {
                    return to;
                }
                // A gray is black ink, which moves by the amount asked for.
                if let (Color::Gray { k }, true) = (c, [dc, dm, dy] == [0.0; 3]) {
                    return Color::gray(cl(k + dk));
                }
                // A color that keeps another model goes the same share of the way to black or white as
                // the look of its inks, which may not print the color itself.
                let (was, now, shown) = (Color::cmyk(cc, m, y, k).to_rgb(), to.to_rgb(), c.to_rgb());
                let toward = |i: usize| match (was[i], now[i], shown[i]) {
                    (was, now, shown) if now < was => shown * now / was,
                    (was, now, shown) if now > was => shown + (1.0 - shown) * (now - was) / (1.0 - was),
                    (.., shown) => shown,
                };
                if was == now { c } else { c.showing([0, 1, 2].map(|i| cl(toward(i)))) }
            })
        }
        "gray" => {
            let dgray = g("gray");
            Box::new(move |c| Color::gray(cl(gray_level(c) + dgray)))
        }
        "global" => {
            // Each linked colour moves to the shifted tint of its global swatch's current colour.
            let d = &s.doc()?.doc;
            let bases: HashMap<String, swatch::InkColor> = d.swatches_iter().filter_map(|w| Some((w.name.clone(), d.ink_color(&w.name)?))).collect();
            let dt = g("tint");
            let shift = move |c: &mut Color, link: &mut Option<String>, tint: &mut f32| {
                let Some(base) = link.as_ref().and_then(|l| bases.get(l)) else { return false };
                let t = cl(*tint + dt);
                if t == *tint {
                    return false;
                }
                (*tint, *c) = (t, base.tinted(t));
                true
            };
            return run_pass(s, p, C, "Adjust Colors", Recolor::links(Scope::of(p, C)?, &shift));
        }
        other => return Err(bad(C, format!("unknown mode `{other}` (rgb|cmyk|gray|global)"))),
    };
    let f = move |c| {
        let out = adjust(c);
        if convert { out } else { keep_model(c, out) }
    };
    match mode.as_str() {
        "gray" if convert => recolor_gray(s, p, C, "Adjust Colors", &f),
        // With no ink moved, only the conversion is left.
        "cmyk" if convert && ["c", "m", "y", "k"].iter().all(|k| g(k) == 0.0) => recolor_to_cmyk(s, p, C, "Adjust Colors", &f),
        _ => recolor(s, p, C, "Adjust Colors", &f),
    }
}

enum BlendOrder {
    Stack,
    Horizontal,
    Vertical,
}

/// Leaf objects with a solid fill, and gradient meshes, among the selection (paint order), those in
/// groups and layers and the key objects of blends included. A Live Paint group gives its faces and
/// edges only, also in a compound shape, so its hidden source paths are left out.
fn filled_leaves(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    fn visit(n: &Node, out: &mut Vec<NodeId>) {
        match &n.kind {
            NodeKind::Group { children, .. } if is_live_paint(n) => {
                let parts: HashSet<NodeId> = faces(n).into_iter().chain(edges(n)).map(|part| part.id).collect();
                for c in children.iter().filter(|c| parts.contains(&c.id)) {
                    visit(c, out);
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Blend { children, .. } => {
                for c in children {
                    visit(c, out);
                }
            }
            _ => {
                if fill_color(n).is_some() {
                    out.push(n.id);
                }
            }
        }
    }
    let mut out = vec![];
    for r in roots {
        if let Some(n) = d.node(*r) {
            visit(n, &mut out);
        }
    }
    out
}

/// The colour an object blends by: its solid fill, or the average of a mesh's points.
fn fill_color(n: &Node) -> Option<Color> {
    match &n.kind {
        NodeKind::Text(t) => t.first_style().fill.color(),
        NodeKind::Image(_) => n.extras().colorize.as_deref().and_then(Paint::color).or_else(|| n.appearance.fill_paint().color()),
        NodeKind::Mesh(m) => {
            let k = m.points.len() as f32;
            let sum = m.points.iter().map(|p| p.color.to_rgb()).reduce(|a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]])?;
            Some(Color::from_display_rgb(sum.map(|v| v / k)))
        }
        _ => n.appearance.fill_paint().color(),
    }
}

/// `ids` ordered by the coordinate `along` of the center of each object's bounds. Objects at the same
/// place keep their order.
fn by_center(d: &Document, ids: &[NodeId], along: fn(craft_geom::Point) -> f64) -> Vec<NodeId> {
    let center = |id: NodeId| d.node(id).and_then(|n| n.geometric_bounds()).map(|b| b.center()).unwrap_or_default();
    let mut placed: Vec<(f64, NodeId)> = ids.iter().map(|id| (along(center(*id)), *id)).collect();
    placed.sort_by(|a, b| a.0.total_cmp(&b.0));
    placed.into_iter().map(|(_, id)| id).collect()
}

/// Fill each of `ids` between the first and the last one with the color at its place in the list
/// between the two colors of `ends`, in color model `model`. Returns the number of paints and meshes
/// changed. One pass recolors all the objects. In a damaged file where the list names an id twice,
/// another pass starts at each repeated id, so the later place in the list decides.
fn blend_between(d: &mut Document, ids: &[NodeId], ends: [Color; 2], model: Model) -> Result<usize> {
    let fills = Scope { fill: true, stroke: false, images: false, patterns: false };
    let last = ids.len().saturating_sub(1);
    let (mut at, mut changed) = (1, 0);
    while at < last {
        let start = at;
        let mut each = EachMap::new();
        while at < last && !each.contains_key(&ids[at]) {
            let c = lerp_color(&ends[0], &ends[1], at as f32 / last as f32).in_model(model);
            each.insert(ids[at], blend_map(d.node(ids[at]), c));
            at += 1;
        }
        changed += Recolor { each: Some(&each), ..Recolor::new(fills, &same) }.run(d, &ids[start..at])?;
    }
    Ok(changed)
}

/// What a blend does to the colors of `n` to give it color `c`: a mesh moves its average to `c` and
/// keeps its shading, and every other object takes `c`.
fn blend_map(n: Option<&Node>, c: Color) -> Box<dyn Fn(Color) -> Color> {
    match n.map(|n| (&n.kind, fill_color(n))) {
        Some((NodeKind::Mesh(_), Some(mean))) => {
            let ([cr, cg, cb], [mr, mg, mb]) = (c.to_rgb(), mean.to_rgb());
            Box::new(move |p| p.changed_by(|[r, g, b]| [r + cr - mr, g + cg - mg, b + cb - mb].map(|v| v.clamp(0.0, 1.0))))
        }
        _ => Box::new(move |_| c),
    }
}

fn blend(s: &mut Session, order: BlendOrder) -> Result<Value> {
    let roots = selected_roots(s)?;
    let d = &s.doc()?.doc;
    let mut ids = filled_leaves(d, &roots);
    if ids.len() < 3 {
        return Err(EngineError::Other("Blend colors: select at least three objects with filled colours".into()));
    }
    match order {
        BlendOrder::Stack => {
            // Front to back: frontmost first.
            ids.reverse();
        }
        BlendOrder::Horizontal => ids = by_center(d, &ids, |c| c.x),
        BlendOrder::Vertical => ids = by_center(d, &ids, |c| c.y),
    }
    let first = ids.first().and_then(|id| d.node(*id)).and_then(fill_color).unwrap_or_default();
    let last = ids.last().and_then(|id| d.node(*id)).and_then(fill_color).unwrap_or_default();
    // Ends in one model blend in it; mixed ones give colours in the document's model, which mix the
    // inks of both ends when that is CMYK.
    let model = if first.model() == last.model() { first.model() } else { d.color_mode.model() };
    let [first, last] = [first, last].map(|c| if model == Model::Cmyk { c.separated() } else { c });
    let label = match order {
        BlendOrder::Stack => "Blend Front to Back",
        BlendOrder::Horizontal => "Blend Horizontally",
        BlendOrder::Vertical => "Blend Vertically",
    };
    let colorized_ok = super::paint::check_colorized(&s.doc()?.doc).is_ok();
    let run = |d: &mut Document| -> Result<usize> {
        let changed = blend_between(d, &ids, [first, last], model)?;
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(label, e))?;
        Ok(changed)
    };
    let changed = edit_if_changed(s, label, |_, d| keeping_series_paint(d, &ids, run).map(|n| (n, n > 0)))?;
    Ok(json!({ "changed": changed }))
}

fn harmony(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.harmony";
    let base = p.get("color").and_then(color_value).ok_or_else(|| bad(C, "missing or invalid `color`"))?;
    let rule = text_param(p, "rule", C)?.ok_or_else(|| bad(C, "missing `rule`"))?;
    let rule = harmony::parse(rule).ok_or_else(|| {
        let ids: Vec<&str> = Harmony::ALL.iter().map(|h| h.id()).collect();
        bad(C, format!("unknown rule `{rule}` ({})", ids.join("|")))
    })?;
    check_numbers(p, &["steps", "amount"], C)?;
    let mut opts = GuideOptions::default();
    if let Some(n) = super::recorded_index(p, "steps", C)? {
        opts.steps = u32::try_from(n).unwrap_or(u32::MAX);
    }
    if let Some(v) = text_param(p, "variation", C)? {
        opts.variation = harmony::parse_variation(v).ok_or_else(|| bad(C, format!("unknown variation `{v}` (tintsShades|warmCool|vividMuted)")))?;
    }
    if let Some(a) = p.get("amount").and_then(Value::as_f64) {
        opts.amount = a as f32;
    }
    let mut g = Guide::new(base, rule, &opts);
    if let Some(palette) = super::swatchlib::limit_param(s, p, C)? {
        g = g.limited(&palette);
    }
    let hex = |cs: &[Color]| cs.iter().map(Color::to_hex).collect::<Vec<_>>();
    Ok(json!({ "rule": rule.id(), "colors": hex(&g.colors), "grid": g.grid.iter().map(|r| hex(r)).collect::<Vec<_>>() }))
}

/// The side, in points, of the square [`color_below`] renders.
const BELOW_SIDE: f64 = 1.0;
/// The pixels per point [`color_below`] renders at.
const BELOW_SCALE: f64 = 4.0;
/// The paper the canvas puts under the art, in display sRGB: white, on an artboard and off it.
const PAPER: [f32; 3] = [1.0; 3];

/// What `color.contrast` measures a color against: the background, and how the color is drawn over
/// it (its row, object, groups and layer, each with its blend mode and opacity over the art below
/// it). The Color Wheel panel's contrast lines measure many colors against one.
#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    /// The background in display sRGB.
    against: [f32; 3],
    /// Rounded background display average, independent of the measured color.
    rounded_against: [f32; 3],
    /// The background cells and the levels the color is drawn through.
    cells: Vec<ContrastCell>,
    /// The background in working RGB, rounded to 8 bits, as the answer writes it.
    written: [u8; 3],
    /// The paper under sampled art; a given background instead uses each cell’s background.
    paper: Option<Planes>,
    /// The solid paint and amount a fill stains the picked object of a dynamic symbol instance with.
    stain: Option<(Paint, f32)>,
    /// The live color adjustments the measured color is drawn through, one per level, innermost
    /// first.
    adjust: Vec<effects::ColorMap>,
    /// The global or spot swatch the measured color is linked to, with its tint.
    link: Option<(String, f32)>,
    /// Whether each of the document's global swatches is a spot color, which Duotone reads; empty
    /// without adjustments.
    spots: HashMap<String, bool>,
    /// Whether the canvas shows 100 % K alone as black (a rich black Appearance of Black).
    rich_black: bool,
    /// Whether colors composite as ink planes (a CMYK document).
    inks: bool,
    /// Whether a zero-opacity level removes the entire selected contribution.
    invisible: bool,
    /// Whether a blended sample must stay uniform when black coverage becomes visible.
    check_black_coverage: bool,
}

/// One background cell and its levels. Identical CMYK pixels share a weighted cell; RGB uses
/// one cell for its averaged background.
#[derive(Clone, Debug, PartialEq)]
struct ContrastCell {
    count: usize,
    under: Planes,
    passes: Vec<Pass>,
}

/// Merge only identical replay inputs, retaining their contribution to the display average.
fn coalesce_cells(cells: Vec<ContrastCell>) -> Vec<ContrastCell> {
    let mut unique: Vec<ContrastCell> = Vec::with_capacity(cells.len());
    for cell in cells {
        if let Some(same) = unique.iter_mut().find(|same| same.under == cell.under && same.passes == cell.passes) {
            same.count += cell.count;
        } else {
            unique.push(cell);
        }
    }
    unique
}

/// A replay's display average and whether rich-black coverage makes it nonuniform.
struct ContrastReplay {
    display: [f32; 3],
    mixed_black: bool,
}

fn average_display(colors: impl Iterator<Item = [f32; 3]>) -> [f32; 3] {
    weighted_display(colors.map(|color| (color, 1)))
}

fn weighted_display(colors: impl Iterator<Item = ([f32; 3], usize)>) -> [f32; 3] {
    let mut sum = [0.0f64; 3];
    let mut count = 0;
    for (color, weight) in colors {
        for (sum, value) in sum.iter_mut().zip(color) {
            *sum += f64::from(value) * weight as f64;
        }
        count += weight;
    }
    sum.map(|v| (v / count.max(1) as f64) as f32)
}

/// A color as [`contrast`] composites it, as the renderer draws the document, each plane blended on
/// its own: in an RGB document its display sRGB three times; in a CMYK document, drawn by ink
/// planes, its complemented C, M and Y inks and its complemented K as a gray ([`cmyk_planes`]),
/// then the gray the renderer's black coverage pass paints for it (0 for 100 % K alone in vector
/// art, which a rich black Appearance of Black shows as black, else 1).
pub type Planes = [[f32; 3]; 3];

/// One level of a [`Backdrop`]: its blend mode and opacity, the art below it (a color and its
/// alpha), whether it isolates its blending, and the alpha of the art
/// below it inside the level around it, when the next level does not isolate.
#[derive(Clone, Debug, PartialEq)]
struct Pass {
    blend: BlendMode,
    opacity: f32,
    backdrop: (Planes, f32),
    isolate: bool,
    inner: f32,
}

/// A color drawn through the levels so far: the color, its alpha, and the alpha of what the next
/// level out holds drawn alone.
type Through = (Planes, f32, f32);

impl Pass {
    /// What the level draws for color and alpha `x`, drawn over the art below it: a level that
    /// does not isolate takes that art back out by `alone`, the alpha of what it holds drawn alone,
    /// even in Normal mode, so the next composition includes the backdrop only once.
    fn source(&self, x: (Planes, f32), alone: f32) -> (Planes, f32) {
        if self.isolate {
            return x;
        }
        if alone <= 0.0 {
            return (x.0, 0.0);
        }
        let b = self.backdrop;
        let out = std::array::from_fn(|p| std::array::from_fn(|i| ((x.0[p][i] * x.1 - (1.0 - alone) * b.0[p][i] * b.1) / alone).clamp(0.0, 1.0)));
        (out, alone)
    }

    /// `d` drawn through the level. The level's opacity applies to what it holds, a level that
    /// isolates its blending carries out the alpha of what it holds composited on its own, and the
    /// art beside it in the level around it adds to the alpha once.
    fn draw(&self, (color, alpha, alone): Through) -> Through {
        let source = self.source((color, alpha), alone);
        let drawn = if self.isolate { alpha } else { alone } * self.opacity.clamp(0.0, 1.0);
        let (color, alpha) = composite(self.blend, source, self.opacity, self.backdrop);
        (color, alpha, drawn + self.inner * (1.0 - drawn))
    }

    /// The level with its opacity, the art below it and its alphas passed through `q`.
    fn with(&self, q: impl Fn(f32) -> f32) -> Pass {
        let (color, alpha) = self.backdrop;
        Pass { opacity: q(self.opacity), backdrop: (color.map(|p| p.map(&q)), q(alpha)), inner: q(self.inner), ..self.clone() }
    }
}

/// [`wcag::over`] for each plane.
fn over_planes(fg: Planes, opacity: f32, bg: Planes) -> Planes {
    std::array::from_fn(|p| wcag::over(fg[p], opacity, bg[p]))
}

/// The [`Planes`] of inks `inks`, with the black coverage gray `coverage`.
fn ink_planes(inks: [f32; 4], coverage: f32) -> Planes {
    let [cmy, k] = cmyk_planes(inks);
    [cmy, k, [coverage; 3]]
}

/// What color `c` of vector art composites as in an RGB document (`inks` false) or a CMYK one
/// ([`Planes`]).
fn planes_of(cms: &vectorcraft_color::cms::Cms, rich_black: bool, inks: bool, c: &Color) -> Planes {
    if !inks {
        return [shown_rgb(cms, rich_black, c); 3];
    }
    let inks = cms.to_cmyk(c, cms.settings().intent);
    let [c, m, y, k] = inks;
    ink_planes(inks, if c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0 { 0.0 } else { 1.0 })
}

#[cfg(test)]
thread_local! {
    static DISPLAY_CONVERSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The display sRGB the canvas shows for composited `planes`: in a CMYK document their inks
/// through the color settings; with a rich black Appearance of Black, 100 % K alone shows darker
/// by as much as the black coverage gray lets through, as the renderer composes the ink planes.
fn planes_display(rich_black: bool, inks: bool, planes: Planes) -> [f32; 3] {
    if !inks {
        return planes[0];
    }
    let [c, m, y, k] = planes_cmyk(planes[0], planes[1][0]);
    #[cfg(test)]
    DISPLAY_CONVERSIONS.set(DISPLAY_CONVERSIONS.get().saturating_add(1));
    let rgb = vectorcraft_render::display_inks([c, m, y, k]);
    if rich_black && c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0 { rgb.map(|v| v * planes[2][0].clamp(0.0, 1.0)) } else { rgb }
}

impl Backdrop {
    /// `c` as the measured object draws it, unlinked as a pick stores it: the picked object of a
    /// dynamic symbol instance that a fill stains mixes its solid color towards the stain, and the
    /// live color adjustments of its row, the object and the groups and layer around it then
    /// recolor it.
    pub fn drawn_color(&self, c: &Color) -> Color {
        self.drawn_linked(c, None)
    }

    /// [`Backdrop::drawn_color`] for `c` linked to swatch `link` at a tint, as the paint holds it:
    /// each level's adjustments recolor it with its link ([`effects::ColorMap::apply_link`]).
    fn drawn_linked(&self, c: &Color, link: Option<&(String, f32)>) -> Color {
        let (mut c, (mut name, mut tint)) = (*c, link.map_or((None, 1.0), |(n, t)| (Some(n.clone()), *t)));
        if let Some((stain, amount)) = &self.stain {
            let paint = Paint::Solid { color: c, swatch: name.clone(), tint };
            if let Paint::Solid { color, swatch, tint: shown } = vectorcraft_doc::symbol_overrides::stained_paint(&paint, stain, *amount) {
                (c, name, tint) = (color, swatch, shown);
            }
        }
        for map in &self.adjust {
            map.apply_link(&mut c, &mut name, &mut tint, &|n| self.spots.get(n).copied());
        }
        c
    }

    /// What the canvas composites for `c` drawn as the measured object draws it ([`Planes`]),
    /// through `cms` and the Appearance of Black the backdrop was read with.
    pub fn shown(&self, cms: &vectorcraft_color::cms::Cms, c: &Color) -> Planes {
        planes_of(cms, self.rich_black, self.inks, &self.drawn_color(c))
    }

    /// [`Backdrop::shown`] for the measured color `c`, with the swatch link it has.
    fn shown_measured(&self, cms: &vectorcraft_color::cms::Cms, c: &Color) -> Planes {
        planes_of(cms, self.rich_black, self.inks, &self.drawn_linked(c, self.link.as_ref()))
    }

    /// The display sRGB the canvas shows for `shown` drawn as the measured color is drawn, over the
    /// background.
    pub fn front(&self, shown: Planes) -> [f32; 3] {
        // Replaying a contribution that disappears completely can differ from the background by
        // a container's render-time ink rounding. A row with surviving lower paint must replay.
        if self.invisible {
            return self.against;
        }
        self.replay(shown, false).display
    }

    /// The display sRGB the canvas shows for composited `planes`.
    fn display(&self, planes: Planes) -> [f32; 3] {
        planes_display(self.rich_black, self.inks, planes)
    }

    /// The contrast ratio of `shown`, drawn as the measured color is drawn, against the background.
    pub fn ratio(&self, shown: Planes) -> f64 {
        wcag::contrast_ratio(self.front(shown), self.against)
    }

    /// The ink or display planes of one cell after replay at the canvas's channel precision.
    fn rounded_cell(&self, shown: Planes, cell: &ContrastCell) -> Planes {
        let eight = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        let painted = |c: Planes| c.map(|p| p.map(eight));
        let (color, alpha, _) = cell.passes.iter().fold((painted(shown), 1.0f32, 1.0f32), |d, p| {
            let (color, alpha, alone) = p.with(eight).draw(d);
            (painted(color), eight(alpha), eight(alone))
        });
        if alpha >= 1.0 { color } else { painted(over_planes(color, alpha, painted(self.paper.unwrap_or(cell.under)))) }
    }

    /// Replay once per cell, retaining the same coverage qualification for measurement, fixes,
    /// and contour candidates. The display conversion also supplies the average, without a
    /// second conversion of the foreground just to check coverage.
    fn replay(&self, shown: Planes, rounded: bool) -> ContrastReplay {
        let eight = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        let mut span = None::<([f32; 3], [f32; 3])>;
        let mut pure_black = false;
        let display = weighted_display(self.cells.iter().map(|cell| {
            let planes = if rounded {
                self.rounded_cell(shown, cell)
            } else {
                let (color, alpha, _) = cell.passes.iter().fold((shown, 1.0f32, 1.0f32), |d, p| p.draw(d));
                if alpha >= 1.0 { color } else { over_planes(color, alpha, self.paper.unwrap_or(cell.under)) }
            };
            let display = self.display(planes);
            if self.check_black_coverage {
                let [c, m, y, k] = planes_cmyk(planes[0], planes[1][0]);
                pure_black |= c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0;
                let (lo, hi) = span.get_or_insert((display, display));
                for i in 0..3 {
                    lo[i] = lo[i].min(display[i]);
                    hi[i] = hi[i].max(display[i]);
                }
            }
            (if rounded { display.map(eight) } else { display }, cell.count)
        }));
        let mixed = span.is_some_and(|(lo, hi)| lo.into_iter().zip(hi).any(|(a, b)| b - a > 1.0 / 255.0));
        ContrastReplay { display, mixed_black: pure_black && mixed }
    }

    /// The lower unrounded or 8-bit ratio used to grade AA and AAA. Zero means a blended
    /// candidate makes black coverage visibly nonuniform, so it cannot be offered as a passing
    /// correction or contour point. A measurement of that color reports an error instead.
    pub fn rated(&self, shown: Planes) -> f64 {
        if self.invisible {
            return 1.0;
        }
        let (front, rounded) = (self.replay(shown, false), self.replay(shown, true));
        if front.mixed_black || rounded.mixed_black {
            return 0.0;
        }
        let eight = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        let against = if self.inks { self.rounded_against } else { self.against.map(eight) };
        wcag::contrast_ratio(front.display, self.against).min(wcag::contrast_ratio(rounded.display, against))
    }

    /// The background as `#rrggbb` in working RGB, the form a color param takes.
    pub fn against_hex(&self) -> String {
        let [r, g, b] = self.written;
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

/// The display sRGB the canvas shows for `c` through `cms`: with a rich black Appearance of Black,
/// 100 % K alone shows as black.
fn shown_rgb(cms: &vectorcraft_color::cms::Cms, rich_black: bool, c: &Color) -> [f32; 3] {
    match *c {
        Color::Cmyk { c, m, y, k } if rich_black && c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0 => [0.0; 3],
        _ => cms.display_rgb(c),
    }
}

/// The unrounded display sRGB `color.contrast` uses for a given color or background in session
/// `s`, with its document color mode and on-screen Appearance of Black. CMYK documents separate
/// the source color through `cms` and show the inks through the canvas conversion.
pub fn contrast_shown(s: &Session, cms: &vectorcraft_color::cms::Cms, c: &Color) -> [f32; 3] {
    let rich_black = s.prefs.black_on_screen == "rich";
    let inks = s.active().is_some_and(|st| st.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk);
    planes_display(rich_black, inks, planes_of(cms, rich_black, inks, c))
}

/// Display sRGB `srgb` as a color in the model of `like`, as a pick on the Color Wheel stores it:
/// an RGB color in the working RGB space, a CMYK or Lab color converted with the color settings, a
/// Gray color as gray.
fn in_model_of(cms: &vectorcraft_color::cms::Cms, srgb: [f32; 3], like: &Color) -> Color {
    let [r, g, b] = cms.srgb_to_rgb(srgb);
    let rgb = Color::rgb(r, g, b);
    match like {
        Color::Rgb { .. } => rgb,
        Color::Cmyk { .. } => {
            let [c, m, y, k] = cms.to_cmyk(&rgb, cms.settings().intent);
            Color::cmyk(c, m, y, k)
        }
        Color::Lab { .. } => {
            let l = cms.lab(&rgb);
            Color::lab(l.l, l.a, l.b)
        }
        Color::Gray { .. } => keep_model(*like, rgb),
    }
}

/// The closest color in the model of `color` whose contrast against `backdrop` meets `minimum`
/// ([`wcag::closest_passing`]), checked as the canvas shows it once stored (a symbol's stain
/// and live color adjustments included), by [`Backdrop::rated`]. None when `color` already meets it by [`Backdrop::rated`], or
/// when no lightness of its hue does.
fn closest_passing(backdrop: &Backdrop, color: &Color, minimum: f64) -> Option<Color> {
    let cms = vectorcraft_color::cms::active();
    let ratio = |srgb: [f32; 3]| backdrop.rated(backdrop.shown(&cms, &in_model_of(&cms, srgb, color)));
    if backdrop.rated(backdrop.shown_measured(&cms, color)) >= minimum {
        return None;
    }
    let fix = wcag::closest_passing(shown_rgb(&cms, backdrop.rich_black, color), minimum, &ratio)?;
    Some(in_model_of(&cms, fix, color))
}

fn contrast(s: &mut Session, p: &Value) -> Result<Value> {
    contrast_measure(s, p).map(|(answer, _)| answer)
}

/// `color.contrast`'s answer for params `p`, and what it measured the color against.
pub fn contrast_measure(s: &Session, p: &Value) -> Result<(Value, Backdrop)> {
    const C: &str = "color.contrast";
    let category = match p.get("for") {
        None | Some(Value::Null) => Category::NormalText,
        Some(v) => {
            let key = "for";
            let ids: Vec<&str> = Category::ALL.iter().map(|c| c.id()).collect();
            v.as_str().and_then(Category::parse).ok_or_else(|| bad(C, format!("`{key}` must be one of {}", ids.join(", "))))?
        }
    };
    let (color, backdrop) = contrast_backdrop(s, p)?;
    let shown = backdrop.shown_measured(&vectorcraft_color::cms::active(), &color);
    let (ratio, rated) = (backdrop.ratio(shown), backdrop.rated(shown));
    let levels = |c: Category| {
        let (aa, aaa) = c.passes(rated);
        match aaa {
            Some(aaa) => json!({ "aa": aa, "aaa": aaa }),
            None => json!({ "aa": aa }),
        }
    };
    let fix = |minimum: f64| match closest_passing(&backdrop, &color, minimum) {
        Some(c) => serde_json::to_value(c).unwrap_or(Value::Null),
        None => Value::Null,
    };
    let fixes = match category.minimums() {
        (aa, Some(aaa)) => json!({ "aa": fix(aa), "aaa": fix(aaa) }),
        (aa, None) => json!({ "aa": fix(aa) }),
    };
    let answer = json!({
        "ratio": ratio,
        "against": backdrop.against_hex(),
        "normalText": levels(Category::NormalText),
        "largeText": levels(Category::LargeText),
        "graphics": levels(Category::Graphics),
        "for": category.id(),
        "fix": fixes,
    });
    Ok((answer, backdrop))
}

/// The color `color.contrast` measures for params `p`, as stored (before a symbol's stain), and
/// what it measures it against.
fn contrast_backdrop(s: &Session, p: &Value) -> Result<(Color, Backdrop)> {
    let (color, backdrop) = contrast_reading(s, p, true)?;
    let color = color.ok_or_else(|| bad("color.contrast", no_color()))?;
    Ok((color, backdrop))
}

/// What a color picked for the active proxy would be measured against by `color.contrast` with
/// params `p` (without `color`), also when the proxy has no color to measure (None, a pattern): the
/// Color Wheel's contrast lines show where a pick would pass.
pub fn contrast_pick_backdrop(s: &Session, p: &Value) -> Result<Backdrop> {
    contrast_reading(s, p, false).map(|(_, backdrop)| backdrop)
}

/// [`contrast_backdrop`], with None for the color when the proxy has none, which is an error when
/// `need_color`.
fn contrast_reading(s: &Session, p: &Value, need_color: bool) -> Result<(Option<Color>, Backdrop)> {
    const C: &str = "color.contrast";
    check_numbers(p, &["opacity"], C)?;
    let opacity = match p.get("opacity").and_then(Value::as_f64) {
        Some(o) if (0.0..=100.0).contains(&o) => Some(o as f32 / 100.0),
        Some(_) => {
            let key = "opacity";
            return Err(bad(C, format!("`{key}` must be from 0 to 100")));
        }
        None => None,
    };
    let below = p.get("against").is_none_or(|v| v.is_null() || v.as_str() == Some("below"));
    let given = p.get("color").is_some_and(|v| !v.is_null());
    let layer_row = if below && !given { LayerRow::active(s) } else { None };
    let (color, drawn) = match p.get("color") {
        None | Some(Value::Null) => proxy_color(s, opacity.is_some(), below, layer_row.is_some()).map_err(|e| bad(C, e))?,
        Some(v) => (Some((color_value(v).ok_or_else(|| bad(C, "invalid `color`"))?, None)), Drawn::default()),
    };
    let (color, link) = color.map_or((None, None), |(c, link)| (Some(c), link));
    if need_color && color.is_none() {
        return Err(bad(C, no_color()));
    }
    let rich_black = s.prefs.black_on_screen == "rich";
    // One renderer reads every sample of the measurement.
    let mut renderer = vectorcraft_render::Renderer::new();
    // Art drawn over the selection where the background is read covers the color, which the
    // background read behind it does not stand for.
    if below && covered(s, &mut renderer, rich_black, layer_row).map_err(|e| bad(C, e))? {
        return Err(bad(C, "art above the selection is drawn over it where the background is read: give `against`"));
    }
    let cms = vectorcraft_color::cms::active();
    // A CMYK document composites transparency as ink planes, as the renderer draws it.
    let inks = s.active().is_some_and(|st| st.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk);
    let to_8bit = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    // Whether the background read is one color across its pixels.
    let mut uniform = true;
    // Keep sampled art separate from the paper so blend modes mix only with the art.
    let mut art = None;
    let mut canvas_against = None;
    let paper_planes = if inks { ink_planes([0.0; 4], 1.0) } else { [PAPER; 3] };
    // CMYK retains each pixel's inks through composition and converts before averaging.
    let (against, backgrounds, written) = match p.get("against").filter(|_| !below) {
        None => {
            let sample = color_below(s, &mut renderer, rich_black, layer_row, None, &[], None).map_err(|e| bad(C, e))?;
            uniform &= sample.uniform;
            if inks && sample.alpha >= 1.0 {
                canvas_against = Some(sample.display);
            }
            let backgrounds = if inks {
                sample.pixels.iter().map(|(planes, alpha)| (over_planes(*planes, *alpha, paper_planes), 1.0)).collect::<Vec<_>>()
            } else {
                vec![([wcag::over(sample.display, sample.alpha, PAPER); 3], 1.0)]
            };
            let display = average_display(backgrounds.iter().map(|(planes, _)| planes_display(rich_black, inks, *planes)));
            let working = to_8bit(cms.srgb_to_rgb(display));
            let against = cms.rgb_to_srgb(working.map(|v| f32::from(v) / 255.0));
            art = Some(if inks {
                sample.pixels
            } else if sample.alpha < 1.0 {
                vec![([sample.display; 3], sample.alpha)]
            } else {
                vec![([against; 3], 1.0)]
            });
            (if inks { display } else { against }, if inks { backgrounds } else { vec![([against; 3], 1.0)] }, working)
        }
        Some(v) => {
            let key = "against";
            let color = color_value(v).ok_or_else(|| bad(C, format!("`{key}` must be a color or {}", "\"below\"")))?;
            // In a CMYK document the canvas shows an RGB or Lab color separated into inks.
            let under = planes_of(&cms, rich_black, inks, &color);
            let shown = planes_display(rich_black, inks, under);
            (shown, vec![(under, 1.0)], to_8bit(cms.srgb_to_rgb(shown)))
        }
    };
    // Innermost first: the row (inside the object), the object, then its groups and layer. A given
    // opacity takes the place of the object's and of its groups' and layer's.
    let row = drawn.row.map(|(blend, o)| Step {
        blend,
        opacity: if opacity.is_some() { 1.0 } else { o },
        isolate: false,
        hide: Some(Part::Rows),
        within: Part::Rows,
    });
    let object = Step {
        blend: drawn.blend,
        opacity: opacity.unwrap_or(drawn.opacity),
        isolate: drawn.isolate,
        hide: layer_row.map(|row| Part::Doc(row.layer)),
        within: Part::Object,
    };
    let groups = drawn.around.iter().map(|l| Step {
        blend: l.blend,
        opacity: if opacity.is_some() { 1.0 } else { l.opacity },
        isolate: l.isolate,
        hide: Some(l.part.clone()),
        within: l.part.clone(),
    });
    let steps = row.into_iter().chain([object]).chain(groups).collect::<Vec<_>>();
    // With the background sampled and no opacity given, each level blends with and draws over the
    // art below it inside the levels around it, as the canvas composites groups; otherwise the
    // background stands for that art. Inside an object, group or layer that isolates its blending,
    // the art below is only what that level holds (nothing, for a given background).
    let sampled = below && opacity.is_none();
    // A level that does not isolate draws what is inside it over the art below it,
    // then takes that art back out by the alpha of what it holds drawn alone, and blends the rest:
    // `alone` is the alpha of what the next level out holds drawn alone. Each level's opacity
    // applies to what it holds, and the art beside it in the level around it adds to the alpha once.
    // The alphas, the art below each level and `alone` do not depend on the color, so each level
    // is read once here and [`Backdrop::front`] draws any color through the levels.
    let mut cells = backgrounds.iter().map(|(under, _)| ContrastCell { count: 1, under: *under, passes: vec![] }).collect::<Vec<_>>();
    let mut alphas = vec![(1.0f32, 1.0f32); cells.len()];
    // Whether a level so far read art that is not one color.
    let mut mixed = false;
    // Container opacity removes the selected contribution before any inner blend is checked.
    // A zero-opacity row can leave lower paint, so it still needs the scoped read below.
    let mut invisible = inks && steps.iter().any(|step| step.within != Part::Rows && step.opacity <= 0.0);
    for (k, step) in steps.iter().enumerate() {
        if step.blend == BlendMode::Normal && step.opacity >= 1.0 && alphas.iter().all(|(alpha, alone)| *alpha >= 1.0 && *alone >= 1.0) {
            continue;
        }
        let above = &steps[k + 1..];
        let scope = above.iter().find(|a| a.isolate);
        let full = above.iter().filter(|a| a.blend != BlendMode::Normal || a.opacity < 1.0).map(|a| &a.within).collect::<Vec<_>>();
        let mut read =
            |scope: Option<&Part>| color_below(s, &mut renderer, rich_black, layer_row, step.hide.as_ref(), &full, scope).map_err(|e| bad(C, e));
        if inks && step.opacity <= 0.0 && (step.within != Part::Rows || !sampled || read(Some(&Part::Object))?.alpha == 0.0) {
            invisible = true;
        }
        let expand = |sample: Sample| {
            let pixels = if inks { sample.pixels } else { vec![([sample.display; 3], sample.alpha)] };
            (pixels, sample.uniform)
        };
        let (backdrops, one) = match scope {
            Some(_) if !sampled => (vec![([[0.0; 3]; 3], 0.0); cells.len()], true),
            None if !sampled => (backgrounds.clone(), uniform),
            // Sampled art retains its alpha; the canvas puts the paper under it afterwards.
            None if step.hide.is_none() && full.is_empty() => (art.clone().unwrap_or_else(|| backgrounds.clone()), uniform),
            _ => {
                let sample = read(scope.map(|a| &a.within))?;
                expand(sample)
            }
        };
        // The alpha of the art below the level inside the next level, so that extracting that
        // level's source preserves its own lower artwork (none for a given background).
        let (inner, inner_one) = match above.first() {
            Some(around) if sampled && !around.isolate => {
                let sample = read(Some(&around.within))?;
                let (pixels, uniform) = expand(sample);
                (pixels.into_iter().map(|(_, alpha)| alpha).collect::<Vec<_>>(), uniform)
            }
            _ => (vec![0.0; cells.len()], true),
        };
        // A blend mode mixes the color with the art below it pixel by pixel, which one color read for
        // art of several colors does not stand for, also when that art reaches it through the levels
        // inside it.
        mixed |= !one || !inner_one;
        if mixed && !invisible && step.blend != BlendMode::Normal && step.opacity > 0.0 {
            return Err(bad(C, "the art behind the selection is not one color where it is read, and the color blends with it: give `against`"));
        }
        for (((cell, (alpha, alone)), backdrop), inner) in cells.iter_mut().zip(&mut alphas).zip(backdrops).zip(inner) {
            let pass = Pass { blend: step.blend, opacity: step.opacity, backdrop, isolate: step.isolate, inner };
            (_, *alpha, *alone) = pass.draw(([[0.0; 3]; 3], *alpha, *alone));
            cell.passes.push(pass);
        }
    }
    let stain = if given { None } else { stain_of(s, !need_color) };
    let paper = sampled.then_some(paper_planes);
    // A given color is drawn without adjustments (`Drawn::default`).
    let adjust = drawn.adjust;
    let spots = match s.active() {
        Some(st) if !adjust.is_empty() => effects::addons::duotone::swatch_kinds(&st.doc),
        _ => HashMap::new(),
    };
    let eight = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
    let rounded_against = if inks {
        canvas_against.unwrap_or_else(|| {
            average_display(cells.iter().map(|cell| planes_display(rich_black, inks, cell.under.map(|p| p.map(eight))).map(eight)))
        })
    } else {
        against.map(eight)
    };
    let check_black_coverage =
        inks && rich_black && !invisible && cells.len() > 1 && steps.iter().any(|s| s.blend != BlendMode::Normal && s.opacity > 0.0);
    let cells = coalesce_cells(cells);
    let backdrop =
        Backdrop { against, rounded_against, cells, written, paper, stain, adjust, link, spots, rich_black, inks, invisible, check_black_coverage };
    // Use the candidate qualification here too: otherwise a suggested correction can be rejected
    // when it is applied. Both precision replays can reveal previously dormant black coverage.
    if need_color && check_black_coverage && color.is_some_and(|c| backdrop.rated(backdrop.shown_measured(&cms, &c)) == 0.0) {
        return Err(bad(C, "the art behind the selection is not one color where it is read, and the color blends with it: give `against`"));
    }
    Ok((color, backdrop))
}

/// An active appearance row whose layer draws the proxy color.
#[derive(Clone, Copy)]
struct LayerRow {
    layer: NodeId,
    index: usize,
}

impl LayerRow {
    fn active(s: &Session) -> Option<Self> {
        let st = s.active()?;
        let layer = st.selection.target?;
        let node = st.doc.node(layer)?;
        if !node.is_layer() {
            return None;
        }
        let (source, index) = s.proxy_source_id(!s.fill_active)?;
        if source != layer {
            return None;
        }
        Some(Self { layer, index: node.appearance.item_of_kind(index, s.fill_active)? })
    }
}

/// An object around the proxy's object: one in the document, or a group of the picked object's
/// dynamic symbol instance's art, by its path in the art (the art's root for an empty path). For
/// [`color_below`], also the objects the proxy's color comes from, or their rows from the one the
/// proxy shows up.
#[derive(Clone, PartialEq)]
enum Part {
    Doc(NodeId),
    Art(Vec<u32>),
    Object,
    Rows,
}

/// An object around the proxy's object that draws it: its opacity, blend mode, whether it isolates
/// the blending inside it, and which object it is.
#[derive(Clone, PartialEq)]
struct Level {
    opacity: f32,
    blend: BlendMode,
    isolate: bool,
    part: Part,
    /// Whether it has an opacity mask that is not disabled.
    masked: bool,
    /// Its live color adjustments, which recolor everything it holds.
    adjust: Option<effects::ColorMap>,
}

impl Level {
    /// Object `n` around the proxy's object, as `part`.
    fn of(n: &Node, part: Part) -> Level {
        let adjust = effects::color_map(&n.appearance.effects);
        Level { opacity: n.opacity, blend: n.blend, isolate: n.isolate, part, masked: masked(n), adjust }
    }
}

/// Whether object `n` has an opacity mask that is not disabled.
fn masked(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
}

/// How the proxy's color is drawn: the object's opacity, its fill or stroke row's blend mode and
/// opacity (none for type's character paint or a colorize color), each times that of a stop or
/// point when it holds the paint, the object's blend mode and whether it isolates its blending, and
/// the groups and layer around the object, innermost first.
#[derive(Clone, PartialEq)]
struct Drawn {
    opacity: f32,
    row: Option<(BlendMode, f32)>,
    blend: BlendMode,
    isolate: bool,
    around: Vec<Level>,
    /// The object's shown fill and stroke rows with paint below the row, which the row draws over.
    lower: Vec<vectorcraft_doc::AppearanceItem>,
    /// The live color adjustments that recolor the color, one per level that has them: its row's,
    /// the object's, then those of the groups and layer around it, innermost first.
    adjust: Vec<effects::ColorMap>,
}

impl Default for Drawn {
    fn default() -> Self {
        Self { opacity: 1.0, row: None, blend: BlendMode::Normal, isolate: false, around: vec![], lower: vec![], adjust: vec![] }
    }
}

/// One level [`contrast`] draws the color through: the row, the object, or a [`Level`]. `hide` is
/// what [`color_below`] hides to read the art below it (`None`: the selection), and `within` the
/// object whose art is read inside it.
struct Step {
    blend: BlendMode,
    opacity: f32,
    isolate: bool,
    hide: Option<Part>,
    within: Part,
}

/// `x` (a color and its alpha, [`Planes`]) drawn at `opacity` with blend mode `mode` over
/// `backdrop` (likewise), as the PDF compositing formulas give it, each plane on its own: the mode
/// applies where the backdrop is drawn, and over nothing the color stays as it is.
fn composite(mode: BlendMode, x: (Planes, f32), opacity: f32, backdrop: (Planes, f32)) -> (Planes, f32) {
    let (b, ab) = backdrop;
    let a = x.1 * if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
    let out = a + ab * (1.0 - a);
    if out <= 0.0 {
        return (b, 0.0);
    }
    let planes = std::array::from_fn(|p| {
        let mixed = vectorcraft_color::blend::blend_rgb(mode, b[p], x.0[p]);
        std::array::from_fn(|i| (a * ((1.0 - ab) * x.0[p][i] + ab * mixed[i]) + ab * (1.0 - a) * b[p][i]) / out)
    });
    (planes, out)
}

/// Whether `a` and `b` draw a color alike: the same blend modes, isolation and live color
/// adjustments, and unless `given_opacity` (which takes the place of their opacities) the same
/// opacities. With `below`, the levels that change what they draw must be the same objects too, since the art below each one is
/// read with that object hidden, and the object's opacity must be the same apart from its row's,
/// since the row draws over the object's rows below it and the object over the art behind it, and a
/// row that blends or is translucent must lie over the same shown rows, and over a lower row that
/// blends, with the same isolation.
fn draws_alike(a: &Drawn, b: &Drawn, given_opacity: bool, below: bool) -> bool {
    let counts = |l: &&Level| l.blend != BlendMode::Normal || l.isolate || (!given_opacity && l.opacity < 1.0);
    let level = |x: &Level, y: &Level| {
        x.blend == y.blend
            && x.isolate == y.isolate
            && (given_opacity || (x.opacity - y.opacity).abs() < 1e-6)
            && (!below || given_opacity || x.part == y.part)
    };
    let (la, lb) = (a.around.iter().filter(counts).collect::<Vec<_>>(), b.around.iter().filter(counts).collect::<Vec<_>>());
    // A row in Normal mode draws as type's character paint does, and an object's isolation only
    // changes a row's blending.
    let row = |d: &Drawn| d.row.map(|r| r.0).filter(|m| *m != BlendMode::Normal);
    let total = |d: &Drawn| d.opacity * d.row.map_or(1.0, |r| r.1);
    // A row that blends or lets art through draws over the rows below it, read at one point.
    let over_rows = |d: &Drawn| d.row.is_some_and(|(m, o)| m != BlendMode::Normal || o < 1.0);
    // A lower row that blends reads the art behind the object unless the object isolates its
    // blending, so a row drawn over it reads a backdrop that depends on the isolation. A blending
    // row at no opacity does not show, nor does a fill row without effects under an opaque solid
    // Normal fill row without effects, which covers the same shape (a stroke reaches outside it).
    let plain_fill = |i: &vectorcraft_doc::AppearanceItem| i.is_fill() && i.effects().is_empty();
    let covers = |i: &vectorcraft_doc::AppearanceItem| {
        plain_fill(i) && i.blend() == BlendMode::Normal && i.opacity() >= 1.0 && matches!(i.paint(), Paint::Solid { .. })
    };
    let over_blended = |d: &Drawn| {
        over_rows(d)
            && d.lower
                .iter()
                .enumerate()
                .any(|(k, i)| i.blend() != BlendMode::Normal && i.opacity() > 0.0 && !(plain_fill(i) && d.lower[k + 1..].iter().any(covers)))
    };
    row(a) == row(b)
        && a.adjust == b.adjust
        && (given_opacity || !below || !(over_rows(a) || over_rows(b)) || a.lower == b.lower)
        && a.blend == b.blend
        && (row(a).is_none() || a.isolate == b.isolate)
        && (given_opacity || !below || !(over_blended(a) || over_blended(b)) || a.isolate == b.isolate)
        && (given_opacity || (total(a) - total(b)).abs() < 1e-6)
        && (given_opacity || (row(a).is_none() && !below) || (a.opacity - b.opacity).abs() < 1e-6)
        && la.len() == lb.len()
        && la.iter().zip(&lb).all(|(x, y)| level(x, y))
}

/// A color with the global or spot swatch it is linked to and its tint.
type LinkedColor = (Color, Option<(String, f32)>);

/// The active proxy's color (its selected gradient stop or freeform point, else the first, or a
/// gradient mesh's first picked point, each at its own opacity) and how
/// it is drawn ([`Drawn`]). With `given_opacity`, the opacities of the selected objects are not
/// compared, since the given opacity takes their place; with `below` (the background is sampled),
/// objects in different translucent or blending groups or layers differ, since the art below each
/// such level is read with it hidden. The color comes with the global or spot swatch it is linked
/// to and its tint. It is None when the proxy has none (None, a pattern), and the drawing is then
/// the one a solid color in its place would have.
fn proxy_color(s: &Session, given_opacity: bool, below: bool, targets_layer_row: bool) -> std::result::Result<(Option<LinkedColor>, Drawn), String> {
    let stroke = !s.fill_active;
    // The targeted row supplies its own paint independently of the selected children.
    let (fill_mixed, stroke_mixed) = if targets_layer_row { (false, false) } else { s.proxy_mixed() };
    if if stroke { stroke_mixed } else { fill_mixed } {
        return Err("the selected objects' colors differ: give `color`".into());
    }
    let (fill, stroke_paint) = s.proxy_paints();
    let paint = if stroke { &stroke_paint } else { &fill };
    let freeform = fitted_freeform(paint, || s.proxy_freeform(stroke));
    let proxy = linked_paint_color(s, paint, freeform);
    // The Fill proxy shows a gradient mesh's picked points, each drawn at its own opacity.
    let points = if stroke { vec![] } else { s.fill_mesh_points() };
    let source = || {
        s.proxy_source(stroke)
            .map(|(n, item)| {
                let d = drawn_settings(s, &n, item, stroke)?;
                Ok::<_, String>(match picked_opacities(&n, &points).first() {
                    Some(o) => at(&d, *o),
                    None => d,
                })
            })
            .transpose()
    };
    let drawing;
    let mut measured = None;
    // Selected objects that share a color but draw it differently have no one answer. While the
    // active tool paints with the proxy's color, the selection does not draw it.
    if let Some(st) = s.active().filter(|st| st.selection.symbol_part.is_none() && !s.tool_paints(stroke)) {
        let active = active_paint_row(s, stroke);
        // Without an active row, every painted object inside a subject group or layer counts. Hidden
        // objects and those inside hidden groups draw nothing. The first shown object gives the
        // opacity and blend modes the answer uses.
        let shown = |id: NodeId| st.doc.ancestry(id).unwrap_or_default().iter().all(|a| st.doc.node(*a).is_some_and(|x| x.visible));
        // How each source draws its color, with the opacity of its stop or point, and the first of them without it: the
        // answer applies the opacity of the color it measures.
        let mut drawn = vec![];
        let mut first = None;
        let mut adjusted = vec![];
        let spots = effects::addons::duotone::swatch_kinds(&st.doc);
        // Characters selected with the Type tool are measured alone, each run in its own paint and swatch link.
        let ranges = if targets_layer_row { vec![] } else { super::gradient::character_ranges(s) };
        let characters = !ranges.is_empty();
        let subjects = if characters { ranges.iter().map(|(id, ..)| *id).collect() } else { st.selection.subjects().to_vec() };
        for n in subjects.iter().filter_map(|id| st.doc.node(*id)).filter(|n| shown(n.id)) {
            let sources = if characters { vec![(n, None)] } else { shown_sources(st, n, active, stroke) };
            for (n, item) in sources.into_iter().filter(|(c, _)| shown(c.id)) {
                let d = drawn_settings(s, n, item, stroke)?;
                // Picked mesh points and type's runs have their own colors instead of an appearance row's paint. Runs of
                // one color can differ in their swatch links, which the live adjustments read.
                let colors: Vec<_> = if points.iter().any(|(id, _)| *id == n.id) {
                    vec![proxy.clone()]
                } else if let Some((_, start, end)) = ranges.iter().find(|(id, ..)| *id == n.id)
                    && let NodeKind::Text(text) = &n.kind
                {
                    super::paint::character_styles(&text.runs, *start, *end)
                        .map(|(_, style)| {
                            let paint = if stroke { &style.stroke } else { &style.fill };
                            let freeform = fitted_freeform(paint, || super::freeform::character_freeform(text, style, stroke));
                            linked_paint_color(s, paint, freeform)
                        })
                        .collect()
                } else {
                    shown_paint_colors(s, n, item, stroke)
                };
                if measured.is_none() {
                    measured = colors.iter().flatten().next().cloned();
                }
                let picked = picked_opacities(n, &points);
                if first.is_none() {
                    first = Some(picked.first().map_or_else(|| d.clone(), |o| at(&d, *o)));
                }
                let opacities: Vec<f32> = if picked.is_empty() { colors.iter().flatten().map(|(_, opacity)| *opacity).collect() } else { picked };
                adjusted.extend(colors.into_iter().map(|source| {
                    source.map(|((mut c, link), _)| {
                        let (mut name, mut tint) = link.map_or((None, 1.0), |(n, t)| (Some(n), t));
                        for map in &d.adjust {
                            map.apply_link(&mut c, &mut name, &mut tint, &|n| spots.get(n).copied());
                        }
                        c
                    })
                }));
                if opacities.is_empty() {
                    drawn.push(d);
                } else {
                    drawn.extend(opacities.into_iter().map(|o| at(&d, o)));
                }
            }
        }
        drawing = match first {
            Some(first) => first,
            // With nothing selected the proxy shows the paint of new art, which draws it.
            None if st.selection.objects.is_empty() => new_art_drawn(s, stroke)?,
            None => source()?.unwrap_or_default(),
        };
        if adjusted.windows(2).any(|pair| pair[0] != pair[1]) {
            return Err("the selected objects' colors differ: give `color`".into());
        }
        let alike = |given_opacity| drawn.first().is_none_or(|first| drawn.iter().all(|d| draws_alike(d, first, given_opacity, below)));
        if !alike(given_opacity) {
            // With `opacity` given, the opacities are not compared and the background stands for the
            // art below.
            if !given_opacity && alike(true) {
                return Err("the selected objects' colors differ: give `opacity` or `color`".into());
            }
            return Err("the selected objects' colors differ: give `color`".into());
        }
    } else {
        drawing = source()?.unwrap_or_default();
    }
    let found = measured.or(proxy);
    Ok(match found {
        Some((color, opacity)) => (Some(color), at(&drawing, opacity)),
        None => (None, drawing),
    })
}

/// Fit points only when the paint to measure is freeform. A solid proxy can still have a
/// freeform source, for example when it reports the color of one selected gradient mesh point.
fn fitted_freeform(paint: &Paint, fit: impl FnOnce() -> Option<(vectorcraft_color::Freeform, f64)>) -> Option<vectorcraft_color::Freeform> {
    match paint {
        Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Freeform => fit().map(|(f, _)| f),
        _ => None,
    }
}

/// Colors of the active row, or the paints compared without an active row.
fn shown_paint_colors(s: &Session, node: &Node, item: Option<usize>, stroke: bool) -> Vec<Option<(LinkedColor, f32)>> {
    if item.is_none()
        && let NodeKind::Text(text) = &node.kind
        && (stroke || node.extras().colorize.is_none())
    {
        let mut styles = text.proxy_styles().peekable();
        if styles.peek().is_some() {
            return styles
                .map(|style| {
                    let paint = if stroke { &style.stroke } else { &style.fill };
                    let freeform = fitted_freeform(paint, || super::freeform::character_freeform(text, style, stroke));
                    linked_paint_color(s, paint, freeform)
                })
                .collect();
        }
    }
    let paint = super::paint::proxy_paint(node, stroke, item);
    let freeform = fitted_freeform(&paint, || node.proxy_freeform(stroke, item));
    vec![linked_paint_color(s, &paint, freeform)]
}

/// The proxy's color, swatch link and opacity in `paint`, at its selected stop or freeform point.
fn linked_paint_color(s: &Session, paint: &Paint, freeform: Option<vectorcraft_color::Freeform>) -> Option<(LinkedColor, f32)> {
    let linked = |swatch: &Option<String>, tint: f32| swatch.clone().map(|n| (n, tint));
    match paint {
        Paint::Solid { color, swatch, tint } => Some(((*color, linked(swatch, *tint)), 1.0)),
        Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Freeform => {
            let f = freeform.map_or_else(|| g.freeform_on(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0)), std::borrow::Cow::Owned);
            let i = s.selected_freeform_point().filter(|i| *i < f.points.len()).unwrap_or(0);
            f.points.get(i).map(|pt| ((pt.color, None), pt.opacity))
        }
        Paint::Gradient(g) => {
            let i = s.shown_stop().unwrap_or(0).min(g.gradient.stops.len().saturating_sub(1));
            g.gradient.stops.get(i).map(|st| ((st.color, linked(&st.swatch, st.tint)), st.opacity))
        }
        Paint::None | Paint::Pattern { .. } => None,
    }
}

/// The message for an active fill or stroke with no color to measure.
fn no_color() -> String {
    "the active fill or stroke has no color: give `color`".to_string()
}

/// `drawing` with a stop's or point's `opacity`, which applies where its paint is drawn: in its
/// row, else in the object.
fn at(drawing: &Drawn, opacity: f32) -> Drawn {
    match drawing.row {
        Some((m, o)) => Drawn { row: Some((m, o * opacity)), ..drawing.clone() },
        None => Drawn { opacity: drawing.opacity * opacity, ..drawing.clone() },
    }
}

/// The opacities of the picked points of gradient mesh `n` ([`Session::fill_mesh_points`]), whose
/// colors the Fill proxy shows for it: empty for another object or with no points picked.
fn picked_opacities(n: &Node, points: &[(NodeId, Vec<usize>)]) -> Vec<f32> {
    match (&n.kind, points.iter().find(|(id, _)| *id == n.id)) {
        (NodeKind::Mesh(m), Some((_, v))) => v.iter().filter_map(|i| m.points.get(*i)).map(|q| q.opacity).collect(),
        _ => vec![],
    }
}

/// The objects whose fill or stroke the proxy shows for selected object `n`, with the appearance
/// item each shows. With an `active` row (the first object's stack and the row's index in it), the
/// object that draws `n` shows its equal row, else its topmost one of the kind. Without an active row,
/// or when that object has no row of the kind, every painted object inside `n` counts, or the compound
/// a selected member is in ([`Session::proxy_source`] shows the first).
fn shown_sources<'a>(st: &'a crate::DocState, n: &'a Node, active: Option<(&Appearance, usize)>, stroke: bool) -> Vec<(&'a Node, Option<usize>)> {
    if let Some((first, index)) = active
        && let Some(source) = super::paint::active_paint_source(super::appearance::selected_appearance_owner(st, n), first, index, stroke)
    {
        return vec![source];
    }
    let mut nodes = vec![];
    super::paint::painted(super::appearance_owner(&st.doc, n), true, stroke, &mut nodes);
    nodes.into_iter().map(|c| (c, None)).collect()
}

/// The active Appearance row when it is a stroke (`stroke`) or a fill: the stack the panel lists and the row's index in it.
fn active_paint_row(s: &Session, stroke: bool) -> Option<(&Appearance, usize)> {
    let first = s.first_appearance_subject()?;
    let index = first.appearance.item_of_kind(s.appearance_item(), !stroke)?;
    Some((&first.appearance, index))
}

/// How object `n` draws its fill or stroke (`item`, else the proxy's row), as [`Drawn`] gives it. An
/// error for a hidden row.
fn drawn_settings(s: &Session, n: &Node, item: Option<usize>, stroke: bool) -> std::result::Result<Drawn, String> {
    // The groups and layer the object is in draw it too (`enclosing` lists the outermost first).
    drawn_in(s, n, item, stroke, enclosing(s, n.id))
}

/// How a new path drawn now would draw the proxy's color (its fill, or with `stroke` its stroke,
/// at the Appearance panel's active row of the new art's appearance), as [`Drawn`] gives it: the
/// new art's appearance, opacity and blend mode, in the group or layer it would go into.
fn new_art_drawn(s: &Session, stroke: bool) -> std::result::Result<Drawn, String> {
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let mut n = Node::path(NodeId(0), craft_geom::PathData::default(), look.appearance.clone());
    (n.opacity, n.blend) = look.transparency();
    // New art linked to a graphic style takes its isolation too (`NewArt::apply`).
    if let Some(st) = s.active()
        && let Some(g) = look.linked_style(&st.doc).and_then(|i| st.doc.graphic_styles.get(i))
    {
        n.isolate = g.isolate;
    }
    drawn_in(s, &n, s.appearance_item(), stroke, new_art_enclosing(s))
}

/// [`drawn_settings`] for object `n` inside the objects `around` (outermost first).
fn drawn_in(s: &Session, n: &Node, item: Option<usize>, stroke: bool, mut around: Vec<Level>) -> std::result::Result<Drawn, String> {
    let item = n.appearance.item_of_kind(item, !stroke);
    // Without a targeted row, type shows its characters' paint and a colorized image its
    // colorize color, which no fill or stroke row's opacity applies to.
    let own_paint = item.is_none() && (matches!(n.kind, NodeKind::Text(_)) || (!stroke && n.extras().colorize.is_some()));
    let own = match (own_paint, stroke) {
        (true, _) => None,
        (false, true) => n.appearance.stroke_at(item).map(|l| (l.opacity, l.blend, l.visible)),
        (false, false) => n.appearance.fill_at(item).map(|l| (l.opacity, l.blend, l.visible)),
    };
    if own.is_some_and(|o| !o.2) {
        return Err("the active fill or stroke is hidden: give `color`".to_string());
    }
    around.reverse();
    // An opacity mask sets how much of the color shows at each point, which no one opacity gives.
    if masked(n) || around.iter().any(|l| l.masked) {
        return Err("the active fill or stroke is drawn through an opacity mask: give `color`".to_string());
    }
    // The rows below the row that draw, as `hide_rows` leaves them shown.
    let rows = &n.appearance.items;
    let at_row = item.or_else(|| rows.iter().rposition(|r| r.is_fill() != stroke));
    let lower = match (own, at_row) {
        (Some(_), Some(i)) => rows.iter().take(i).filter(|r| r.visible() && !r.paint().is_none()).cloned().collect(),
        _ => vec![],
    };
    // Live color adjustments recolor the paint as the renderer applies them (`effects::adjust`),
    // each level's on its own: the row's on its paint, then the object's, then each group's and
    // layer's on all it holds.
    let row_adjust = match (own, at_row) {
        (Some(_), Some(i)) => rows.get(i).and_then(|r| effects::color_map(r.effects())),
        _ => None,
    };
    let adjust =
        [row_adjust, effects::color_map(&n.appearance.effects)].into_iter().chain(around.iter().map(|l| l.adjust.clone())).flatten().collect();
    // A colorized image draws its colorize color only as strongly as each pixel is dark.
    let coverage = if own_paint && !stroke && !matches!(n.kind, NodeKind::Text(_)) { colorize_coverage(s, n)? } else { 1.0 };
    Ok(Drawn { opacity: n.opacity * coverage, row: own.map(|o| (o.1, o.0)), blend: n.blend, isolate: n.isolate, around, lower, adjust })
}

/// How strongly colorized image `n` draws its colorize color where [`color_below`] reads the art
/// behind the selection: the average over that square of the image's coverage, each pixel's
/// darkness times its alpha, as the renderer colorizes it. The color's opacity scales what it draws
/// linearly, so the average draws the average color of the square. An error for an image picked in
/// a symbol instance, whose art is not in the document.
fn colorize_coverage(s: &Session, n: &Node) -> std::result::Result<f32, String> {
    let st = s.active().ok_or("no document open")?;
    if !st.doc.node(n.id).is_some_and(|d| std::ptr::eq(d, n)) {
        return Err("the active fill is a colorized image's color, which each pixel draws as strongly as it is dark: give `color`".into());
    }
    let center = st.doc.bounds_of(&st.selection.objects, false).ok_or("nothing selected")?.center();
    // Only the image draws, fully opaque in Normal mode, with the objects around it likewise and
    // without the fills and strokes of their own, which paint the shapes of hidden members too.
    let on_way = st.doc.ancestry(n.id).unwrap_or_default();
    let mut doc = Document::clone(&st.doc);
    for id in &on_way {
        if let Some(a) = doc.node_mut(*id) {
            a.opacity = 1.0;
            a.blend = BlendMode::Normal;
            if *id != n.id {
                (0..a.appearance.items.len()).for_each(|row| hide_row(a, row));
            }
        }
    }
    let mut hidden = HashSet::new();
    let parents = std::iter::once(None).chain(on_way.iter().filter(|a| **a != n.id).map(|a| Some(*a)));
    for parent in parents {
        hidden.extend(st.doc.children(parent).into_iter().flatten().map(|c| c.id).filter(|c| !on_way.contains(c)));
    }
    let h = BELOW_SIDE / 2.0;
    let region = craft_geom::Rect::new(center.x - h, center.y - h, center.x + h, center.y + h);
    let opts = vectorcraft_render::RenderOptions { background: None, artboards: false, hidden, skip_templates: true, ..Default::default() };
    let failed = vectorcraft_render::decode_failures();
    let img = vectorcraft_render::Renderer::for_pictures().render_region_with(&doc.without_template_sublayers(), region, BELOW_SCALE, &opts);
    super::rasterfx::refuse_without_inks(failed).map_err(|e| e.to_string())?;
    let px = img.pixels.as_chunks::<4>().0;
    if px.is_empty() {
        return Ok(0.0);
    }
    let sum: f64 = px.iter().map(|p| f64::from(p[3])).sum();
    Ok((sum / (px.len() as f64 * 255.0)) as f32)
}

/// The solid paint and amount a fill stains the picked object of a dynamic symbol instance with
/// (`symbol_overrides::stained_paint` mixes the art's solid paints towards the instance's fill), when
/// such an object is picked and its proxy shows a solid color. For a pick (`pick`), a proxy of None
/// or a pattern counts too, as the pick puts a solid color in its place.
fn stain_of(s: &Session, pick: bool) -> Option<(Paint, f32)> {
    let (fill, stroke) = s.proxy_paints();
    match if s.fill_active { fill } else { stroke } {
        Paint::Solid { .. } => {}
        Paint::None | Paint::Pattern { .. } if pick => {}
        _ => return None,
    }
    let st = s.active()?;
    let sp = st.selection.symbol_part.as_ref()?;
    st.selected_symbol_part()?;
    let instance = st.doc.node(sp.instance)?;
    let (_, amount) = vectorcraft_doc::symbol_overrides::stain(instance)?;
    Some((instance.appearance.fill_paint(), amount.clamp(0.0, 1.0)))
}

/// The objects that draw the proxy's object `id` ([`Level`]), outermost first: its groups and
/// layer, and for a picked object of a dynamic symbol instance, the instance, its groups and layer,
/// and the groups of the symbol's art around the object.
fn enclosing(s: &Session, id: NodeId) -> Vec<Level> {
    let Some(st) = s.active() else { return vec![] };
    let doc = &st.doc;
    // `ancestry` lists the object itself last.
    let in_doc = |id: NodeId, own: bool| {
        let ids = doc.ancestry(id).unwrap_or_default();
        let nodes = ids.into_iter().filter(|a| own || *a != id).filter_map(|a| doc.node(a));
        nodes.map(|a| Level::of(a, Part::Doc(a.id))).collect::<Vec<_>>()
    };
    let Some(sp) = st.selection.symbol_part.as_ref() else { return in_doc(id, false) };
    let art = doc.node(sp.instance).and_then(|inst| {
        let NodeKind::SymbolInstance { symbol, .. } = &inst.kind else { return None };
        let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
        Some(vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst))
    });
    // Without the picked object, the proxy shows the selected object itself (`proxy_source`).
    let Some(art) = art.filter(|a| vectorcraft_doc::symbol_overrides::part(a, &sp.path).is_some()) else { return in_doc(id, false) };
    let mut out = in_doc(sp.instance, true);
    if let Some((_, groups)) = sp.path.split_last() {
        // The art's root and each group on the way to the object, not the object itself.
        let mut n = &art;
        out.push(Level::of(n, Part::Art(vec![])));
        for (k, &i) in groups.iter().enumerate() {
            let Some(c) = n.children().and_then(|c| c.get(usize::try_from(i).ok()?)) else { break };
            n = c;
            out.push(Level::of(n, Part::Art(groups[..=k].to_vec())));
        }
    }
    out
}

/// The objects that would draw a new path drawn now ([`Level`]), outermost first: the group or
/// layer it would go into and the groups and layer around that.
fn new_art_enclosing(s: &Session) -> Vec<Level> {
    let Some(st) = s.active() else { return vec![] };
    let Some(parent) = s.new_art_parent() else { return vec![] };
    let ids = st.doc.ancestry(parent).unwrap_or_default();
    ids.into_iter().filter_map(|a| st.doc.node(a)).map(|a| Level::of(a, Part::Doc(a.id))).collect()
}

/// The display sRGB VectorCraft draws at the center of the selection's bounds with the selected
/// objects hidden: the average of a small square rendered as the canvas renders it (over nothing,
/// with the paper left out as the canvas puts it under the art afterwards, the on-screen Appearance
/// of Black, no proof, no template layers or guides), with its alpha. With `hide`, that object (a
/// group or layer around the selection) is hidden in place of the selection, or for [`Part::Rows`],
/// the proxy's row and the rows above it; the objects of `full` draw at full opacity in Normal
/// mode; and with `scope` (a group or layer around the selection, or the proxy's objects), only the
/// art inside it is drawn. The art drawn over the selection ([`Stack`]) is left out. Also whether
/// the square's pixels are all one color, and each pixel as a color composites over it
/// (in a CMYK document, its inks).
fn color_below(
    s: &Session,
    renderer: &mut vectorcraft_render::Renderer,
    rich_black: bool,
    layer_row: Option<LayerRow>,
    hide: Option<&Part>,
    full: &[&Part],
    scope: Option<&Part>,
) -> std::result::Result<Sample, String> {
    if layer_row.is_none() {
        super::has_selection(s)?;
    }
    let st = s.active().ok_or("no document open")?;
    let ids = &st.selection.objects;
    let (center, picked) = read_point(&st.doc, &st.selection, layer_row)?;
    let picked = picked.as_ref().map(|sp| (sp, center));
    let stack = Stack::of(&st.doc, ids, picked.map(|(sp, _)| sp), !s.fill_active, layer_row);
    // The objects the proxy's color comes from, with the row each shows (`proxy_color`); for a picked
    // object, the object itself at `sp.path`, with its topmost row of the kind.
    let stroke = !s.fill_active;
    let active = active_paint_row(s, stroke);
    let shown = |id: NodeId| st.doc.ancestry(id).unwrap_or_default().iter().all(|a| st.doc.node(*a).is_some_and(|x| x.visible));
    let painted = match picked {
        Some(_) => vec![],
        None => {
            let nodes = st.selection.subjects().iter().filter_map(|id| st.doc.node(*id)).filter(|n| shown(n.id));
            let mut painted: Vec<_> =
                nodes.flat_map(|n| shown_sources(st, n, active, stroke)).filter(|(c, _)| shown(c.id)).map(|(c, item)| (c.id, item)).collect();
            // Two selected paths of one compound show the compound's one row: listed once, its rows are hidden once.
            let mut seen = HashSet::new();
            painted.retain(|p| seen.insert(*p));
            painted
        }
    };
    let own = |p: Option<&Part>| matches!(p, Some(Part::Art(_) | Part::Object | Part::Rows));
    let art_edits = picked.is_some()
        && (hide.is_none()
            || own(hide)
            || full.iter().any(|p| own(Some(p)))
            || own(scope)
            || !stack.art_above.is_empty()
            || !stack.art_clip_strokes.is_empty()
            || !stack.art_rows_above.is_empty());
    let mut copy = (art_edits
        || !full.is_empty()
        || hide == Some(&Part::Rows)
        || (hide.is_none() && layer_row.is_some())
        || !stack.clip_strokes.is_empty()
        || !stack.rows_above.is_empty())
    .then(|| Document::clone(&st.doc));
    let mut hidden = HashSet::new();
    // The art of the picked object's instance in `copy`, as a copy of its symbol that only this
    // instance draws, so other instances of the symbol keep it.
    let symbol = match (picked, copy.as_mut()) {
        (Some((sp, _)), Some(doc)) if art_edits => Some(own_symbol(doc, sp.instance).ok_or("the picked object is not found")?),
        _ => None,
    };
    let lost = || "the picked object is not found".to_string();
    match (hide, picked) {
        // Placed symbol roots are drawn regardless of visibility. Picking the root picks all
        // this instance draws, so hide the instance, as for an enclosing art root below.
        (None, Some((sp, _))) if sp.path.is_empty() => hidden.extend([sp.instance]),
        (None, Some((sp, _))) => hide_art_node(copy.as_mut(), symbol, &sp.path, &mut hidden).ok_or_else(lost)?,
        // A selected path of a compound is drawn by the compound, which is hidden whole.
        (None, None) => match layer_row {
            Some(row) => hide_row(copy.as_mut().and_then(|d| d.node_mut(row.layer)).ok_or("the targeted layer is not found")?, row.index),
            None => hidden.extend(ids.iter().map(|id| st.doc.node(*id).map_or(*id, |n| super::appearance_owner(&st.doc, n).id))),
        },
        (Some(Part::Doc(id)), _) => hidden.extend([*id]),
        // The art's root is all the instance draws.
        (Some(Part::Art(path)), Some((sp, _))) if path.is_empty() => hidden.extend([sp.instance]),
        (Some(Part::Art(path)), _) => hide_art_node(copy.as_mut(), symbol, path, &mut hidden).ok_or_else(lost)?,
        (Some(Part::Rows), Some((sp, _))) => hide_rows(art_mut(copy.as_mut(), symbol, &sp.path).ok_or_else(lost)?, None, stroke),
        (Some(Part::Rows), None) => {
            for (id, item) in &painted {
                if let Some(n) = copy.as_mut().and_then(|d| d.node_mut(*id)) {
                    hide_rows(n, *item, stroke);
                }
            }
        }
        (Some(Part::Object), _) => return Err(lost()),
    }
    // The art drawn over the selection is not behind it.
    hidden.extend(stack.above.iter().copied());
    for path in &stack.art_above {
        hide_art_node(copy.as_mut(), symbol, path, &mut hidden).ok_or_else(lost)?;
    }
    for id in &stack.clip_strokes {
        if let Some(n) = copy.as_mut().and_then(|d| d.node_mut(*id)) {
            hide_kind(n, true);
        }
    }
    for path in &stack.art_clip_strokes {
        hide_art_kind(copy.as_mut().ok_or_else(lost)?, symbol, path, true).ok_or_else(lost)?;
    }
    for &(id, row) in &stack.rows_above {
        if let Some(n) = copy.as_mut().and_then(|d| d.node_mut(id)) {
            hide_row(n, row);
        }
    }
    for (path, row) in &stack.art_rows_above {
        hide_row(art_mut(copy.as_mut(), symbol, path).ok_or_else(lost)?, *row);
    }
    // The levels around the one read draw what is inside them as it is. Instance overrides
    // have already been applied to the private art, so these edits cannot be overridden.
    let plain = |n: &mut Node| {
        n.opacity = 1.0;
        n.blend = BlendMode::Normal;
    };
    let plain_art = |copy: &mut Option<Document>, path: &[u32]| -> std::result::Result<(), String> {
        plain(art_mut(copy.as_mut(), symbol, path).ok_or_else(lost)?);
        Ok(())
    };
    for p in full {
        let ids = match (p, picked) {
            (Part::Doc(id), _) => vec![*id],
            (Part::Art(path), _) => {
                plain_art(&mut copy, path)?;
                continue;
            }
            (Part::Object, Some((sp, _))) => {
                plain_art(&mut copy, &sp.path)?;
                continue;
            }
            (Part::Object, None) => painted.iter().map(|p| p.0).collect(),
            (Part::Rows, _) => continue,
        };
        for id in ids {
            if let Some(n) = copy.as_mut().and_then(|d| d.node_mut(id)) {
                plain(n);
            }
        }
    }
    // Inside a level, only the art that level holds is drawn, over nothing.
    if let Some(scope) = scope {
        let (keep, path) = match (scope, picked) {
            (Part::Doc(id), _) => (vec![*id], &[][..]),
            (Part::Art(path), Some((sp, _))) => (vec![sp.instance], &path[..]),
            (Part::Object, Some((sp, _))) => (vec![sp.instance], &sp.path[..]),
            (Part::Object, None) => (painted.iter().map(|p| p.0).collect(), &[][..]),
            _ => return Err(lost()),
        };
        // Everything that is neither on the way to a kept object nor inside one is hidden.
        let on_way = keep.iter().flat_map(|k| st.doc.ancestry(*k).unwrap_or_default()).collect::<HashSet<_>>();
        let parents = std::iter::once(None).chain(on_way.iter().filter(|a| !keep.contains(a)).map(|a| Some(*a)));
        for parent in parents {
            hidden.extend(st.doc.children(parent).into_iter().flatten().map(|n| n.id).filter(|n| !on_way.contains(n)));
        }
        for (k, &keep) in path.iter().enumerate() {
            let group = art_mut(copy.as_mut(), symbol, &path[..k]).and_then(Node::children_mut).ok_or_else(lost)?;
            for (i, c) in group.iter_mut().enumerate() {
                if u32::try_from(i).ok() != Some(keep) {
                    Arc::make_mut(c).visible = false;
                }
            }
        }
    }
    let h = BELOW_SIDE / 2.0;
    let region = craft_geom::Rect::new(center.x - h, center.y - h, center.x + h, center.y + h);
    // Template layers and guides are aids to drawing, not artwork: left out as exports leave them,
    // also of the fills, strokes and effects of the layers around them.
    let opts =
        vectorcraft_render::RenderOptions { background: None, artboards: false, hidden, rich_black, skip_templates: true, ..Default::default() };
    exclude_hidden_effect_sources(&st.doc, &mut copy, &opts.hidden);
    let doc = copy.as_ref().unwrap_or(&st.doc).without_template_sublayers();
    let failed = vectorcraft_render::decode_failures();
    let sample = renderer.render_region_sample(&doc, region, BELOW_SCALE, &opts);
    super::rasterfx::refuse_without_inks(failed).map_err(|e| e.to_string())?;
    let (img, inks, coverage_px) = (sample.display, sample.inks, sample.black_coverage);
    let px = img.pixels.as_chunks::<4>().0;
    let ink_px = inks.as_deref().map(|i| i.as_chunks::<4>().0);
    if px.is_empty() || ink_px.is_some_and(|i| i.len() != px.len()) || coverage_px.as_ref().is_some_and(|c| c.len() != px.len()) {
        let (display, alpha) = ([0.0; 3], 0.0);
        let planes = if inks.is_some() { ink_planes([0.0; 4], 1.0) } else { [display; 3] };
        return Ok(Sample { display, pixels: vec![(planes, alpha); px.len().max(1)], alpha, uniform: true });
    }
    // Display and inks must be uniform to within one byte. Coverage remains per pixel for replay.
    let uniform = sample_channels_uniform(px) && ink_px.is_none_or(sample_channels_uniform);
    // The pixels are premultiplied: the average is their sum over their alpha's.
    let sum = |px: &[[u8; 4]]| {
        let mut sum = [0.0f64; 4];
        for p in px {
            for (s, v) in sum.iter_mut().zip(p) {
                *s += f64::from(*v);
            }
        }
        sum.map(|s| s / (px.len() as f64 * 255.0))
    };
    let colors = sum(px);
    let alpha = colors[3];
    if alpha <= 0.0 {
        let planes = if inks.is_some() { ink_planes([0.0; 4], 1.0) } else { [[0.0; 3]; 3] };
        return Ok(Sample { display: [0.0; 3], pixels: vec![(planes, 0.0); px.len()], alpha: 0.0, uniform });
    }
    let unmultiplied = |s: [f64; 4], i: usize| (s[i] / alpha).clamp(0.0, 1.0) as f32;
    let display = [0, 1, 2].map(|i| unmultiplied(colors, i));
    let pixels = px
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let alpha = f32::from(p[3]) / 255.0;
            let planes = match ink_px {
                Some(inks) => {
                    let amounts = inks[index].map(|v| if p[3] == 0 { 0.0 } else { (f32::from(v) / f32::from(p[3])).clamp(0.0, 1.0) });
                    let coverage =
                        coverage_px.as_ref().map_or(1.0, |c| if p[3] == 0 { 1.0 } else { 1.0 - f32::from(c[index].min(p[3])) / f32::from(p[3]) });
                    ink_planes(amounts, coverage)
                }
                None => [[p[0], p[1], p[2]].map(|v| if p[3] == 0 { 0.0 } else { f32::from(v) / f32::from(p[3]) }); 3],
            };
            (planes, alpha)
        })
        .collect();
    Ok(Sample { display, pixels, alpha: alpha as f32, uniform })
}

/// Whether every channel spans at most one byte across the sampled pixels.
fn sample_channels_uniform(px: &[[u8; 4]]) -> bool {
    let Some(first) = px.first() else { return true };
    let (mut lo, mut hi) = (*first, *first);
    for pixel in px {
        for i in 0..4 {
            lo[i] = lo[i].min(pixel[i]);
            hi[i] = hi[i].max(pixel[i]);
        }
    }
    lo.into_iter().zip(hi).all(|(lo, hi)| hi - lo <= 1)
}

/// The art [`color_below`] reads: its average display color and alpha, each pixel as the color
/// composites over it ([`Planes`]), and whether the pixels are one color.
struct Sample {
    display: [f32; 3],
    pixels: Vec<(Planes, f32)>,
    alpha: f32,
    uniform: bool,
}

/// The point [`color_below`] reads: the center of the selection's bounds, of the measured row's layer
/// without its template sublayers, or of a picked symbol object. The pick is shortened to its outermost compound owner.
fn read_point(
    doc: &Document,
    selection: &vectorcraft_doc::Selection,
    layer_row: Option<LayerRow>,
) -> std::result::Result<(kurbo::Point, Option<vectorcraft_doc::SymbolPart>), String> {
    let picked = selection.symbol_part.as_ref().and_then(|sp| {
        let inst = doc.node(sp.instance)?;
        let center = kurbo::Shape::bounding_box(&vectorcraft_doc::hit::symbol_part_outline(doc, inst, &sp.path)?).center();
        let art = inst_art(doc, sp.instance)?;
        vectorcraft_doc::symbol_overrides::part(art, &sp.path)?;
        // As in appearance_owner, the outermost compound draws every member. Keep the
        // member's sample point, but classify and hide the art that actually draws it.
        let mut path = sp.path.clone();
        let mut n: &Node = art;
        for (k, &at) in sp.path.iter().enumerate() {
            if super::owns_members_appearance(n) {
                path.truncate(k);
                break;
            }
            n = n.children()?.get(usize::try_from(at).ok()?)?;
        }
        Some((vectorcraft_doc::SymbolPart { instance: sp.instance, path }, center))
    });
    match picked {
        Some((sp, center)) => Ok((center, Some(sp))),
        None => {
            let bounds = match layer_row {
                // The row does not paint the layer's template sublayers. A layer that holds
                // nothing else is measured with them.
                Some(row) => doc.without_template_sublayers().bounds_of(&[row.layer], false).or_else(|| doc.bounds_of(&[row.layer], false)),
                None => doc.bounds_of(&selection.objects, false),
            };
            Ok((bounds.ok_or("nothing selected")?.center(), None))
        }
    }
}

/// The art the renderer draws before and after the selection: the objects before and after the last
/// selected appearance owner (for a picked object of a dynamic symbol instance, the instance), apart
/// from the groups and layers around the selection, and for a picked object, the objects of its instance's art
/// before and after it, by their paths in the art. A clipping group draws its clipping path's fill
/// before the art it clips and the path's stroke after it, so the clipping path of a clipping group
/// around the selection is below it, and its stroke can be above it. Container appearance rows
/// are classified individually on either side of Contents, including inside a picked instance.
struct Stack {
    below: Vec<NodeId>,
    above: Vec<NodeId>,
    art_below: Vec<Vec<u32>>,
    art_above: Vec<Vec<u32>>,
    /// Clipping paths in `below` (`art_below`) whose strokes are drawn after the selection.
    clip_strokes: Vec<NodeId>,
    art_clip_strokes: Vec<Vec<u32>>,
    rows_below: Vec<(NodeId, usize)>,
    rows_above: Vec<(NodeId, usize)>,
    art_rows_below: Vec<(Vec<u32>, usize)>,
    art_rows_above: Vec<(Vec<u32>, usize)>,
}

/// What [`Stack::walk`] lists: an object, a container appearance row, or the stroke of a clipping
/// path, drawn after the art its group clips.
#[derive(PartialEq)]
enum Drawing {
    Object,
    ClipStroke,
    Row(usize),
}

impl Stack {
    fn of(doc: &Document, selected: &[NodeId], picked: Option<&vectorcraft_doc::SymbolPart>, stroke: bool, layer_row: Option<LayerRow>) -> Self {
        let targets: HashSet<NodeId> = match (picked, layer_row) {
            (Some(sp), _) => HashSet::from([sp.instance]),
            (None, Some(row)) => HashSet::from([row.layer]),
            (None, None) => selected.iter().map(|id| doc.node(*id).map_or(*id, |n| super::appearance_owner(doc, n).id)).collect(),
        };
        let around: HashSet<NodeId> = targets.iter().flat_map(|t| doc.ancestry(*t).unwrap_or_default()).filter(|a| !targets.contains(a)).collect();
        let mut order = vec![];
        let mut seen = 0;
        Self::walk(&doc.layers, &targets, &around, stroke, layer_row, &mut seen, &mut order);
        let mut out = Stack {
            below: vec![],
            above: vec![],
            art_below: vec![],
            art_above: vec![],
            clip_strokes: vec![],
            art_clip_strokes: vec![],
            rows_below: vec![],
            rows_above: vec![],
            art_rows_below: vec![],
            art_rows_above: vec![],
        };
        for (id, before, drawing) in order {
            let after = before == seen && seen > 0;
            match (drawing, after) {
                (Drawing::Object, true) => out.above.push(id),
                (Drawing::Object, false) => out.below.push(id),
                (Drawing::ClipStroke, true) => out.clip_strokes.push(id),
                (Drawing::ClipStroke, false) => {}
                (Drawing::Row(row), true) => out.rows_above.push((id, row)),
                (Drawing::Row(row), false) => out.rows_below.push((id, row)),
            }
        }
        if let Some(sp) = picked
            && let Some(art) = inst_art(doc, sp.instance)
            && let Some(inst) = doc.node(sp.instance)
        {
            let effective = vectorcraft_doc::symbol_overrides::dynamic_art(art, inst);
            let mut n: &Node = &effective;
            for (k, &at) in sp.path.iter().enumerate() {
                let Some(children) = n.children() else { break };
                for row in 0..n.appearance.items.len() {
                    let target = if row < n.appearance.contents_at() { &mut out.art_rows_below } else { &mut out.art_rows_above };
                    target.push((sp.path[..k].to_vec(), row));
                }
                let clip_at = n.clipping_path_index().and_then(|index| u32::try_from(index).ok());
                if let Some(clip_at) = clip_at.filter(|&clip_at| clip_at != at) {
                    let mut path = sp.path[..k].to_vec();
                    path.push(clip_at);
                    out.art_clip_strokes.push(path);
                }
                let picked_clip = clip_at == Some(at);
                let clip_stroke = stroke && picked_clip && n.clipping_path().is_some_and(|c| c.strokes_as_clip());
                for j in 0..children.len() {
                    let Ok(j32) = u32::try_from(j) else { break };
                    if j32 == at {
                        continue;
                    }
                    let mut path = sp.path[..k].to_vec();
                    path.push(j32);
                    let below = if picked_clip { clip_stroke } else { clip_at == Some(j32) || j32 < at };
                    if below {
                        out.art_below.push(path);
                    } else {
                        out.art_above.push(path);
                    }
                }
                let Some(c) = usize::try_from(at).ok().and_then(|i| children.get(i)) else { break };
                n = c;
            }
        }
        out
    }

    /// Lists the objects of `nodes` back to front, each with how many of `targets` are drawn before
    /// it (`seen` counts them), going into the groups and layers `around` them, and after the art a
    /// clipping group around them clips, its clipping path's stroke. Container rows are listed
    /// before or after the members according to Contents. `stroke` classifies clipped art before
    /// a measured clipping stroke, and after a measured clipping fill.
    fn walk(
        nodes: &[Arc<Node>],
        targets: &HashSet<NodeId>,
        around: &HashSet<NodeId>,
        stroke: bool,
        layer_row: Option<LayerRow>,
        seen: &mut usize,
        out: &mut Vec<(NodeId, usize, Drawing)>,
    ) {
        for n in nodes {
            if targets.contains(&n.id) {
                if let Some(row) = layer_row.filter(|row| row.layer == n.id) {
                    for i in (0..n.appearance.items.len()).filter(|i| *i != row.index) {
                        out.push((n.id, *seen + usize::from(i > row.index), Drawing::Row(i)));
                    }
                    if let Some(children) = n.children() {
                        let path = n.clipping_path();
                        if let Some(path) = path {
                            // A clipping path paints its fill before all layer rows and its stroke after them.
                            out.push((path.id, *seen, Drawing::Object));
                            if path.strokes_as_clip() {
                                out.push((path.id, *seen + 1, Drawing::ClipStroke));
                            }
                        }
                        // Contents is rendered before the row at its insertion index.
                        let before = *seen + usize::from(n.appearance.contents_at() > row.index);
                        let contents = children.iter().filter(|c| path.is_none_or(|p| p.id != c.id));
                        out.extend(contents.map(|child| (child.id, before, Drawing::Object)));
                    }
                }
                *seen += 1;
            } else if around.contains(&n.id) {
                if let Some(children) = n.children() {
                    for row in 0..n.appearance.contents_at() {
                        out.push((n.id, *seen, Drawing::Row(row)));
                    }
                    if let Some(mask) = n.clipping_path()
                        && let Some(index) = n.clipping_path_index()
                    {
                        let clip = std::slice::from_ref(mask);
                        let (before, after) = (children.get(..index).unwrap_or_default(), children.get(index + 1..).unwrap_or_default());
                        // A measured clipping stroke draws after the clipped art; a fill draws before it.
                        let measured_stroke = stroke && (targets.contains(&mask.id) || around.contains(&mask.id)) && mask.strokes_as_clip();
                        if !measured_stroke {
                            Self::walk(clip, targets, around, stroke, layer_row, seen, out);
                        }
                        Self::walk(before, targets, around, stroke, layer_row, seen, out);
                        Self::walk(after, targets, around, stroke, layer_row, seen, out);
                        if measured_stroke {
                            Self::walk(clip, targets, around, stroke, layer_row, seen, out);
                        }
                    } else {
                        Self::walk(children, targets, around, stroke, layer_row, seen, out);
                    }
                    for row in n.appearance.contents_at()..n.appearance.items.len() {
                        out.push((n.id, *seen, Drawing::Row(row)));
                    }
                    if let Some(path) = n.clipping_path().filter(|c| !targets.contains(&c.id)) {
                        out.push((path.id, *seen, Drawing::ClipStroke));
                    }
                }
            } else {
                out.push((n.id, *seen, Drawing::Object));
            }
        }
    }
}

/// Hides the clipping path's fills or, with `stroke`, its strokes, including character paint
/// and the paint of pieces inside a grouped clipping path.
fn hide_kind(n: &mut Node, stroke: bool) {
    let pieces = n.extras().clip_pieces;
    hide_clip_paint(n, stroke, pieces);
}

/// [`hide_kind`] for `n`, and with `pieces` for every object inside it through plain groups.
fn hide_clip_paint(n: &mut Node, stroke: bool, pieces: bool) {
    if pieces && let NodeKind::Group { children, clip: false } = &mut n.kind {
        for c in children {
            hide_clip_paint(Arc::make_mut(c), stroke, true);
        }
    }
    for r in &mut n.appearance.items {
        match r {
            vectorcraft_doc::AppearanceItem::Fill(f) if !stroke => f.visible = false,
            vectorcraft_doc::AppearanceItem::Stroke(s) if stroke => s.visible = false,
            _ => {}
        }
    }
    if let NodeKind::Text(t) = &mut n.kind {
        if !stroke {
            // The type path paints below the character strokes and the clipped art.
            t.type_path_paint = None;
        }
        for r in &mut t.runs {
            match stroke {
                true => r.style.stroke = Paint::None,
                false => r.style.fill = Paint::None,
            }
        }
    }
}

/// Hides one kind of clipping paint after the instance's overrides have been applied to its copy.
fn hide_art_kind(doc: &mut Document, symbol: Option<usize>, path: &[u32], stroke: bool) -> Option<()> {
    hide_kind(art_mut(Some(doc), symbol, path)?, stroke);
    Some(())
}

/// Whether art the renderer draws over the selection ([`Stack`]) draws at the point [`color_below`]
/// reads, where it covers the selection's color.
fn covered(
    s: &Session,
    renderer: &mut vectorcraft_render::Renderer,
    rich_black: bool,
    layer_row: Option<LayerRow>,
) -> std::result::Result<bool, String> {
    if layer_row.is_none() {
        super::has_selection(s)?;
    }
    let st = s.active().ok_or("no document open")?;
    let ids = &st.selection.objects;
    let (center, picked) = read_point(&st.doc, &st.selection, layer_row)?;
    let picked = picked.as_ref();
    let stack = Stack::of(&st.doc, ids, picked, !s.fill_active, layer_row);
    if stack.above.is_empty()
        && stack.art_above.is_empty()
        && stack.clip_strokes.is_empty()
        && stack.art_clip_strokes.is_empty()
        && stack.rows_above.is_empty()
        && stack.art_rows_above.is_empty()
    {
        return Ok(false);
    }
    let lost = || "the picked object is not found".to_string();
    // Only the art over the selection is drawn: for a picked object, the instance draws the objects
    // of its art after it, and a clipping path drawn after the selection draws only its stroke.
    let mut hidden: HashSet<NodeId> = stack.below.iter().filter(|id| !stack.clip_strokes.contains(id)).copied().collect();
    let mut copy = None;
    for id in &stack.clip_strokes {
        let doc = copy.get_or_insert_with(|| Document::clone(&st.doc));
        hide_kind(doc.node_mut(*id).ok_or("an object is not found")?, false);
    }
    match picked {
        Some(sp) if !stack.art_above.is_empty() || !stack.art_clip_strokes.is_empty() || !stack.art_rows_above.is_empty() => {
            let doc = copy.get_or_insert_with(|| Document::clone(&st.doc));
            let symbol = Some(own_symbol(doc, sp.instance).ok_or_else(lost)?);
            for path in stack.art_below.iter().filter(|p| !stack.art_clip_strokes.contains(p)).chain([&sp.path]) {
                hide_art_node(Some(doc), symbol, path, &mut hidden).ok_or_else(lost)?;
            }
            for path in &stack.art_clip_strokes {
                hide_art_kind(doc, symbol, path, false).ok_or_else(lost)?;
            }
            for (path, row) in &stack.art_rows_below {
                hide_row(art_mut(Some(doc), symbol, path).ok_or_else(lost)?, *row);
            }
        }
        Some(sp) => {
            hidden.insert(sp.instance);
        }
        None => match layer_row {
            Some(row) => hide_row(
                copy.get_or_insert_with(|| Document::clone(&st.doc)).node_mut(row.layer).ok_or("the targeted layer is not found")?,
                row.index,
            ),
            None => hidden.extend(ids.iter().map(|id| st.doc.node(*id).map_or(*id, |n| super::appearance_owner(&st.doc, n).id))),
        },
    }
    let h = BELOW_SIDE / 2.0;
    let region = craft_geom::Rect::new(center.x - h, center.y - h, center.x + h, center.y + h);
    for &(id, row) in &stack.rows_below {
        hide_row(copy.get_or_insert_with(|| Document::clone(&st.doc)).node_mut(id).ok_or("an object is not found")?, row);
    }
    let opts =
        vectorcraft_render::RenderOptions { background: None, artboards: false, hidden, rich_black, skip_templates: true, ..Default::default() };
    exclude_hidden_effect_sources(&st.doc, &mut copy, &opts.hidden);
    let doc = copy.as_ref().unwrap_or(&st.doc).without_template_sublayers();
    let failed = vectorcraft_render::decode_failures();
    let img = renderer.render_region_with(&doc, region, BELOW_SCALE, &opts);
    super::rasterfx::refuse_without_inks(failed).map_err(|e| e.to_string())?;
    Ok(img.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0))
}

/// Generated 3D surfaces carry their container's ID. Suppress hidden sources' paint in both
/// sample reads, retaining their geometry and strokes to place the shared projection frame.
fn exclude_hidden_effect_sources(original: &Document, copy: &mut Option<Document>, hidden: &HashSet<NodeId>) {
    fn filtered(n: &Arc<Node>, hidden: &HashSet<NodeId>, generated: bool) -> Option<Arc<Node>> {
        if generated && hidden.contains(&n.id) {
            let mut out = n.as_ref().clone();
            // Removing a profile moves the shared rotation axis; removing its paints also
            // changes Extrude/Inflate's bounds of filled regions and stroke outlines. Member
            // opacity suppresses its generated surfaces and shadows without changing either.
            // Wireframes ignore opacity, so their builders also receive an explicit exclusion.
            out.opacity = 0.0;
            out.extras_mut().exclude_effect_paint = true;
            return Some(Arc::new(out));
        }
        let generated = generated || n.appearance.effects.iter().any(|e| e.visible && effects::is_three_d(&e.id));
        let mut out: Option<Node> = None;
        if let Some(children) = n.children() {
            for (index, child) in children.iter().enumerate() {
                if let Some(child) = filtered(child, hidden, generated) {
                    let edited = out.get_or_insert_with(|| n.as_ref().clone());
                    if let Some(children) = edited.children_mut() {
                        children[index] = child;
                    }
                }
            }
        }
        out.map(Arc::new)
    }
    // Effects on instances or their enclosing containers also consume symbol geometry.
    fn effect_symbols(n: &Node, generated: bool, names: &mut Vec<String>) {
        let generated = generated || n.appearance.effects.iter().any(|e| e.visible && effects::is_three_d(&e.id));
        if generated && let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            names.push(symbol.clone());
        }
        for child in n.children().into_iter().flatten() {
            effect_symbols(child, generated, names);
        }
    }
    let doc = copy.as_ref().unwrap_or(original);
    let mut pending = vec![];
    for n in doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)) {
        effect_symbols(n, false, &mut pending);
    }
    let mut generated = HashSet::new();
    while let Some(name) = pending.pop() {
        if generated.insert(name.clone())
            && let Some(symbol) = doc.symbols.iter().find(|s| s.name == name)
        {
            effect_symbols(&symbol.art, true, &mut pending);
        }
    }
    let layers: Vec<_> = doc.layers.iter().enumerate().filter_map(|(i, n)| filtered(n, hidden, false).map(|n| (i, n))).collect();
    let symbols: Vec<_> =
        doc.symbols.iter().enumerate().filter_map(|(i, s)| filtered(&s.art, hidden, generated.contains(&s.name)).map(|n| (i, n))).collect();
    if !layers.is_empty() || !symbols.is_empty() {
        let doc = copy.get_or_insert_with(|| original.clone());
        for (i, n) in layers {
            doc.layers[i] = n;
        }
        for (i, n) in symbols {
            // test-lint: allow lost-symbol-size an object that is excluded or at 0% opacity keeps its box
            doc.symbols[i].art = n;
        }
    }
}

/// Hide rows without changing their indices or the position of Contents.
fn hide_row(n: &mut Node, row: usize) {
    match n.appearance.items.get_mut(row) {
        Some(vectorcraft_doc::AppearanceItem::Fill(f)) => f.visible = false,
        Some(vectorcraft_doc::AppearanceItem::Stroke(s)) => s.visible = false,
        None => {}
    }
}

/// Exclude copied symbol art from drawing while retaining geometry for ordinary ancestor paint.
/// A private id keeps the exclusion from affecting other instances of the original symbol.
fn hide_art_node(doc: Option<&mut Document>, symbol: Option<usize>, path: &[u32], hidden: &mut HashSet<NodeId>) -> Option<()> {
    let doc = doc?;
    let id = doc.alloc_id();
    art_mut(Some(doc), symbol, path)?.id = id;
    hidden.insert(id);
    Some(())
}

/// Hides fill or stroke row `item` of `n` (else its topmost row of the kind) and every row above it.
fn hide_rows(n: &mut Node, item: Option<usize>, stroke: bool) {
    let a = &mut n.appearance;
    let Some(i) = a.item_of_kind(item, !stroke).or_else(|| a.items.iter().rposition(|r| r.is_fill() != stroke)) else { return };
    for r in a.items.iter_mut().skip(i) {
        match r {
            vectorcraft_doc::AppearanceItem::Fill(f) => f.visible = false,
            vectorcraft_doc::AppearanceItem::Stroke(s) => s.visible = false,
        }
    }
}

/// The art the symbol instance `inst` of `doc` draws, as its symbol holds it.
fn inst_art(doc: &Document, inst: NodeId) -> Option<&Arc<Node>> {
    let NodeKind::SymbolInstance { symbol, .. } = &doc.node(inst)?.kind else { return None };
    doc.symbols.iter().find(|s| s.name == *symbol).map(|s| &s.art)
}

/// The object at `path` in the art of `doc`'s symbol at index `symbol` (the art's root for an empty
/// path).
fn art_mut<'a>(doc: Option<&'a mut Document>, symbol: Option<usize>, path: &[u32]) -> Option<&'a mut Node> {
    let mut n = Arc::make_mut(&mut doc?.symbols.get_mut(symbol?)?.art);
    for &i in path {
        n = Arc::make_mut(n.children_mut()?.get_mut(usize::try_from(i).ok()?)?);
    }
    Some(n)
}

/// Makes the symbol instance `inst` of `doc` draw a copy of its symbol, so that a change to the copy
/// leaves other instances as they are. Applies its overrides once before rows are filtered, and
/// preserves its slice placement settings. Returns the copy's index in the document's symbols.
fn own_symbol(doc: &mut Document, inst: NodeId) -> Option<usize> {
    let NodeKind::SymbolInstance { symbol, .. } = &doc.node(inst)?.kind else { return None };
    let mut sym = doc.symbols.iter().find(|s| s.name == *symbol)?.clone();
    let source = sym.name.clone();
    let overrides = &doc.node(inst)?.extras().symbol_overrides;
    vectorcraft_doc::symbol_overrides::apply(Arc::make_mut(&mut sym.art), overrides);
    sym.name = unique_name(&sym.name, |name| doc.symbols.iter().any(|s| s.name == name));
    let name = sym.name.clone();
    doc.set_symbol_nine_slice(&name, doc.symbol_nine_slice(&source));
    let natural = doc.symbol_natural_xf(&source).as_coeffs();
    let side = 2.0 * vectorcraft_doc::SYMBOL_HALF;
    super::brushsym::set_natural_size(doc, &name, Some((natural[0] * side, natural[3] * side)));
    doc.symbols.push(sym);
    if let Some(e) = doc.node_mut(inst)?.extras_if_any() {
        e.symbol_overrides.clear();
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &mut doc.node_mut(inst)?.kind {
        *symbol = name;
    }
    Some(doc.symbols.len() - 1)
}

#[cfg(test)]
mod blend_tests {
    use super::*;

    const ENDS: [Color; 2] = [Color::BLACK, Color::WHITE];

    fn rect(s: &mut Session, x: f64, y: f64) -> NodeId {
        let made = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 8, "height": 8})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    }

    fn fill(s: &mut Session, id: NodeId, mut params: Value) {
        params["ids"] = json!([id.0]);
        s.execute("paint.setFill", &params).unwrap();
    }

    /// Objects of every kind that a blend recolors, some of them in a group.
    fn mixed() -> (Session, Vec<NodeId>) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        for (name, kind) in [("Warm", "global"), ("Ink", "spot")] {
            s.execute("swatch.new", &json!({"name": name, "color": "#cc1122", kind: true})).unwrap();
        }
        let mut ids: Vec<NodeId> = (0..9).map(|i| rect(&mut s, f64::from(i) * 20.0, 10.0)).collect();
        for (at, params) in [
            (0, json!({"color": "#102030"})),
            (1, json!({"swatch": "Warm", "tint": 40})),
            (2, json!({"swatch": "Ink", "tint": 70})),
            (3, json!({"color": {"c": 10, "m": 20, "y": 30, "k": 40}})),
            (4, json!({"color": "#ff0000"})),
            (5, json!({"color": "#00ff00"})),
            (6, json!({"swatch": "Ink"})),
            (7, json!({"color": "#0000ff"})),
            (8, json!({"color": "#ffffff"})),
        ] {
            fill(&mut s, ids[at], params);
        }
        for at in [4, 7] {
            s.execute("select.set", &json!({"ids": [ids[at].0]})).unwrap();
            s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
            s.execute("object.mesh.setPointColor", &json!({"id": ids[at].0, "index": 0, "color": "#808000"})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [ids[5].0, ids[6].0, ids[7].0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let text = s.execute("text.create", &json!({"x": 50, "y": 100, "text": "Abc", "size": 20})).unwrap();
        let text = NodeId(text["id"].as_u64().unwrap());
        fill(&mut s, text, json!({"swatch": "Warm"}));
        ids.insert(4, text);
        (s, ids)
    }

    /// What a blend gives when it recolors one object after the other.
    fn one_by_one(d: &mut Document, ids: &[NodeId], model: Model) -> usize {
        let fills = Scope { fill: true, stroke: false, images: false, patterns: false };
        let last = ids.len() - 1;
        let mut changed = 0;
        for (i, id) in ids.iter().enumerate().take(last).skip(1) {
            let c = lerp_color(&ENDS[0], &ENDS[1], i as f32 / last as f32).in_model(model);
            let f = blend_map(d.node(*id), c);
            changed += Recolor::new(fills, &*f).run(d, &[*id]).unwrap();
        }
        changed
    }

    /// A blend recolors meshes, text, members of a group and fills with tints of swatches in one pass,
    /// with the colors that a pass for each object gives.
    #[test]
    fn one_pass_gives_each_object_the_color_of_its_place() {
        let (s, ids) = mixed();
        let before = &s.doc().unwrap().doc;
        for model in [Model::Rgb, Model::Cmyk, Model::Gray] {
            let (mut want, mut got) = (Document::clone(before), Document::clone(before));
            let count = one_by_one(&mut want, &ids, model);
            assert!(count >= ids.len() - 2, "{model:?}: each object between the ends changes, not {count}");
            let passes = RECOLOR_PASSES.get();
            assert_eq!(blend_between(&mut got, &ids, ENDS, model).unwrap(), count, "{model:?}");
            assert_eq!(RECOLOR_PASSES.get() - passes, 1, "{model:?}");
            for id in &ids {
                let [want, got] = [&want, &got].map(|d| serde_json::to_value(d.node(*id).unwrap()).unwrap());
                assert_eq!(got, want, "{model:?}: {id:?}");
            }
        }
    }

    /// An id that the list names twice gets the color of its last place.
    #[test]
    fn a_repeated_id_takes_the_color_of_its_later_place() {
        let (s, ids) = mixed();
        let listed = [ids[0], ids[1], ids[3], ids[1], ids[5], ids[9]];
        let (mut want, mut got) = (Document::clone(&s.doc().unwrap().doc), Document::clone(&s.doc().unwrap().doc));
        let count = one_by_one(&mut want, &listed, Model::Rgb);
        let passes = RECOLOR_PASSES.get();
        assert_eq!(blend_between(&mut got, &listed, ENDS, Model::Rgb).unwrap(), count);
        assert_eq!(RECOLOR_PASSES.get() - passes, 2);
        assert_eq!(fill_color(got.node(ids[1]).unwrap()), Some(lerp_color(&ENDS[0], &ENDS[1], 0.6).in_model(Model::Rgb)));
        for id in &ids {
            assert_eq!(fill_color(got.node(*id).unwrap()), fill_color(want.node(*id).unwrap()), "{id:?}");
        }
    }

    /// Each Blend command makes one pass over the document for 200 selected objects, and the object in
    /// the middle of its order gets the color halfway between the ends.
    #[test]
    fn each_blend_command_makes_one_pass_for_many_objects() {
        for command in ["edit.colors.blendFrontToBack", "edit.colors.blendHorizontally", "edit.colors.blendVertically"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 2000, "height": 2000})).unwrap();
            let ids: Vec<NodeId> = (0..201).map(|i| rect(&mut s, f64::from(i) * 9.0, f64::from(i) * 9.0)).collect();
            fill(&mut s, ids[0], json!({"color": "#000000"}));
            fill(&mut s, ids[200], json!({"color": "#ffffff"}));
            s.execute("paint.setFill", &json!({"ids": ids[1..200].iter().map(|id| id.0).collect::<Vec<_>>(), "color": "#ff0000"})).unwrap();
            s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
            let steps = s.doc().unwrap().history.undo.len();
            let passes = RECOLOR_PASSES.get();
            assert_eq!(s.execute(command, &json!({})).unwrap()["changed"], 199, "{command}");
            assert_eq!(RECOLOR_PASSES.get() - passes, 1, "{command}");
            let st = s.doc().unwrap();
            assert_eq!(st.history.undo.len(), steps + 1, "{command}");
            let [r, g, b] = fill_color(st.doc.node(ids[100]).unwrap()).unwrap().to_rgb();
            assert!([r, g, b].iter().all(|v| (v - 0.5).abs() < 0.01), "{command}: {r} {g} {b}");
        }
    }
}

#[cfg(test)]
mod contrast_cache_tests {
    use super::*;

    /// Coverage qualification uses the full channel range, independent of cell order.
    #[test]
    fn cmyk_black_coverage_checks_the_full_sample_span() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
        s.prefs.black_on_screen = "rich".into();
        let (_, mut backdrop) = contrast_measure(&s, &json!({"color": "#ffffff", "against": "#ffffff"})).unwrap();
        backdrop.check_black_coverage = true;
        let black = ink_planes([0.0, 0.0, 0.0, 1.0], 1.0);
        let peak = backdrop.display(black).into_iter().fold(0.0f32, f32::max);
        assert!(peak > 0.0);
        for span in [0.75, 1.5] {
            for order in [[1, 0, 2], [0, 1, 2], [2, 1, 0]] {
                backdrop.cells = order
                    .into_iter()
                    .map(|i| {
                        let mut under = black;
                        under[2] = [i as f32 * span / (2.0 * 255.0 * peak); 3];
                        ContrastCell {
                            count: 1,
                            under,
                            passes: vec![Pass { blend: BlendMode::Normal, opacity: 0.0, backdrop: (under, 1.0), isolate: true, inner: 0.0 }],
                        }
                    })
                    .collect();
                assert_eq!(backdrop.replay(black, false).mixed_black, span > 1.0, "span={span}, order={order:?}");
                if span > 1.0 {
                    assert_eq!(backdrop.rated(black), 0.0);
                }
            }
        }
        backdrop.check_black_coverage = false;
        assert!(!backdrop.replay(black, false).mixed_black);
        backdrop.check_black_coverage = true;
        for cell in &mut backdrop.cells {
            cell.passes[0].backdrop.0[0][0] = 0.5;
        }
        assert!(!backdrop.replay(black, false).mixed_black, "colored inks do not expose pure-black coverage");
    }

    /// Ink and display uniformity use the full byte range, not the first sample as a midpoint.
    #[test]
    fn sampled_channels_check_the_full_sample_span() {
        for order in [[1, 0, 2], [0, 1, 2], [2, 1, 0]] {
            let pixels = order.map(|v| [v, 0, 0, 255]);
            assert!(!sample_channels_uniform(&pixels));
            assert!(sample_channels_uniform(&pixels[..1]));
        }
        assert!(sample_channels_uniform(&[[1, 2, 3, 255], [2, 1, 3, 254]]));
        assert!(sample_channels_uniform(&[]));
        assert!(!sample_channels_uniform(&[[0, 0, 0, 0], [0, 0, 0, 2]]));
    }

    /// Coalescing preserves weights and keeps distinct coverage and pass inputs separate.
    #[test]
    fn cmyk_replay_coalesces_only_identical_inputs() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
        let (_, mut backdrop) = contrast_measure(&s, &json!({"color": "#ff00ff", "against": "#00ffff", "opacity": 50})).unwrap();
        let cell = backdrop.cells[0].clone();
        let mut coverage = cell.clone();
        coverage.under[2][0] = 0.0;
        let mut pass = cell.clone();
        pass.passes[0].opacity = 0.25;
        let mut under = cell.clone();
        under.under[0][0] = 0.5;
        backdrop.cells = vec![cell.clone(), cell.clone(), cell, coverage, pass, under];
        let cms = vectorcraft_color::cms::active();
        let shown = backdrop.shown(&cms, &Color::WHITE);
        let expected = backdrop.front(shown);
        backdrop.cells = coalesce_cells(backdrop.cells);
        assert_eq!(backdrop.cells.len(), 4);
        assert_eq!(backdrop.cells[0].count, 3);
        assert_eq!(backdrop.cells.iter().map(|cell| cell.count).sum::<usize>(), 6);
        let actual = backdrop.front(shown);
        assert!(actual.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6));
        assert!(coalesce_cells(vec![]).is_empty());
        backdrop.cells = coalesce_cells(vec![backdrop.cells[0].clone(); 16]);
        let before = DISPLAY_CONVERSIONS.get();
        backdrop.rated(shown);
        assert_eq!(DISPLAY_CONVERSIONS.get() - before, 2, "each precision converts one foreground");
    }

    /// Rating different picks converts their foregrounds, without converting the backdrop again.
    #[test]
    fn cmyk_ratings_reuse_the_background_display_average() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
        let (_, backdrop) = contrast_measure(&s, &json!({"color": "#ff00ff", "against": "#00ffff"})).unwrap();
        let cms = vectorcraft_color::cms::active();
        for color in [Color::WHITE, Color::BLACK, Color::cmyk(0.3, 0.7, 0.1, 0.2)] {
            let shown = backdrop.shown(&cms, &color);
            let before = DISPLAY_CONVERSIONS.get();
            backdrop.front(shown);
            let foreground = DISPLAY_CONVERSIONS.get() - before;
            let before = DISPLAY_CONVERSIONS.get();
            assert!(backdrop.rated(shown).is_finite());
            let rated = DISPLAY_CONVERSIONS.get() - before;
            assert!(foreground > 0);
            assert!(rated <= foreground * 2, "only the unrounded and rounded foregrounds convert: front={foreground}, rated={rated}");
        }
    }
}
