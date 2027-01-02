use super::drawn::{DrawnPlace, DrawnSearch};
use super::filter_box::{instance_brush_box, raster_paint_box, type_brush_box, with_live_brush_art, without_template_layers};
use super::glow::inner_glow_filter;
use super::nodes::{
    ArtNesting, ArtPosition, MASK, MAX_INLINE_NEST, NESTED_SYMBOLS, UNDECODED, doc_path, holds_warp_pieces, keeps_page_axes, node_appearances,
    paints_nothing, preserves_stroke_width,
};
use super::outlined::{EffectGroup, ListedFx};
use super::output::sanitize_id;
use super::text::extra_decimals;
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, Color, FillLayer, FillRule, GradientKind, GradientPaint, HashMap, ImageBlob, ImageMode, ImageSizes,
    ImageTag, LineCap, LineJoin, LinkedImage, Node, Paint, PathData, PatternNesting, Point, Props, Rect, StrokeAlign, StrokeLayer, StrokeSpace,
    Writer, Written, WrittenPattern, WrittenShape, base64_encode, blend_css, css, fmt_num, stroke,
};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use vectorcraft_color::{Freeform, cms::Model};
use vectorcraft_doc::cmyk::TooLarge;
use vectorcraft_doc::contour_corners::region_box;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, NESTED_WARNING};
use vectorcraft_doc::symbol_overrides::dynamic_art;
use vectorcraft_doc::{NodeKind, PatternDef, StandIn, SymbolBoxes};
use vectorcraft_effects::{TILES_TOO_DETAILED, TileWork, TileWriter, TypeStrokes};

/// The warning for a pattern whose period takes more tile positions than a fill places.
const PATTERN_TILES: &str = "pattern fills with more tiles than a fill places are written as one color";

/// A pattern where it is painted: its address and the coefficients of its transform.
type PlacedPattern = (usize, [u64; 6]);

/// What the `<pattern>` defs that count may still hold, and the room kept for those that a filter was
/// chosen for before they are written.
#[derive(Debug)]
pub(super) struct PeriodRoom {
    work: TileWork,
    /// What was taken for each def that isn't written yet.
    ahead: BTreeMap<PlacedPattern, usize>,
    /// The sum of `ahead`.
    kept: usize,
}

impl Default for PeriodRoom {
    fn default() -> Self {
        #[cfg(not(test))]
        let work = TileWork::default();
        #[cfg(test)]
        let work = period_room_tests::LIMIT.get().map_or_else(TileWork::default, TileWork::with_limit);
        Self { work, ahead: BTreeMap::new(), kept: 0 }
    }
}

impl PeriodRoom {
    /// Whether there is room for the def of `placed`, which `reserve` takes unless it is kept already.
    /// With `ahead` it is kept for the def, and else used for it. A def that finds no room gets what is
    /// kept for others, so that art looked at but never written leaves no def without room.
    fn take(&mut self, placed: PlacedPattern, ahead: bool, mut reserve: impl FnMut(&mut TileWork) -> bool) -> bool {
        if ahead && self.ahead.contains_key(&placed) {
            return true;
        }
        if !ahead && let Some(size) = self.ahead.remove(&placed) {
            self.kept -= size;
            return true;
        }
        let before = self.work.left();
        if reserve(&mut self.work) {
            if ahead {
                let size = before - self.work.left();
                self.ahead.insert(placed, size);
                self.kept += size;
            }
            return true;
        }
        if ahead || self.kept == 0 {
            return false;
        }
        self.work.give_back(before + self.kept);
        let fits = reserve(&mut self.work);
        if fits {
            self.ahead.clear();
            self.kept = 0;
        } else {
            self.work.give_back(before);
        }
        fits
    }
}

/// Which of the defs `written` for one placement of a pattern serves art in `nest` pattern tiles, in an
/// opacity mask when `in_mask`, with clips as fine as `stretch` ([`Writer::clip_stretch`]) and images of
/// `sizes`. `at` is where the art is among symbols and inline graphics. `None` when another one is written
/// for it.
fn serving_pattern<'w>(
    written: &'w [WrittenPattern],
    nest: u32,
    at: ArtPosition,
    in_mask: bool,
    stretch: f64,
    sizes: &ImageSizes,
) -> Option<&'w WrittenPattern> {
    let serving = || written.iter().filter(|w| w.nesting.serves(nest) && w.art.serves(at) && w.in_mask.is_none_or(|m| m == in_mask));
    // Past the limit, a definition for another tile size can serve in the same mask context. One that lacks
    // nested art comes after all others.
    let best = serving().max_by(|a, b| {
        let fine = |w: &WrittenPattern| w.fine_for.min(stretch);
        let whole = a.art.is_whole(at).cmp(&b.art.is_whole(at));
        let served = a.sampled.serves(sizes).cmp(&b.sampled.serves(sizes));
        whole.then(fine(a).total_cmp(&fine(b))).then(served).then_with(|| a.sampled.fallback_cmp(&b.sampled, sizes))
    });
    best.filter(|w| (w.fine_for >= stretch && w.sampled.serves(sizes)) || nest >= MAX_TILE_DEPTH || serving().count() >= MAX_IMAGE_SIZES)
}

/// The warning for embedded CMYK images.
pub const CMYK_IMAGES: &str = "SVG has only RGB colors: CMYK images are written as sRGB";
/// The warning for CMYK images the file only links to.
const CMYK_LINKS: &str = "SVG links to CMYK images: browsers show them in other colors or not at all. Embed the images to write them as sRGB";
/// The warning for embedded CMYK images whose inks there isn't enough memory for.
pub const CMYK_NO_MEMORY: &str =
    "there isn't enough memory for the inks of a CMYK image: it isn't written with the colors the canvas shows, and browsers may not show it";

/// CMYK image `b` in sRGB, with the colors the canvas shows ([`vectorcraft_render::cmyk_rgba`]),
/// as [`encoded_srgb`] writes them. `None` for other images and when its inks can't be read, and an
/// error when there isn't enough memory for them.
fn cmyk_web_image(b: &ImageBlob, embedded: bool) -> Result<Option<ImageBlob>, TooLarge> {
    Ok(vectorcraft_render::cmyk_rgba(b, embedded)?.and_then(|pixels| encoded_srgb(b, pixels)))
}

/// The straight RGBA pixels of image `b`, with their width and height, as a file: a JPEG stays a
/// JPEG, as a photo is many times larger as PNG; other images become PNG. `None` when they can't be
/// encoded.
fn encoded_srgb(b: &ImageBlob, (width, height, mut data): (u32, u32, Vec<u8>)) -> Option<ImageBlob> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
    let opaque = data.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    if opaque {
        // The RGB samples move up in place.
        for i in 0..data.len() / 4 {
            data.copy_within(4 * i..4 * i + 3, 3 * i);
        }
        data.truncate(data.len() / 4 * 3);
    }
    let layout = if opaque { ChannelLayout::Rgb } else { ChannelLayout::Rgba };
    let image = Image::from_raw(width, height, layout, SampleType::U8, data).ok()?;
    if vectorcraft_doc::cmyk::jpeg_components(&b.bytes).is_some() {
        // The samples were compressed once already: high quality with whole chroma adds little loss.
        let opts = EncodeOptions { jpeg_quality: 95, jpeg_chroma_subsampling: false, ..EncodeOptions::default() };
        return Some(ImageBlob::new("image/jpeg", craft_image_codecs::encode(&image, Format::Jpeg, &opts).ok()?));
    }
    Some(ImageBlob::png(craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).ok()?))
}

/// Image `b` as SVG viewers show it: PNG, JPEG, GIF, WebP and SVG as they are, other formats as
/// PNG. Viewers turn an image by its EXIF orientation, which the canvas does not, so a file with one
/// is written without it ([`vectorcraft_doc::decode::without_orientation`]).
fn web_image(b: &ImageBlob) -> Cow<'_, ImageBlob> {
    if matches!(b.mime.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/svg+xml") {
        let untagged = vectorcraft_doc::decode::without_orientation(&b.bytes);
        return untagged.map_or(Cow::Borrowed(b), |bytes| Cow::Owned(ImageBlob::new(b.mime.clone(), bytes)));
    }
    #[cfg(test)]
    web_image_tests::CONVERTED.set(web_image_tests::CONVERTED.get() + 1);
    let png = vectorcraft_doc::decode::decode_stored(&b.bytes, &Default::default()).ok().and_then(|mut img| {
        let raw = if in_own_profile(&img) {
            // Only the samples and their profile go into the PNG.
            img.meta = Default::default();
            img.cicp = None;
            img
        } else {
            craft_image_codecs::Image::from_raw(
                img.width(),
                img.height(),
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U8,
                img.to_rgba8(),
            )
            .ok()?
        };
        craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok()
    });
    png.map_or(Cow::Borrowed(b), |png| Cow::Owned(ImageBlob::png(png)))
}

/// Whether the canvas converts the gray or RGB samples of `img` to sRGB from the ICC profile its
/// file embeds ([`vectorcraft_doc::source_icc::source_profile`]). [`web_image`] writes such an image
/// with its own samples and that profile, which viewers convert from, as they do for the tagged
/// PNG and JPEG files it passes on. An sRGB profile, one the canvas can't use and one of another color
/// space are left out.
fn in_own_profile(img: &craft_image_codecs::Image) -> bool {
    let layout = img.layout();
    let gray = layout.is_gray();
    if !gray && !layout.is_rgb() {
        return false;
    }
    let white: &[f32] = if gray { &[1.0] } else { &[1.0; 3] };
    vectorcraft_doc::source_icc::source_profile(img.icc.as_deref(), !gray)
        .is_some_and(|profile| profile.to_srgb(white, vectorcraft_color::cms::Intent::RelativeColorimetric).is_some())
}

/// Does usvg, which our import and some viewers read files with, take two gradient stops at offsets
/// `a` and `b` (0..1) to be at one place: are they at most four steps of single precision apart? Of
/// three stops in a row like that, it leaves out the middle one.
pub(crate) fn one_place(a: f32, b: f32) -> bool {
    a == b || a.to_bits().abs_diff(b.to_bits()) <= 4
}

/// Which of a gradient's `stops` are written, each given with its offset as written and whether it
/// lies along a Smooth curve or the mix of two spot inks. The gradient's own stops all are. A stop along a curve is left out at
/// the written offset of another stop, and beside an own stop that it would make the middle one of
/// three at [`one_place`], which would then be left out in its stead.
fn written_stops(stops: &[(String, bool)]) -> Vec<bool> {
    let places: Vec<(&str, f32, bool)> = stops.iter().map(|(text, along)| (text.as_str(), text.parse().unwrap_or(0.0), *along)).collect();
    // For each stop, the next own stop: its offset as written and as a number, and whether the stop
    // after it is at its place.
    let (mut end, mut after) = (None, None);
    let mut ends: Vec<Option<(&str, f32, bool)>> = Vec::with_capacity(places.len());
    for &(text, at, along) in places.iter().rev() {
        ends.push(end);
        if !along {
            end = Some((text, at, after.is_some_and(|next| one_place(at, next))));
        }
        after = Some(at);
    }
    // The own stop before, with whether the stop written before it is at its place.
    let mut start: Option<(&str, f32, bool)> = None;
    // The last stop written.
    let mut last: Option<(&str, f32)> = None;
    let mut written = Vec::with_capacity(places.len());
    for (&(text, at, along), end) in places.iter().zip(ends.into_iter().rev()) {
        if !along {
            start = Some((text, at, last.is_some_and(|before| one_place(before.1, at))));
        }
        let repeated = last.is_some_and(|before| before.0 == text) || end.is_some_and(|own| own.0 == text);
        let hides = [start, end].into_iter().flatten().any(|own| own.2 && one_place(own.1, at));
        let kept = !(along && (repeated || hides));
        if kept {
            last = Some((text, at));
        }
        written.push(kept);
    }
    written
}

/// How many decimals the offsets of `stops` with Smooth midpoints are written with: six, or as many
/// more, up to the nine that hold single precision, as keep rounding from moving a color on the
/// steepest curve by more than about half a color level.
pub(crate) fn smooth_offset_decimals(stops: &[vectorcraft_color::GradientStop]) -> u8 {
    let needed = stops
        .windows(2)
        .filter(|w| w[0].offset < w[1].offset && w[0].has_moved_midpoint())
        .map(|w| {
            // The curve is a power of the way between the stops: the power is how steep it gets.
            let m = f64::from(w[0].half_mix());
            let steepest = 0.5f64.ln() / m.max(1.0 - m).ln() / f64::from(w[1].offset - w[0].offset);
            // A number written with `d` decimals is off by half of 10^-d at most.
            (steepest * 255.0).log10().ceil()
        })
        .fold(6.0, f64::max);
    needed.min(9.0) as u8
}

/// How far (0..1, one color level) a straight mix in the file may lie from a stop that
/// [`shown_gradient`] leaves out.
const LEFT_OUT_STRAY: f32 = 1.0 / 255.0;

/// The offsets of a gradient's own stops, and of its midpoints that [`shown_gradient`] keeps, each
/// midpoint with its value ([`vectorcraft_color::Gradient::expanded_with_midpoints`]).
type Places = Vec<(f32, Option<f32>)>;

/// The [`Places`] of `g`, without the midpoints between two stops whose colors mix on a curve (the
/// pairs that are true in `mixed`): the stops of the mix replace those.
fn own_places(g: &vectorcraft_color::Gradient, mixed: &[bool]) -> Places {
    if !g.method.is_classic() {
        return g.stops.iter().map(|s| (s.offset, None)).collect();
    }
    let mut pairs = mixed.iter().copied();
    let mut replaced = false;
    let mut places = Vec::new();
    for (offset, _, _, mid) in g.expanded_with_midpoints() {
        if mid.is_none() {
            replaced = pairs.next().unwrap_or(false);
        } else if replaced {
            continue;
        }
        places.push((offset, mid));
    }
    places
}

/// Which pairs of neighboring stops of `g` mix their inks on a curve of its own, in display colors.
/// Other arguments: as [`shown_gradient`]'s.
fn mixed_pairs(doc: &vectorcraft_doc::Document, g: &vectorcraft_color::Gradient, in_mask: bool) -> Vec<bool> {
    // Two swatches that are not both spot inks of the document mix as plain colors do.
    let mixed = |[a, b]: [&vectorcraft_color::GradientStop; 2]| {
        a.mixes_inks_with(b) && {
            let pair = vectorcraft_color::Gradient { midpoints: g.midpoints, ..vectorcraft_color::Gradient::new(g.kind, vec![a.clone(), b.clone()]) };
            vectorcraft_doc::inks::shown_gradient_in(doc, &pair, in_mask).is_some()
        }
    };
    g.stops.windows(2).map(|p| mixed([&p[0], &p[1]])).collect()
}

/// A color and opacity as they show, each channel from 0 to 1.
fn look(color: &Color, opacity: f32) -> [f32; 4] {
    let [r, g, b] = color.to_rgb();
    [r, g, b, opacity]
}

/// Is a color and opacity `a` more than [`LEFT_OUT_STRAY`] from `b`, as they show?
fn strays((a, a_opacity): (Color, f32), (b, b_opacity): (Color, f32)) -> bool {
    look(&a, a_opacity).iter().zip(look(&b, b_opacity)).any(|(a, b)| (a - b).abs() > LEFT_OUT_STRAY)
}

/// Gradient `g` as the ink planes of a CMYK document draw it ([`vectorcraft_doc::inks::ink_ramp`]),
/// with the [`Places`] of its own stops and midpoints. Between two stops where a mix of the display
/// colors that their inks show stays within [`LEFT_OUT_STRAY`] of the inks, it has the midpoint alone.
/// `None` where that is so between all of them and their inks show the stops' own colors: the gradient
/// is written as it is.
fn drawn_in_inks(doc: &vectorcraft_doc::Document, g: &vectorcraft_color::Gradient) -> Option<(vectorcraft_color::Gradient, Places)> {
    let mut drawn = vectorcraft_doc::inks::ink_ramp(doc, g)?;
    // The gradient with the colors that the inks of its own stops show.
    let mut shown = g.without_links();
    // For each drawn stop, the gradient's own stop at or before it, and whether it is that stop.
    let mut origins = Vec::with_capacity(drawn.stops.len());
    let mut passed = 0;
    for s in &drawn.stops {
        let own = shown.stops.get_mut(passed).filter(|own| own.offset == s.offset);
        let is_own = own.is_some();
        if let Some(own) = own {
            own.color = s.color;
            passed += 1;
        }
        origins.push((passed.saturating_sub(1), is_own));
    }
    let recolored = g.stops.iter().zip(&shown.stops).any(|(own, inks)| strays((own.color, own.opacity), (inks.color, inks.opacity)));
    // For each stop, whether the inks between it and the next one show otherwise than a mix of the two.
    let mut mixed = vec![false; g.stops.len()];
    let plain = shown.sampler();
    for (s, &(at, own)) in drawn.stops.iter().zip(&origins) {
        mixed[at] |= !own && strays(plain(s.offset), (s.color, s.opacity));
    }
    // An offset that isn't a number matches none: then every stop is kept.
    if passed < g.stops.len() {
        mixed.fill(true);
    }
    if !recolored && !mixed.contains(&true) {
        return None;
    }
    // The other methods mix the display colors on a curve, which the drawn stops follow.
    if !g.method.is_classic() {
        mixed.fill(true);
    }
    let places = own_places(g, &mixed);
    let midpoints: HashSet<u32> = places.iter().filter(|(_, mid)| mid.is_some()).map(|(offset, _)| offset.to_bits()).collect();
    let mut origins = origins.into_iter();
    drawn.stops.retain(|s| origins.next().is_some_and(|(at, own)| own || mixed[at] || midpoints.contains(&s.offset.to_bits())));
    Some((drawn, places))
}

/// Give each of `stops`, the written stops of the mix of a gradient ([`shown_gradient`]), that stands
/// for a midpoint among the gradient's `own` places that midpoint. The mix of a CMYK document
/// ([`vectorcraft_color::Gradient::in_inks`]) has midpoints as ordinary stops.
fn mark_midpoints(own: Places, stops: &mut [(f32, Color, f32, Option<f32>)]) {
    let mut left = stops.iter_mut().peekable();
    for (offset, mid) in own {
        while left.next_if(|s| s.0 < offset).is_some() {}
        // Own stops are taken too, so a midpoint at the same offset can't match one.
        if let Some(stop) = left.next_if(|s| s.0 == offset)
            && mid.is_some()
        {
            stop.3 = mid;
        }
    }
}

/// Gradient `g` as the canvas shows it, in an opacity mask when `in_mask`: two spot inks side by side
/// printed over each other and tints mixed as their ink is defined
/// ([`vectorcraft_doc::inks::shown_gradient_in`]), and in a CMYK document, outside a mask, all its
/// colors mixed in inks ([`drawn_in_inks`]). It has only as many of the stops added for that as a
/// straight RGB mix between them needs to stay within [`LEFT_OUT_STRAY`] of the others. The
/// gradient's own stops all stay, and so do its midpoints outside those mixes.
pub(crate) fn shown_gradient<'g>(
    doc: &vectorcraft_doc::Document,
    g: &'g vectorcraft_color::Gradient,
    in_mask: bool,
) -> Cow<'g, vectorcraft_color::Gradient> {
    shown_with_places(doc, g, in_mask).map_or(Cow::Borrowed(g), |(shown, _)| Cow::Owned(shown))
}

/// [`shown_gradient`] with the [`Places`] of the stops and midpoints that are the gradient's own.
/// `None` when it is written as it is.
fn shown_with_places(
    doc: &vectorcraft_doc::Document,
    g: &vectorcraft_color::Gradient,
    in_mask: bool,
) -> Option<(vectorcraft_color::Gradient, Places)> {
    let in_inks = doc.color_mode == vectorcraft_doc::ColorMode::Cmyk && !in_mask;
    let (mut shown, places) = if in_inks {
        drawn_in_inks(doc, g)?
    } else {
        let shown = vectorcraft_doc::inks::shown_gradient_in(doc, g, in_mask)?;
        (shown, own_places(g, &mixed_pairs(doc, g, in_mask)))
    };
    let all = std::mem::take(&mut shown.stops);
    let looks: Vec<[f32; 4]> = all.iter().map(|s| look(&s.color, s.opacity)).collect();
    // A stop that shares its offset with both ends isn't on a line between them (the way is not a number).
    let straight = |from: usize, to: usize| {
        let (Some(a), Some(b)) = (all.get(from), all.get(to)) else { return false };
        (from + 1..to).all(|i| {
            let along = (all[i].offset - a.offset) / (b.offset - a.offset);
            (0..4).all(|c| (looks[from][c] + (looks[to][c] - looks[from][c]) * along - looks[i][c]).abs() <= LEFT_OUT_STRAY)
        })
    };
    let mut own = places.iter().map(|(offset, _)| *offset).peekable();
    let mut last = 0;
    for (i, s) in all.iter().enumerate() {
        while own.next_if(|offset| *offset < s.offset).is_some() {}
        let is_own = own.next_if(|offset| *offset == s.offset).is_some();
        if is_own || !straight(last, i + 1) {
            last = i;
            shown.stops.push(s.clone());
        }
    }
    Some((shown, places))
}

/// `g` with its gradient as [`shown_gradient`] gives it when the canvas mixes spot inks in it
/// ([`mixes_spot_inks`]), the stops then in display RGB and unlinked: what is cut from it has the
/// colors on screen and mixes no inks again. What the canvas cuts from another gradient mixes
/// afterwards.
pub(super) fn shown_ramp<'g>(doc: &vectorcraft_doc::Document, g: &'g GradientPaint, in_mask: bool) -> Cow<'g, GradientPaint> {
    if !mixes_spot_inks(doc, &g.gradient, in_mask) {
        return Cow::Borrowed(g);
    }
    let mut gradient = shown_gradient(doc, &g.gradient, in_mask).without_links();
    for stop in &mut gradient.stops {
        stop.color = Color::from_display_rgb(stop.color.to_rgb());
    }
    Cow::Owned(GradientPaint { gradient, ..g.clone() })
}

/// Does the canvas mix spot inks in `g` ([`vectorcraft_doc::inks::shown_gradient_in`])?
pub(super) fn mixes_spot_inks(doc: &vectorcraft_doc::Document, g: &vectorcraft_color::Gradient, in_mask: bool) -> bool {
    vectorcraft_doc::inks::shown_gradient_in(doc, g, in_mask).is_some()
}

/// Stroke `s` with its gradient, if it has one, as [`shown_ramp`] gives it.
pub(super) fn shown_stroke<'s>(doc: &vectorcraft_doc::Document, s: &'s StrokeLayer, in_mask: bool) -> Cow<'s, StrokeLayer> {
    match &s.paint {
        Paint::Gradient(g) => match shown_ramp(doc, g, in_mask) {
            Cow::Owned(shown) => Cow::Owned(StrokeLayer { paint: Paint::Gradient(Box::new(shown)), ..s.clone() }),
            Cow::Borrowed(_) => Cow::Borrowed(s),
        },
        _ => Cow::Borrowed(s),
    }
}

/// The usual file extension of an image MIME type.
fn image_ext(mime: &str) -> &str {
    match mime {
        "image/jpeg" => "jpg",
        "image/svg+xml" => "svg",
        m => m.strip_prefix("image/").filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin"),
    }
}

/// How one stroke is written.
pub(super) enum StrokePlan {
    /// Its brush art in document space after applying the stroke's brush options.
    Brush { art: Vec<Node> },
    /// A plain stroke or filled outlines in the path's own space.
    Written {
        stroke: Written,
        /// The placed centerline when a scaled symbol needs its own stroke geometry.
        placed: Option<BezPath>,
    },
}

type SourceInkList = std::sync::Arc<Vec<(Color, Option<String>)>>;

/// Track list identity rather than contents so shared mesh and brush inks cost one scan.
/// Retaining each Arc prevents its address being reused when temporary art is dropped.
#[derive(Default)]
pub(super) struct SourceInkLists {
    lists: HashMap<usize, SourceInkList>,
}

impl SourceInkLists {
    fn unnoted<'a>(&mut self, paint: &Paint, sources: &'a vectorcraft_doc::PaintSources) -> &'a [(Color, Option<String>)] {
        if matches!(paint, Paint::Solid { .. })
            && let Some(sources) = sources
            && let std::collections::hash_map::Entry::Vacant(entry) = self.lists.entry(std::sync::Arc::as_ptr(sources) as usize)
        {
            entry.insert(sources.clone());
            return sources;
        }
        &[]
    }
}

/// What a pattern def is written for ([`Writer::pattern_placement`]).
struct PatternPlacement {
    key: String,
    /// The tile holds a bent image to write for the page.
    bent: bool,
    /// The def is for a size or turn of its own.
    placed: bool,
    /// The decimal places for a `bent` tile.
    decimals: u8,
}

impl<'a> Writer<'a> {
    /// Note `color` (linked to `swatch`, when it is) as written to the file in sRGB: a CMYK or Lab
    /// color, or any color of a spot swatch (counted once by name, whatever its tint), goes into
    /// [`Self::warn_converted_colors`]'s count. RGB and gray colors that are not linked to a spot
    /// swatch are not counted. Colors the writer derives from noted ones (blend steps, mesh
    /// patches, brush tints) are counted too when they are CMYK or Lab. Symbol stains are counted
    /// when a solid paint affected by them is written.
    pub(super) fn note_color(&mut self, color: &Color, swatch: Option<&str>) {
        if let Some(name) = swatch.filter(|name| self.spot_swatches.contains(name)) {
            self.converted_colors.insert(format!("spot {name}"));
        } else if matches!(color, Color::Cmyk { .. } | Color::Lab { .. }) {
            self.converted_colors.insert(format!("{color:?}"));
        }
    }

    /// Source inks are noted once per shared list, only when an associated solid paint is written.
    pub(super) fn note_sources(&mut self, paint: &Paint, sources: &vectorcraft_doc::PaintSources) {
        for (color, swatch) in self.noted_sources.unnoted(paint, sources) {
            self.note_color(color, swatch.as_deref());
        }
    }

    /// `#rrggbb` for `color` as the canvas shows it ([`Self::shown_solid`]), noted with
    /// [`Self::note_color`].
    pub(super) fn hex(&mut self, color: &Color, swatch: Option<&str>) -> String {
        self.note_color(color, swatch);
        self.shown_solid(color).to_hex()
    }

    /// Solid color `color` as the canvas shows it in the art being written: in the inks of a CMYK
    /// document ([`vectorcraft_doc::inks::shown_solid`]), but as it is in an opacity mask. Where the
    /// two differ, the definition it is in serves only art in a mask or only art outside one.
    fn shown_solid(&mut self, color: &Color) -> Color {
        if !self.separates(color) {
            return *color;
        }
        let shown = vectorcraft_doc::inks::shown_solid(self.doc, color);
        self.canvas_space.mask_images += usize::from(shown.to_rgba8(1.0) != color.to_rgba8(1.0));
        if self.canvas_space.in_mask { *color } else { shown }
    }

    /// Does the document draw `color` outside opacity masks in the inks it separates into?
    fn separates(&self, color: &Color) -> bool {
        self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk && !matches!(color, Color::Cmyk { .. })
    }

    /// Note each of gradient `g`'s own stops with [`Self::note_color`] (the in-between stops the
    /// file adds are mixes of them).
    fn note_gradient_colors(&mut self, g: &vectorcraft_color::Gradient) {
        for s in &g.stops {
            self.note_color(&s.color, s.swatch.as_deref());
        }
    }

    /// Note the source colors of paint `p` with [`Self::note_color`]: a solid color, or a
    /// gradient's stops (a freeform gradient's own points when it has them). Generated slices
    /// can also contain derived colors in addition to these original stops.
    pub(super) fn note_paint(&mut self, p: &Paint) {
        match p {
            Paint::Solid { color, swatch, .. } => self.note_color(color, swatch.as_deref()),
            Paint::Gradient(g) => self.note_gradient_paint(g),
            Paint::None | Paint::Pattern { .. } => {}
        }
    }

    /// Note gradient paint `g`'s source colors with [`Self::note_color`]: a freeform gradient's
    /// own points, or else the stops (a freeform gradient without points of its own samples its
    /// automatic points from them).
    fn note_gradient_paint(&mut self, g: &GradientPaint) {
        match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
            Some(f) => {
                for p in &f.points {
                    self.note_color(&p.color, None);
                }
            }
            None => self.note_gradient_colors(&g.gradient),
        }
    }

    /// The key of the pixels of `im` colorized with `color`, which shows as `rgb`.
    fn colorized_key(&self, im: &vectorcraft_doc::ImageObject, color: Color, rgb: [u8; 3], opaque: bool) -> super::ColorizedKey {
        let source = opaque.then(|| (color.key(), self.canvas_space.in_mask && self.separates(&color)));
        (im.key.clone(), im.width, im.height, (self.tiny() || opaque).then_some(rgb), opaque, source)
    }

    /// Colorize the decoded gray pixels without changing the source blob. The white pixels of the
    /// coverage image contribute their alpha to an alpha mask; Tiny uses the same alpha in RGBA.
    /// An opaque colorized image ([`Node::colorize_opaque`]) is written as the color tinted to
    /// each pixel's darkness, then converted to RGB, with the pixel's own alpha, in both profiles.
    /// `swatch` is the swatch `color` is linked to, if any.
    pub(super) fn colorized_image(&mut self, n: &Node, im: &vectorcraft_doc::ImageObject, color: Color, swatch: Option<&str>, blob: &ImageBlob) {
        let opaque = n.colorize_opaque();
        let shown = self.shown_solid(&color);
        // The tints of an opaque image can show otherwise in a mask when its color does not.
        self.canvas_space.mask_images += usize::from(opaque && self.separates(&color));
        let [r, g, b, _] = shown.to_rgba8(1.0);
        let rgb = [r, g, b];
        let key = self.colorized_key(im, color, rgb, opaque);
        // An image with pixels of its own (a glyph's art) has a key that names no image of the document.
        let (image, bilevel) = if let Some(made) = self.colorized.get(&key).filter(|_| im.pixels.is_none()) {
            made.clone()
        } else {
            // An opaque image's darkness and its own alpha; another image's coverage, its alpha.
            let read = if opaque { blob.darkness_and_alpha() } else { blob.coverage().map(|(w, h, cover)| (w, h, cover, None)) };
            let Some((width, height, coverage, own_alpha)) = read else {
                self.warn(UNDECODED);
                return;
            };
            if u64::from(width)
                .checked_mul(u64::from(height))
                .and_then(|pixels| pixels.checked_mul(4))
                .is_none_or(|bytes| bytes > vectorcraft_doc::max_raster_alloc())
            {
                self.warn(UNDECODED);
                return;
            }
            // An opaque one is an image in one ink, not a mask: smoothed, as PDF export lets
            // viewers smooth it.
            let bilevel = !opaque && vectorcraft_doc::bilevel_coverage(coverage.iter().copied());
            let mut rgba = Vec::with_capacity(coverage.len().saturating_mul(4));
            let mut tints = [None; 256];
            for (i, alpha) in coverage.into_iter().enumerate() {
                rgba.extend_from_slice(&if opaque {
                    let own = own_alpha.as_ref().and_then(|a| a.get(i).copied()).unwrap_or(255);
                    // Scale the source inks before converting, once per darkness level.
                    let [r, g, b, _] =
                        *tints[usize::from(alpha)].get_or_insert_with(|| self.shown_solid(&color.tinted(f32::from(alpha) / 255.0)).to_rgba8(1.0));
                    [r, g, b, own]
                } else if self.tiny() {
                    [rgb[0], rgb[1], rgb[2], alpha]
                } else {
                    [255, 255, 255, alpha]
                });
            }
            let Ok(pixels) =
                craft_image_codecs::Image::from_raw(width, height, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba)
            else {
                self.warn(UNDECODED);
                return;
            };
            let Ok(png) = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()) else {
                self.warn(UNDECODED);
                return;
            };
            let href = self.made_href(&ImageBlob::png(png));
            let image = self.image_tag(href, &im.width.to_string(), &im.height.to_string());
            if im.pixels.is_none() {
                self.colorized.insert(key, (image.clone(), bilevel));
            }
            (image, bilevel)
        };
        vectorcraft_effects::stroke::note_raster_lobe_fallback(|| Some(&blob.bytes));
        if let Some(observe) = self.observe_image {
            observe(self.doc, &im.key, super::ImageSource::Pixels(blob));
        }
        if self.opts.images == ImageMode::Link && im.link.is_some() && blob.is_proxy() {
            self.warn("SVG colorizes a linked image using its saved preview");
        }
        let ImageTag { name, size, aspect, href } = image;
        let id = self.id_attr(n);
        let transform = self.matrix(self.xf * im.xf);
        // A black-and-white image (a 1-bit image mask) keeps hard pixels, as the renderer and PDF
        // export draw it, with or without the node's own Pixelated setting ([`css::hard_pixels`]).
        // Another's setting is written as it is.
        let pixelated = if n.extras().pixelated && !bilevel { " image-rendering=\"pixelated\"" } else { "" };
        let hard = if bilevel { css::hard_pixels(self.tiny()) } else { vec![] };
        self.note_color(&color, swatch);
        if self.tiny() || opaque {
            let mut props = css::transparency(n);
            props.extend(hard);
            let outer = self.attrs(&props);
            self.line(&format!("<{name}{id}{size} transform=\"{transform}\"{aspect}{outer}{pixelated} xlink:href=\"{href}\"/>"));
            return;
        }
        let outer = self.attrs(&css::transparency(n));
        let sampling = format!("{}{pixelated}", self.attrs(&hard));
        let mask = self.fresh_id("colorize-mask");
        let pixels = Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height));
        let b = (self.xf * im.xf).transform_rect_bbox(pixels).inflate(1.0, 1.0);
        let (x, y, w, h) = (self.num(b.x0), self.num(b.y0), self.num(b.width()), self.num(b.height()));
        self.def(1, &format!("<mask id=\"{mask}\" {MASK} mask-type=\"alpha\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\">"));
        self.def(2, &format!("<{name}{size} transform=\"{transform}\"{aspect}{sampling} xlink:href=\"{href}\"/>"));
        self.def(1, "</mask>");
        self.line(&format!("<g{id} mask=\"url(#{mask})\"{outer}>"));
        self.depth += 1;
        self.line(&format!("<g transform=\"{transform}\">"));
        self.depth += 1;
        self.line(&format!("<rect width=\"{}\" height=\"{}\" fill=\"{}\"{sampling}/>", im.width, im.height, shown.to_hex()));
        self.depth -= 1;
        self.line("</g>");
        self.depth -= 1;
        self.line("</g>");
    }

    /// The `href` of image `im`: its file with [`ImageMode::Link`] (or when its pixels are
    /// missing), else its bytes, a CMYK image's converted to sRGB as the canvas shows them (through
    /// its own profile with `embedded`). `None` when it has neither.
    pub(super) fn image_href(&mut self, im: &vectorcraft_doc::ImageObject, embedded: bool) -> Option<String> {
        if let Some(link) = self.external_image_link(im) {
            return Some(link.path.clone());
        }
        let blob = self.doc.image_blob(im).filter(|b| !b.bytes.is_empty())?;
        // SVG Source only names its images, so none is converted for it.
        if self.opts.editor_markers {
            return Some(self.blob_href(blob));
        }
        if blob.is_cmyk() {
            match cmyk_web_image(blob, embedded) {
                Ok(Some(image)) => {
                    self.warn(CMYK_IMAGES);
                    return Some(self.blob_href(&image));
                }
                Ok(None) => {}
                Err(TooLarge) => self.warn(CMYK_NO_MEMORY),
            }
        }
        Some(self.blob_href(&web_image(blob)))
    }

    /// Report that image object `im` is written: each object that shows it, also those that share
    /// one `<image>`.
    pub(super) fn note_image(&mut self, im: &vectorcraft_doc::ImageObject) {
        if let Some(link) = self.external_image_link(im) {
            if self.doc.image_blob(im).is_some_and(ImageBlob::is_cmyk) {
                self.warn(CMYK_LINKS);
            }
            if let Some(observe) = self.observe_image {
                observe(self.doc, &im.key, super::ImageSource::External { link, blob: self.doc.image_blob(im) });
            }
            return;
        }
        let Some(blob) = self.doc.image_blob(im).filter(|b| !b.bytes.is_empty()) else { return };
        vectorcraft_effects::stroke::note_raster_lobe_fallback(|| Some(&blob.bytes));
        if let Some(observe) = self.observe_image {
            observe(self.doc, &im.key, super::ImageSource::Pixels(blob));
        }
        if self.opts.images == ImageMode::Link && im.link.is_some() && blob.is_proxy() {
            self.warn("SVG holds the saved preview of a linked image whose file is missing, unreadable or changed (relink or update it)");
        }
    }

    /// The link the file names for image `im`: its own with [`ImageMode::Link`], or when its pixels
    /// are missing. `None` when the file holds its pixels, as it does with [`ImageMode::Link`] for an
    /// image whose link makes its colors from the file's ([`vectorcraft_doc::LinkedPixels`]).
    /// A verified file with the same colors can still be linked. SVG Source names every linked file.
    pub(super) fn external_image_link<'i>(&self, im: &'i vectorcraft_doc::ImageObject) -> Option<&'i vectorcraft_doc::LinkInfo> {
        let link = im.link.as_ref()?;
        let blob = self.doc.image_blob(im);
        let as_file = || {
            self.opts.editor_markers
                || link.pixels == vectorcraft_doc::LinkedPixels::File
                || (self.verified_image_link.is_some_and(|verified| verified(link))
                    && link.hash.as_deref().is_some_and(|hash| {
                        im.key.split(' ').next() == Some(hash)
                            && blob.is_none_or(|blob| blob.bytes.is_empty() || blob.is_proxy() || blob.content_key() == hash)
                    }))
        };
        let external = blob.is_none_or(|blob| blob.bytes.is_empty()) || (self.opts.images == ImageMode::Link && as_file());
        external.then_some(link)
    }

    /// A fill or stroke value. Gradients resolve unset geometry against `bounds` (the space
    /// [`Self::xf`] maps into user space, as the renderer does).
    pub(super) fn paint(&mut self, p: &Paint, bounds: Option<Rect>) -> String {
        self.paint_at_opacity(p, bounds, 1.0).0
    }

    /// [`Self::paint`] for a fill or stroke of `opacity`, with the opacity to write: less when a
    /// pattern is written as one color that isn't opaque ([`Self::one_paint_pattern`]).
    pub(super) fn paint_at_opacity(&mut self, p: &Paint, bounds: Option<Rect>, opacity: f32) -> (String, f32) {
        let paint = match p {
            Paint::None => "none".into(),
            Paint::Pattern { pattern, xf } => {
                let doc = self.doc;
                if let Some(def) = doc.pattern(pattern).filter(|def| def.nests_too_deep(*xf, self.pattern_nest)) {
                    self.pattern_reach = MAX_TILE_DEPTH + 1;
                    return self.one_paint_pattern(def, opacity, NESTED_WARNING);
                }
                match self.pattern_def(pattern, *xf) {
                    Ok(Some(id)) => format!("url(#{id})"),
                    Ok(None) => "none".into(),
                    Err((def, warning)) => return self.one_paint_pattern(def, opacity, warning),
                }
            }
            Paint::Solid { color, swatch, .. } => self.hex(color, swatch.as_deref()),
            Paint::Gradient(g) => format!("url(#{})", self.gradient_def(g, bounds.unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0)))),
        };
        (paint, opacity)
    }

    /// Whether the SVG fill or stroke value for `paint` is `none`.
    pub(super) fn writes_no_paint(&self, paint: &Paint) -> bool {
        match paint {
            Paint::None => true,
            Paint::Pattern { pattern, xf } => self.doc.pattern(pattern).is_none_or(|def| {
                if def.nests_too_deep(*xf, self.pattern_nest) { self.stand_in(def).paint.is_none() } else { self.pattern_nest >= MAX_TILE_DEPTH }
            }),
            _ => false,
        }
    }

    /// The one paint of `def`, whose tiles aren't written for the reason that `warning` gives, for a fill
    /// or stroke of `opacity` ([`PatternDef::stand_in_paint`]): gray for art without a color to take.
    fn one_paint_pattern(&mut self, def: &PatternDef, opacity: f32, warning: &str) -> (String, f32) {
        let found = self.stand_in(def);
        // Art that paints nothing can be hidden art that the file would have kept.
        if !found.paint.is_none() || self.opts.hidden_layers {
            self.warn(warning);
        }
        (self.paint(&found.paint, None), opacity * found.opacity)
    }

    /// The paint and opacity that `def` is written as in place of its tiles.
    fn stand_in(&self, def: &PatternDef) -> StandIn {
        let brushes = vectorcraft_brush::BrushLookup::default();
        let found = def.stand_in_paint(false, &|st| brushes.stroke(self.doc, st).is_some());
        found.unwrap_or_else(|| StandIn::plain(Paint::solid(Color::gray(0.5))))
    }

    /// The one paint that pattern `def`, placed by `xf` and drawn `at` a place in the art being written, is
    /// written as: no paint under a placement without an inverse. `None` when it is written as its tiles. A
    /// filter is chosen by this before the art under it is written, so room found for a period is kept for
    /// its def. The room for patterns in the tiles of others or of a brush isn't looked at: those are
    /// placed as each tile is written.
    pub(super) fn written_stand_in(&self, def: &PatternDef, xf: Affine, at: DrawnPlace) -> Option<StandIn> {
        let m = self.xf * xf;
        if m.is_finite() && !m.inverse().is_finite() {
            return Some(StandIn::plain(Paint::None));
        }
        let direct = at.patterns == 0 && !at.in_brush;
        let one_paint = def.nests_too_deep(xf, self.pattern_nest + at.patterns)
            || self.period_copies.refused(def)
            || (direct && !self.pattern_written(def, m, at.in_mask()) && !self.period_fits(def, m, true));
        one_paint.then(|| self.stand_in(def))
    }

    /// Whether the file has a `<pattern>` def that serves `def` placed by `m` in the art being written, or
    /// with `masked` in an opacity mask of it.
    fn pattern_written(&self, def: &PatternDef, m: Affine, masked: bool) -> bool {
        let key = self.pattern_key(&def.name, m);
        let own = self.own_pattern_key(&key);
        let (in_mask, stretch) = (masked || self.canvas_space.in_mask, self.clip_stretch());
        let (_, sizes) = self.pattern_sizes(def, m);
        let written = [key, own].map(|key| self.patterns.get(&key).map_or(&[][..], Vec::as_slice));
        let at = self.art_position(true);
        written.iter().any(|written| serving_pattern(written, self.pattern_nest, at, in_mask, stretch, &sizes).is_some())
    }

    /// How much the patterns around the art being written enlarge Tiny's clips outside strokes, which are
    /// as fine as that: a def written for a smaller size is too coarse, unless no more can be written.
    fn clip_stretch(&self) -> f64 {
        if self.tiny() { self.around_stretch } else { 1.0 }
    }

    /// The space the canvas draws the tile of `def`, placed by `m`, in, and the sizes that the images of
    /// gradients in its def follow. The canvas draws the tile as an image, which can be larger or smaller
    /// than the tile is on the page.
    fn pattern_sizes(&self, def: &PatternDef, m: Affine) -> (Affine, ImageSizes) {
        let place = self.canvas_space.place;
        let page = place.page * self.outer_xf * m;
        let drawn = def.drawn_space(page, place.drawn);
        (drawn, ImageSizes::of(drawn * page, page))
    }

    /// Whether the file has room for the copies of `def`'s art, placed by `m`, that a `<pattern>` holds,
    /// where they count ([`vectorcraft_effects::PeriodCopies::counted`]). With `ahead`, the room is kept
    /// until the def is written, which then takes no more ([`PeriodRoom`]).
    fn period_fits(&self, def: &PatternDef, m: Affine, ahead: bool) -> bool {
        let Some(count) = self.period_copies.counted(def, self.pattern_nest) else { return true };
        let writer = TileWriter {
            hidden: self.opts.hidden_layers,
            masks: !self.tiny(),
            // Type that is written as text counts as its outlines too: a file writes ruby, vertical type
            // and some others that way (see [`Self::text_node`]).
            type_outlines: true,
            type_strokes: TypeStrokes::InType,
            inline_depth: MAX_INLINE_NEST,
            clear: true,
            trimmed_outlines: true,
            clipped_strokes: true,
            conic_wedges: CONIC_WEDGES,
            diamond_quadrants: true,
            ..TileWriter::default()
        }
        .drawn_under(self.outer_xf * m);
        let (doc, brushes, effects) = (self.doc, &self.brushes, &self.brush_effects);
        let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
            let (brush, path) = (brushes.stroke(doc, st)?, path?);
            let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, path, st, left);
            // Pieces that already hold too much are measured as they are.
            Some(if *left == 0 { pieces } else { effects.measure(doc, pieces) })
        };
        let placed = (std::ptr::from_ref(def).addr(), m.as_coeffs().map(f64::to_bits));
        self.period_room.borrow_mut().take(placed, ahead, |work| work.reserve(doc, def, count, writer, &mut art))
    }

    /// The warning for a pattern whose period isn't written as a `<pattern>`: finding its copies takes more
    /// tile positions than a fill places, or the file has no room for them ([`Self::period_fits`]).
    fn period_refusal(&self, def: &PatternDef, m: Affine) -> Option<&'static str> {
        if self.period_copies.refused(def) {
            return Some(PATTERN_TILES);
        }
        (!self.period_fits(def, m, false)).then_some(TILES_TOO_DETAILED)
    }

    /// The id of a `<pattern>` def for pattern `name` placed by `xf`: one period (super-tile) of the
    /// tiling, with every instance that reaches into it. `Ok(None)` for a missing pattern, a placement
    /// without an inverse, or a pattern left out at the nesting limit. The error gives the pattern and
    /// warning for a period written as one paint ([`Self::period_refusal`]).
    fn pattern_def(&mut self, name: &str, xf: Affine) -> Result<Option<String>, (&'a PatternDef, &'static str)> {
        let doc = self.doc;
        let Some(def) = doc.pattern(name) else { return Ok(None) };
        let m = self.xf * xf;
        // The placement in the def being written, which instances with other transforms can share.
        if m.is_finite() && !m.inverse().is_finite() {
            return Ok(None);
        }
        let stretch = self.clip_stretch();
        let PatternPlacement { key, bent, placed, decimals: tile_decimals } = self.pattern_placement(name, def, m);
        let nest = self.pattern_nest;
        let placed_on_page = self.outer_xf * m;
        let place = self.canvas_space.place;
        let (drawn, sizes) = self.pattern_sizes(def, m);
        let in_mask = self.canvas_space.in_mask;
        let written = self.patterns.get(&key).map_or(&[][..], Vec::as_slice);
        let at = self.art_position(true);
        if let Some(written) = serving_pattern(written, nest, at, in_mask, stretch, &sizes) {
            self.pattern_reach = self.pattern_reach.max(nest + written.nesting.levels);
            let (id, finest, art) = (written.id.clone(), written.fine_for, written.art);
            self.fine_clips += usize::from(finest.is_finite());
            self.canvas_space.images.count(&written.sampled);
            self.canvas_space.mask_images += usize::from(written.in_mask.is_some());
            if !written.sampled.serves(&sizes) {
                self.warn(SHARED_IMAGE_SIZE);
            }
            if finest < stretch {
                self.warn(stroke::OUTSIDE_CLIP_INEXACT);
            }
            self.note_art_nesting(art, at);
            self.warn_shared_blends(&id, true);
            return Ok(Some(id));
        }
        // Only a pattern that paints nothing gets here this deep.
        if nest >= MAX_TILE_DEPTH {
            return Ok(None);
        }
        if ArtNesting::none_fits(written.iter().map(|w| &w.art), at) {
            self.warn(NESTED_SYMBOLS);
            self.art_cut = true;
            return Ok(None);
        }
        if let Some(warning) = self.period_refusal(def, m) {
            return Err((def, warning));
        }
        if self.tiny() {
            self.warn("SVG Tiny 1.2 has no patterns: viewers limited to it leave out pattern fills and strokes");
        }
        self.placed_patterns += u32::from(placed);
        let id = self.fresh_id("pattern");
        let reach = std::mem::replace(&mut self.pattern_reach, nest + 1);
        let (pw, ph) = def.period();
        let (saved_body, saved_xf, saved_depth) = (std::mem::take(&mut self.body), self.xf, self.depth);
        // The instances around the painted object leave the tile as it is.
        let saved_instance_xf = std::mem::replace(&mut self.instance_xf, Affine::IDENTITY);
        let saved_stroke_xf = std::mem::replace(&mut self.stroke_instance_xf, Affine::IDENTITY);
        let saved_stroke_space = std::mem::take(&mut self.stroke_space);
        let around = self.around_stretch;
        self.around_stretch *= max_stretch(m);
        let saved_group_xf = std::mem::replace(&mut self.group_xf, Affine::IDENTITY);
        let clips = self.fine_clips;
        let saved_outer_xf = self.outer_xf;
        self.outer_xf = placed_on_page;
        self.canvas_space.place.drawn = drawn;
        self.canvas_space.place.shown_drawn = def.drawn_space(place.shown * placed_on_page, place.shown_drawn);
        let images = self.canvas_space.images;
        let mask_images = self.canvas_space.mask_images;
        let saved_decimals = self.decimals;
        if bent {
            self.decimals = tile_decimals;
        }
        let enclosing_filter = std::mem::take(&mut self.filter_context);
        let masks = std::mem::take(&mut self.masks);
        // The region of a mask that a clipping path's parts share doesn't cover the tile's art.
        let shared_masks = std::mem::take(&mut self.shared_masks);
        // The tile takes no part in a knockout group around the object.
        let knockout = std::mem::take(&mut self.knockout);
        self.depth = 3;
        let suppressed = std::mem::replace(&mut self.suppress_identity, false);
        self.pattern_nest += 1;
        // The tile is its own picture: no knockout mask is around its art.
        let saved_levels = std::mem::take(&mut self.knockout_levels);
        let links = std::mem::take(&mut self.links);
        let enclosing_art = self.start_art_nesting();
        self.shared_art(&id, true, |w| {
            let offsets = def.offsets_covering(Rect::new(0.0, 0.0, pw, ph));
            // Another object or copy in the tile can be below the art.
            w.lowest = offsets.len() == 1 && def.art.iter().filter(|a| !paints_nothing(a)).count() == 1;
            for o in offsets {
                w.xf = def.instance_xf(o);
                for a in &def.art {
                    w.node(a);
                }
            }
        });
        let art = self.end_art_nesting(enclosing_art, at);
        self.links = links;
        self.knockout_levels = saved_levels;
        self.pattern_nest -= 1;
        let nesting = PatternNesting { at: nest, levels: self.pattern_reach - nest };
        self.pattern_reach = self.pattern_reach.max(reach);
        let fine_for = if self.fine_clips > clips { stretch } else { f64::INFINITY };
        let sampled = self.canvas_space.images.sampled_since(images, &sizes);
        let in_mask = (self.canvas_space.mask_images > mask_images).then_some(in_mask);
        self.patterns.entry(key).or_default().push(WrittenPattern { id: id.clone(), nesting, art, fine_for, sampled, in_mask });
        self.masks = masks;
        self.shared_masks = shared_masks;
        self.filter_context = enclosing_filter;
        self.suppress_identity = suppressed;
        self.knockout = knockout;
        let content = std::mem::replace(&mut self.body, saved_body);
        self.xf = saved_xf;
        self.instance_xf = saved_instance_xf;
        self.stroke_instance_xf = saved_stroke_xf;
        self.stroke_space = saved_stroke_space;
        self.around_stretch = around;
        self.group_xf = saved_group_xf;
        self.outer_xf = saved_outer_xf;
        self.canvas_space.place = place;
        self.depth = saved_depth;
        let head = format!(
            "<pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" width=\"{}\" height=\"{}\" patternTransform=\"{}\">",
            self.num(pw),
            self.num(ph),
            self.matrix(m)
        );
        self.decimals = saved_decimals;
        self.def(1, &head);
        self.defs.push_str(&content);
        self.def(1, "</pattern>");
        Ok(Some(id))
    }

    /// The key in [`Self::patterns`] of the defs for pattern `name` with transform `m`.
    fn pattern_key(&self, name: &str, m: Affine) -> String {
        format!("{name}|{}|{:?}", self.decimals, m.as_coeffs())
    }

    /// The key of those with `key` that are written for the transforms around this user space
    /// ([`Self::pattern_placement`]).
    fn own_pattern_key(&self, key: &str) -> String {
        let [a, b, c, d, ..] = self.outer_xf.as_coeffs();
        format!("{key}|{:?}", [a, b, c, d])
    }

    /// What a def for pattern `name` with transform `m` is written for. The pieces of a bent image
    /// are written for their size and turn on the page, which the transforms around this user space
    /// change too. Past the limit, such tiles share the def.
    fn pattern_placement(&mut self, name: &str, def: &PatternDef, m: Affine) -> PatternPlacement {
        const MAX_PLACED_PATTERNS: u32 = 256;
        let mut key = self.pattern_key(name, m);
        let (own_axes, decimals) = (!keeps_page_axes(self.outer_xf), self.placed_decimals(self.outer_xf * m));
        let bent = !self.opts.editor_markers && (own_axes || decimals > self.decimals) && {
            let (doc, lookup) = (self.doc, &self.symbol_lookup);
            let pieces = || holds_warp_pieces(doc, &|name: &str| lookup.symbol(name), def.art.iter().map(|a| &**a).collect());
            *self.warp_patterns.entry(name.to_string()).or_insert_with(pieces)
        };
        let placed = bent && own_axes;
        if placed {
            let own = self.own_pattern_key(&key);
            if self.placed_patterns < MAX_PLACED_PATTERNS || self.patterns.contains_key(&own) {
                key = own;
            } else {
                self.warn("some pattern tiles that hold bent images share one tile at another size or turn, so faint lines can show in them");
            }
        }
        PatternPlacement { key, bent, placed, decimals }
    }

    /// Note a gradient that shows otherwise in an opacity mask of a CMYK document
    /// ([`shown_gradient`]): the definition it is in serves only art in a mask or only art outside one.
    fn note_mask_mix(&mut self, g: &vectorcraft_color::Gradient) {
        let cmyk = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        self.note_mask_mix_of(g, cmyk && matches!(shown_gradient(self.doc, g, false), Cow::Owned(_)));
    }

    /// [`Self::note_mask_mix`], given whether `g` gets stops for its inks outside a mask of a CMYK document.
    fn note_mask_mix_of(&mut self, g: &vectorcraft_color::Gradient, in_inks: bool) {
        let cmyk = self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk;
        self.canvas_space.mask_images += usize::from(cmyk && (in_inks || mixes_spot_inks(self.doc, g, true)));
    }

    /// [`Self::note_mask_mix`] for the gradient of `paint`, if it has one.
    pub(super) fn note_paint_mask_mix(&mut self, paint: &Paint) {
        if let Paint::Gradient(g) = paint {
            self.note_mask_mix(&g.gradient);
        }
    }

    /// `g` as the canvas shows it in the art being written, for paint sampled from it.
    fn sampled_gradient<'g>(&mut self, g: &'g GradientPaint) -> Cow<'g, GradientPaint> {
        self.note_mask_mix(&g.gradient);
        let in_mask = self.canvas_space.in_mask;
        let in_inks = if in_mask { None } else { vectorcraft_doc::inks::ink_ramp(self.doc, &g.gradient) };
        match in_inks.or_else(|| vectorcraft_doc::inks::shown_gradient_in(self.doc, &g.gradient, in_mask)) {
            Some(gradient) => Cow::Owned(GradientPaint { gradient, ..g.clone() }),
            None => Cow::Borrowed(g),
        }
    }

    /// The id of a `<linearGradient>`/`<radialGradient>` def for `g` resolved against `bounds`.
    /// Identical gradients share one def; a gradient from a swatch takes the swatch's name as its
    /// id. A midpoint other than halfway is written as an extra stop marked `data-vc-midpoint`, or
    /// for a Smooth one as the stops along its curve, each marked with the midpoint and `smooth`
    /// (what import turns back into a midpoint). Between two spot inks, and between any two colors of a
    /// CMYK document, stops follow the colors of the mixed inks ([`shown_gradient`]).
    fn gradient_def(&mut self, g: &GradientPaint, bounds: Rect) -> String {
        if g.gradient.kind == GradientKind::Freeform {
            // Object fills and strokes are images (see `raster_paint`); characters' paints aren't.
            self.warn("freeform gradients on characters are written as linear gradients");
        }
        if g.gradient.kind == GradientKind::Conic {
            // SVG has no conic gradient; object fills and strokes are wedges or images (see
            // `raster_paint`).
            self.warn("conic gradients on characters are written as linear gradients");
        }
        if g.gradient.kind == GradientKind::Diamond {
            // Object fills and strokes are four linear gradients or images (see `raster_paint`).
            self.warn("diamond gradients on characters are written as radial gradients");
        }
        // A gradient that repeats or reflects: one run of its stops over its period, and
        // `spreadMethod` to carry it on past both ends.
        let spread = g.gradient.is_spread();
        let mut geom = g.resolve(bounds);
        if spread {
            // A conic is written as a linear gradient along its vector: its runs lie along it.
            let written = if g.gradient.kind == GradientKind::Conic { GradientKind::Linear } else { g.gradient.kind };
            geom = geom.period(written, g.gradient.repeat_count());
        }
        geom.transform(self.xf, g.gradient.kind);
        if g.gradient.kind != GradientKind::Radial {
            // Only a radial gradient has a focal point (a plug-in's or a file's other kinds can
            // carry one that draws nothing).
            geom.focal = None;
        }
        let (s, e) = (geom.start, geom.end);
        // An off-centre focal point: `fx`/`fy`, in the gradient's own (unsquashed) space.
        let focal = |w: &Self, f: Point| format!(" fx=\"{}\" fy=\"{}\"", w.num(f.x), w.num(f.y));
        let (tag, prefix, attrs) = match g.gradient.kind {
            // A diamond's circle runs through its square's corners.
            GradientKind::Radial | GradientKind::Diamond => {
                let r = (e - s).hypot();
                let r = fmt_num(r, apart_decimals(Point::ZERO, Point::new(r, 0.0), self.decimals));
                let attrs = if (geom.aspect - 1.0).abs() < 1e-9 {
                    let f = geom.focal.map(|f| focal(self, f)).unwrap_or_default();
                    format!(" cx=\"{}\" cy=\"{}\" r=\"{r}\"{f}", self.num(s.x), self.num(s.y))
                } else {
                    let v = e - s;
                    let m = Affine::translate(s.to_vec2()) * Affine::rotate(v.y.atan2(v.x)) * Affine::scale_non_uniform(1.0, geom.aspect);
                    let f = geom.focal.map(|f| focal(self, m.inverse() * f)).unwrap_or_default();
                    format!(" cx=\"0\" cy=\"0\" r=\"{r}\"{f} gradientTransform=\"{}\"", self.matrix(m))
                };
                ("radialGradient", "radial-gradient", attrs)
            }
            GradientKind::Linear | GradientKind::Freeform | GradientKind::Conic | GradientKind::Contour => {
                let decimals = apart_decimals(s, e, self.decimals);
                let [x1, y1, x2, y2] = [s.x, s.y, e.x, e.y].map(|v| fmt_num(v, decimals));
                ("linearGradient", "linear-gradient", format!(" x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\""))
            }
        };
        let attrs = match g.gradient.spread {
            _ if !spread => attrs,
            vectorcraft_color::GradientSpread::Reflect => format!("{attrs} spreadMethod=\"reflect\""),
            _ => format!("{attrs} spreadMethod=\"repeat\""),
        };
        self.note_gradient_colors(&g.gradient);
        let curve = if g.gradient.painted_midpoints().is_straight() { "" } else { " smooth" };
        let shown = shown_with_places(self.doc, &g.gradient, self.canvas_space.in_mask);
        if self.canvas_space.in_mask {
            self.note_mask_mix(&g.gradient);
        } else {
            self.note_mask_mix_of(&g.gradient, shown.is_some());
        }
        let mixes = shown.is_some();
        // Smooth curves and ink mixes need more precision for their added stops.
        let mut decimals = match (curve.is_empty(), mixes) {
            (false, _) => smooth_offset_decimals(&g.gradient.stops),
            (true, true) => 6,
            (true, false) => 4,
        };
        let written = shown.as_ref().map_or(&g.gradient, |(shown, _)| shown);
        let mut expanded: Vec<_> = written.expanded_with_midpoints().collect();
        if let Some((_, places)) = shown {
            mark_midpoints(places, &mut expanded);
            decimals = crate::stop_decimals(|| expanded.iter().map(|s| f64::from(s.0)), decimals, 9);
        }
        let own: HashSet<u32> = g.gradient.stops.iter().map(|s| s.offset.to_bits()).collect();
        let along = |offset: f32, mid: Option<f32>| if mid.is_some() { !curve.is_empty() } else { mixes && !own.contains(&offset.to_bits()) };
        let places: Vec<(String, bool)> =
            expanded.iter().map(|(offset, .., mid)| (fmt_num(f64::from(*offset), decimals), along(*offset, *mid))).collect();
        let stops: Vec<String> = expanded
            .iter()
            .zip(&places)
            .zip(written_stops(&places))
            .filter(|(_, written)| *written)
            .map(|(((_, c, o, mid), (offset, _)), _)| {
                let op = if *o < 1.0 { format!(" stop-opacity=\"{}\"", fmt_num(f64::from(*o), 3)) } else { String::new() };
                let mid = mid.map(|m| format!(" data-vc-midpoint=\"{}{curve}\"", fmt_num(f64::from(m), 4))).unwrap_or_default();
                format!("<stop offset=\"{offset}\" stop-color=\"{}\"{op}{mid}/>", c.to_hex())
            })
            .collect();
        let key = format!("{tag}{attrs}{}", stops.concat());
        if let Some(id) = self.gradients.get(&key) {
            return id.clone();
        }
        let id = match &g.swatch {
            Some(name) => self.unique_id(&sanitize_id(name)),
            None => self.fresh_id(prefix),
        };
        self.gradients.insert(key, id.clone());
        self.def(1, &format!("<{tag} id=\"{id}\"{attrs} gradientUnits=\"userSpaceOnUse\">"));
        for stop in &stops {
            self.def(2, stop);
        }
        self.def(1, &format!("</{tag}>"));
        id
    }

    pub(super) fn fill_props(&mut self, f: &FillLayer, rule: FillRule, bounds: Option<Rect>, p: &mut Props) {
        self.note_sources(&f.paint, &f.source_inks);
        let (paint, opacity) = self.paint_at_opacity(&f.paint, bounds, f.opacity);
        p.push(("fill", paint));
        if opacity < 1.0 {
            p.push(("fill-opacity", fmt_num(f64::from(opacity), 3)));
        }
        if rule == FillRule::EvenOdd {
            p.push(("fill-rule", "evenodd".into()));
        }
    }

    pub(super) fn stroke_props(&mut self, s: &StrokeLayer, width: f64, bounds: Option<Rect>, p: &mut Props) {
        self.note_sources(&s.paint, &s.source_inks);
        let (paint, opacity) = self.paint_at_opacity(&s.paint, bounds, s.opacity);
        p.push(("stroke", paint));
        if opacity < 1.0 {
            p.push(("stroke-opacity", fmt_num(f64::from(opacity), 3)));
        }
        if (width - 1.0).abs() > 1e-9 {
            p.push(("stroke-width", self.num(width)));
        }
        match s.cap {
            LineCap::Butt => {}
            LineCap::Round => p.push(("stroke-linecap", "round".into())),
            LineCap::Square => p.push(("stroke-linecap", "square".into())),
        }
        match s.join {
            LineJoin::Miter => {
                if (s.miter_limit - 4.0).abs() > 1e-9 {
                    p.push(("stroke-miterlimit", self.num(s.miter_limit)));
                }
            }
            LineJoin::Round => p.push(("stroke-linejoin", "round".into())),
            LineJoin::Bevel => p.push(("stroke-linejoin", "bevel".into())),
        }
        if let Some(d) = &s.dash
            && d.is_drawn()
        {
            p.push(("stroke-dasharray", d.pattern.iter().map(|v| self.num(*v)).collect::<Vec<_>>().join(" ")));
            if d.offset != 0.0 {
                p.push(("stroke-dashoffset", self.num(d.offset)));
            }
        }
    }

    /// The placement used to outline a stroke before mapping it back to writer space.
    pub(super) fn stroke_plan_xf(&self) -> Affine {
        match self.stroke_space {
            StrokeSpace::Placed => self.stroke_instance_xf,
            StrokeSpace::Text => Affine::IDENTITY,
        }
    }

    /// How stroke `st` is written (`bp`: the shape in document space, built on first use from
    /// `paths`, with fill rule `rule`): its brush art, or a plain stroke or filled outlines matching the canvas.
    pub(super) fn stroke_plan(
        &mut self,
        st: &StrokeLayer,
        original: &StrokeLayer,
        bp: &mut Option<BezPath>,
        paths: &[&PathData],
        rule: FillRule,
    ) -> StrokePlan {
        // A plain stroke needs its shape only when the outlines leave out the inner lobes of tight
        // turns, which a plain stroke would paint.
        if stroke::is_plain(st) && !stroke::trims_inner_lobes() {
            return StrokePlan::Written { stroke: stroke::for_writer(&BezPath::new(), rule, st), placed: None };
        }
        let bp = bp.get_or_insert_with(|| doc_path(paths));
        let doc = self.doc;
        match self.brushes.stroke(doc, st) {
            Some(b) => StrokePlan::Brush { art: self.brush_effects.bake(doc, vectorcraft_brush::stroke_pieces(doc, &b, bp, st)) },
            None => self.outline_plan(st, original, bp, rule),
        }
    }

    fn outline_plan(&mut self, st: &StrokeLayer, original: &StrokeLayer, bp: &BezPath, rule: FillRule) -> StrokePlan {
        // Place the centerline before testing for lobes. Map outlines back for paint and clips.
        let xf = self.stroke_plan_xf();
        if stroke::trims_inner_lobes() && !preserves_stroke_width(xf) {
            if vectorcraft_doc::node::flattens(xf) || !xf.inverse().is_finite() {
                if stroke::loses_inner_lobe(bp, st) || (xf.is_finite() && stroke::loses_inner_lobe(&(xf * bp), original)) {
                    self.warn("Stroke trimming was skipped under a nearly flat transform.");
                }
                let written = stroke::with_trim_inner_lobes(false, || stroke::for_writer(bp, rule, st));
                return StrokePlan::Written { stroke: written, placed: None };
            }
            let placed = xf * bp;
            // The placed centerline determines which side each original profile width goes on.
            if stroke::loses_inner_lobe(&placed, original) || stroke::loses_inner_lobe(bp, st) {
                let mut stroke = stroke::for_writer(&placed, rule, original);
                if let WrittenShape::Fill(outlines) = &mut stroke.shape {
                    let local = xf.inverse();
                    for outline in outlines {
                        outline.apply_affine(local);
                    }
                }
                return StrokePlan::Written { stroke, placed: Some(placed) };
            }
        }
        StrokePlan::Written { stroke: stroke::for_writer(bp, rule, st), placed: None }
    }

    /// The `clip-path` (inside) or `mask` (outside) attribute that keeps an aligned stroke on its
    /// side of `shape` (document space), whose path data is `d`; `reach` (document space) is what
    /// the stroke covers.
    pub(super) fn side_attr(&mut self, side: StrokeAlign, (shape, d): (&BezPath, &str), rule: FillRule, reach: Rect) -> String {
        match side {
            StrokeAlign::Center => String::new(),
            StrokeAlign::Inside => {
                let cid = self.clip_path_id();
                let r = if rule == FillRule::EvenOdd { " clip-rule=\"evenodd\"" } else { "" };
                self.def(1, &format!("<clipPath id=\"{cid}\">"));
                self.def(2, &format!("<path d=\"{d}\"{r}/>"));
                self.def(1, "</clipPath>");
                format!(" clip-path=\"url(#{cid})\"")
            }
            StrokeAlign::Outside if self.tiny() => {
                // No masks: clipped by everything around the shape instead.
                self.fine_clips += 1;
                let stretch = self.around_stretch * max_stretch(self.xf);
                let (shape, exact) = stroke::even_odd_shape(shape, rule, stretch);
                if !exact {
                    self.warn(stroke::OUTSIDE_CLIP_INEXACT);
                }
                let d = match shape {
                    Cow::Borrowed(_) => Cow::Borrowed(d),
                    Cow::Owned(united) => Cow::Owned(self.path_d(&PathData::from_bezpath(&united), self.xf)),
                };
                let cid = self.clip_path_id();
                let b = self.xf.transform_rect_bbox(reach).inflate(1.0, 1.0);
                let (x0, y0, x1, y1) = (self.num(b.x0), self.num(b.y0), self.num(b.x1), self.num(b.y1));
                self.def(1, &format!("<clipPath id=\"{cid}\">"));
                self.def(2, &format!("<path d=\"M{x0} {y0} H{x1} V{y1} H{x0} Z {d}\" clip-rule=\"evenodd\"/>"));
                self.def(1, "</clipPath>");
                format!(" clip-path=\"url(#{cid})\"")
            }
            StrokeAlign::Outside => {
                let mid = self.fresh_id("mask");
                let b = self.xf.transform_rect_bbox(reach).inflate(1.0, 1.0);
                let (x, y, w, h) = (self.num(b.x0), self.num(b.y0), self.num(b.width()), self.num(b.height()));
                let fr = if rule == FillRule::EvenOdd { " fill-rule=\"evenodd\"" } else { "" };
                self.def(1, &format!("<mask id=\"{mid}\" {MASK} x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\">"));
                self.def(2, &format!("<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" fill=\"#fff\"/>"));
                self.def(2, &format!("<path d=\"{d}\" fill=\"#000\"{fr}/>"));
                self.def(1, "</mask>");
                format!(" mask=\"url(#{mid})\"")
            }
        }
    }

    /// The `href` of image bytes `b`: a `data:` URI, or with [`ImageMode::Link`] a file written
    /// next to the SVG, named after the bytes (image keys such as "raster-1" repeat across
    /// documents).
    pub(super) fn blob_href(&mut self, b: &ImageBlob) -> String {
        if self.opts.images != ImageMode::Link {
            return format!("data:{};base64,{}", b.mime, base64_encode(&b.bytes));
        }
        let name = format!("{}.{}", b.content_key(), image_ext(&b.mime));
        if self.linked_names.insert(name.clone()) {
            self.linked.push(LinkedImage { name: name.clone(), bytes: b.bytes.clone() });
        }
        name
    }

    /// The `href` of `b`, an image made for the art (a gradient drawn as pixels for one placement, a
    /// colorized image, a bitmap glyph). A new file written next to the SVG for it counts toward the
    /// limit on copied symbol art; a `data:` URI counts when it is drawn ([`Self::image_tag`]).
    pub(super) fn made_href(&mut self, b: &ImageBlob) -> String {
        let files = self.linked.len();
        let href = self.blob_href(b);
        if self.linked.len() > files {
            self.images.made += b.bytes.len();
        }
        href
    }

    /// A gradient `g` painted over `bounds` (the space [`Self::xf`] maps into user space) that is
    /// drawn as pixels ([`GradientPaint::draws_as_pixels`]) when it paints a fill (`fill`) or a
    /// stroke: an `<image>` over its painted box and over `area` (a stroke's outline, whose miters,
    /// caps and arrowheads can reach past the box), clipped to `clip` (outlines in user space
    /// filled by `rule`), in a group with `props` and the `side` attribute. A freeform gradient's PNG
    /// uses a grid based on its drawn size ([`Self::canvas_placement`]), at least as fine as at the
    /// gradient's own size and at the size the art around it, such as enlarged type, gives it
    /// ([`Self::drawn_axis_scales`]). The canvas's sampling grid sets the colors that extend past the box
    /// ([`freeform_pixels`]). A linear, radial, conic or diamond gradient is sampled at the
    /// document's raster effects resolution (at most [`MAX_GRADIENT_PX`] a side), with dither's
    /// noise on a fill and the inks of a CMYK document mixed as on the canvas
    /// ([`Self::sampled_gradient`]).
    /// Art that the page shows enlarged ([`Self::page_placement`]) is sampled for its size there, so a
    /// cell of dither's noise is one pixel at the raster effects resolution on the page. The noise
    /// can be finer in symbols that share definitions sampled at powers of two. An empty box produces no image.
    ///
    /// A conic gradient (SVG has none) with opaque stops that isn't drawn as pixels is written as
    /// [`CONIC_WEDGES`] solid wedges around its center in the same clip group instead, each
    /// running on to the seam under the next ([`vectorcraft_color::GradientGeom::conic_wedges`]):
    /// vector art with a sharp seam. With translucent stops, where wedges drawn over each other
    /// would add up their opacity, it is an image.
    ///
    /// A diamond gradient (SVG has none) with opaque stops that isn't drawn as pixels is written
    /// as four linear gradients in the same clip group, one for each quadrant of its frame and
    /// equal to the diamond there, overlapping so no hairline shows between them
    /// ([`vectorcraft_color::GradientGeom::diamond_quadrants`]). With translucent stops, where
    /// the overlaps would add up their opacity, or without an extent, it is an image.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn raster_paint(
        &mut self,
        g: &GradientPaint,
        bounds: Rect,
        area: Rect,
        clip: &[String],
        rule: FillRule,
        props: &Props,
        side: &str,
        fill: bool,
    ) {
        let Some(b) = vectorcraft_color::freeform::painted_box(bounds) else { return };
        let freeform = g.gradient.kind == GradientKind::Freeform;
        // The box the paint covers: the painted box, and a stroke's outline, which reaches past it
        // with an outside stroke's outer band, miters, caps and arrowheads.
        let mut cover = Some(b.union(area.abs())).filter(|r| r.is_finite()).unwrap_or(b);
        let conic = g.gradient.kind == GradientKind::Conic;
        let opaque = g.gradient.stops.iter().all(|s| s.opacity >= 1.0);
        let wedges = conic && !g.draws_as_pixels(fill) && opaque;
        let quadrants = (g.gradient.kind == GradientKind::Diamond && !g.draws_as_pixels(fill) && opaque)
            .then(|| g.resolve(bounds).diamond_quadrants(cover))
            .flatten();
        let href = if wedges {
            self.warn("conic gradients are written as solid wedges clipped to their shapes");
            None
        } else if quadrants.is_some() {
            self.warn("diamond gradients are written as four linear gradients clipped to their shapes");
            None
        } else {
            let (rgba, cols, rows, mask_dependent) = if freeform {
                let points = g.freeform_on(b);
                // A CMYK document draws its art in inks, but not in a mask. CMYK points show the same in
                // both on the painted box; past it, the cells at its edge mix in inks or in screen colors.
                let mask_dependent =
                    self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk && (points.shared_model() != Some(Model::Cmyk) || cover != b);
                let in_inks = mask_dependent && !self.canvas_space.in_mask;
                let least = self.drawn_axis_scales();
                let (rgba, cols, rows, covered) = freeform_pixels(&points, b, cover, self.canvas_placement(), least, in_inks);
                cover = covered;
                (rgba, cols, rows, mask_dependent)
            } else {
                let k = self.doc.raster_effects_ppi / 72.0;
                let along = |len: f64, scale: f64| (len * k * scale.max(1.0)).ceil().clamp(1.0, MAX_GRADIENT_PX) as u16;
                let (own, on_page) = (self.drawn_axis_scales(), axis_scales(self.page_placement()));
                let [across, down] = [own[0].max(on_page[0]), own[1].max(on_page[1])];
                let (cols, rows) = (along(cover.width(), across), along(cover.height(), down));
                let shown = self.sampled_gradient(g);
                (shown.pixels(b, cover, cols, rows, fill, &Color::to_rgb).flatten().collect(), cols, rows, false)
            };
            let Ok(img) = craft_image_codecs::Image::from_raw(
                u32::from(cols),
                u32::from(rows),
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U8,
                rgba,
            ) else {
                return;
            };
            let Ok(png) = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()) else {
                return;
            };
            self.canvas_space.mask_images += usize::from(mask_dependent);
            self.warn(if freeform {
                "freeform gradients are written as images clipped to their shapes"
            } else if conic {
                "conic gradients with translucent stops, dither or a method other than Classic are written as images clipped to their shapes"
            } else if g.gradient.kind == GradientKind::Diamond {
                "diamond gradients with translucent stops, dither, a method other than Classic or no extent are written as images clipped to their shapes"
            } else {
                "linear and radial gradients drawn as pixels are written as images clipped to their shapes"
            });
            Some(self.made_href(&ImageBlob::new("image/png", png)))
        };
        // Written as an image or as wedges: the gradient's colors reach the file in sRGB.
        self.note_gradient_paint(g);
        let cid = self.clip_path_id();
        let r = if rule == FillRule::EvenOdd { " clip-rule=\"evenodd\"" } else { "" };
        self.def(1, &format!("<clipPath id=\"{cid}\">"));
        for d in clip {
            self.def(2, &format!("<path d=\"{d}\"{r}/>"));
        }
        self.def(1, "</clipPath>");
        let a = self.attrs(props);
        let nested = !side.is_empty();
        if nested {
            self.line(&format!("<g{a}{side}>"));
            self.depth += 1;
            self.line(&format!("<g clip-path=\"url(#{cid})\">"));
        } else {
            self.line(&format!("<g clip-path=\"url(#{cid})\"{a}>"));
        }
        self.depth += 1;
        match href {
            Some(href) => {
                let [x, y, w, h, tr] = self.image_rect(cover);
                let ImageTag { name, size, aspect, href } = self.image_tag(href, &w, &h);
                self.line(&format!("<{name} x=\"{x}\" y=\"{y}\"{size}{tr}{aspect} xlink:href=\"{href}\"/>"));
            }
            None => match quadrants {
                Some(quadrants) => {
                    let gradient = vectorcraft_color::Gradient { kind: GradientKind::Linear, ..g.gradient.clone() };
                    for (pts, geom) in quadrants {
                        // Not named after the swatch: four defs, none of them the swatch's gradient.
                        let linear = GradientPaint { gradient: gradient.clone(), geom: Some(geom), swatch: None, ..g.clone() };
                        let id = self.gradient_def(&linear, b);
                        let d = self.path_d(&PathData::single(craft_geom::SubPath::polyline(&pts, true)), self.xf);
                        self.line(&format!("<path d=\"{d}\" fill=\"url(#{id})\"/>"));
                    }
                }
                None => {
                    let shown = self.sampled_gradient(g);
                    let (sample, spread) = (shown.gradient.sampler(), g.gradient.spreader());
                    for (pts, t) in g.resolve(bounds).conic_wedges(cover, g.gradient.conic_wedge_count(CONIC_WEDGES), true) {
                        let d = self.path_d(&PathData::single(craft_geom::SubPath::polyline(&pts, true)), self.xf);
                        self.line(&format!("<path d=\"{d}\" fill=\"{}\"/>", sample(spread(t) as f32).0.to_hex()));
                    }
                }
            },
        }
        self.depth -= 1;
        self.line("</g>");
        if nested {
            self.depth -= 1;
            self.line("</g>");
        }
    }

    pub(super) fn contour_image(&mut self, g: &GradientPaint, path: &BezPath, rule: FillRule, props: &Props, fill: bool) {
        if g.has_only_transparent_stops() {
            if self.filter_context.check_clear_bounds() && !path.elements().is_empty() {
                let outline = PathData::from_bezpath(path);
                // Use the filled region's bounds when we can measure it within the sampling
                // limit. Otherwise keep the same path geometry as the first-stop fallback.
                if vectorcraft_effects::contour::ContourRaster::can_sample(path)
                    && let Some(contour) = g.contour().filter(|c| c.valid())
                    && let Ok(region) = craft_pathops::try_normalize(&outline, rule)
                {
                    if let Some(shape) = region.bounds().filter(|s| s.width() > 0.0 && s.height() > 0.0) {
                        self.clear_contour_bounds(region_box(contour, shape, &region));
                    }
                } else {
                    self.clear_contour_path(&outline, rule);
                }
            }
            return;
        }
        if self.write_contour_image(g, path, rule == FillRule::EvenOdd, props, fill).is_some() {
            return;
        }
        let Some(stop) = g.gradient.stops.first() else {
            self.warn("a contour gradient could not be rasterized and was left out");
            return;
        };
        self.warn("a contour gradient could not be rasterized and uses its first color stop");
        let paint = Paint::Solid { color: stop.color, swatch: stop.swatch.clone(), tint: stop.tint };
        let mut props = props.clone();
        props.push(("fill", self.paint(&paint, None)));
        props.push(("fill-opacity", fmt_num(f64::from(stop.opacity), 3)));
        if rule == FillRule::EvenOdd {
            props.push(("fill-rule", "evenodd".into()));
        }
        let attrs = self.attrs(&props);
        let d = self.path_d(&PathData::from_bezpath(path), self.xf);
        self.line(&format!("<path d=\"{d}\"{attrs}/>"));
    }

    /// A live filter can generate output from clear input and use its bounding box for units.
    /// Keep the bounds of a skipped contour image as transparent geometry.
    fn clear_contour_bounds(&mut self, bounds: Rect) {
        if !bounds.is_finite() {
            return;
        }
        self.filter_context.note_filter_dependent_art();
        if self.filter_context.active {
            let [x, y, w, h, tr] = self.image_rect(bounds);
            let attrs = self.attrs(&vec![("fill-opacity", "0".into())]);
            self.line(&format!("<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"{tr}{attrs} pointer-events=\"none\"/>"));
        }
    }

    fn clear_contour_path(&mut self, path: &PathData, rule: FillRule) {
        self.filter_context.note_filter_dependent_art();
        if !self.filter_context.active {
            return;
        }
        let d = self.path_d(path, self.xf);
        let mut props = vec![("fill-opacity", "0".into())];
        if rule == FillRule::EvenOdd {
            props.push(("fill-rule", "evenodd".into()));
        }
        let attrs = self.attrs(&props);
        self.line(&format!("<path d=\"{d}\"{attrs} pointer-events=\"none\"/>"));
    }

    /// The values of the `x`, `y`, `width` and `height` of a gradient's image over `bounds`, and its
    /// `transform` attribute (nothing for the identity). Where [`Self::xf`] enlarges the image, its
    /// place and size take more decimals.
    fn image_rect(&self, bounds: Rect) -> [String; 5] {
        let tr = if self.xf == Affine::IDENTITY { String::new() } else { format!(" transform=\"{}\"", self.matrix(self.xf)) };
        let extra = if self.drawn_scale() > 1.0 { extra_decimals(self.xf) } else { 0 };
        let decimals = self.decimals.saturating_add(extra);
        let [x, y, w, h] = [bounds.x0, bounds.y0, bounds.width(), bounds.height()].map(|v| fmt_num(v, decimals));
        [x, y, w, h, tr]
    }

    /// How many times its own size the art being painted is drawn at, at most in any direction:
    /// through [`Self::xf`] and the transform of the group type is written in.
    fn drawn_scale(&self) -> f64 {
        near_one(vectorcraft_doc::image_quad::max_stretch(self.group_xf * self.xf))
    }

    /// [`Self::drawn_scale`] of lengths along x and along y.
    fn drawn_axis_scales(&self) -> [f64; 2] {
        axis_scales(self.group_xf * self.xf)
    }

    /// How the canvas places the art being painted, whose freeform gradient is sampled for that size:
    /// through the pattern tiles, type and symbol instances around it, and the size the canvas draws a
    /// tile at. The definition the art is in then depends on that size.
    fn canvas_placement(&mut self) -> Affine {
        self.canvas_space.images.canvas += 1;
        self.canvas_space.place.drawn * self.canvas_space.place.page * self.outer_xf * self.xf
    }

    /// How the page shows the art being painted, whose gradient of another kind is sampled for that
    /// size, through all that is around it. The definition the art is in then depends on that size.
    fn page_placement(&mut self) -> Affine {
        self.canvas_space.images.page += 1;
        self.canvas_space.place.page * self.outer_xf * self.xf
    }

    /// Writes a contour image at the outline's own density or at the higher page density for
    /// enlarged art. Empty outlines paint nothing. If sampling at page density fails, retries at
    /// the outline's own density.
    fn write_contour_image(&mut self, g: &GradientPaint, path: &BezPath, even_odd: bool, props: &Props, fill: bool) -> Option<()> {
        use vectorcraft_effects::contour::ContourRaster;
        if path.elements().is_empty() {
            return Some(());
        }
        if !ContourRaster::can_sample(path) {
            return None;
        }
        let own = self.drawn_scale();
        let on_page = near_one(max_stretch(self.page_placement()));
        let shown = self.sampled_gradient(g);
        // An outline can have too many parts to measure at the page's size and not at its own.
        let at = |scale: f64| {
            let density = scale * self.doc.raster_effects_ppi / 72.0;
            ContourRaster::new(&shown, path, even_odd, density, fill, &Color::to_rgb).ok()
        };
        let enlarged = (on_page > own).then_some(on_page);
        let on_page = enlarged.and_then(at);
        let falls_back = enlarged.is_some() && on_page.is_none();
        let Some(raster) = on_page.or_else(|| at(own))? else {
            return Some(());
        };
        if !raster.has_visible_samples {
            self.clear_contour_bounds(raster.bounds);
            return Some(());
        }
        let png = craft_image_codecs::Image::from_raw(
            raster.width.into(),
            raster.height.into(),
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            raster.rgba,
        )
        .ok()
        .and_then(|img| craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok())?;
        self.warn("contour gradients are exported as raster images");
        if raster.is_reduced || falls_back {
            self.warn(ContourRaster::REDUCED_WARNING);
        }
        self.note_gradient_paint(g);
        let href = self.made_href(&ImageBlob::new("image/png", png));
        let [x, y, w, h, tr] = self.image_rect(raster.bounds);
        let ImageTag { name, size, aspect, href } = self.image_tag(href, &w, &h);
        let attrs = self.attrs(props);
        self.line(&format!("<{name} x=\"{x}\" y=\"{y}\"{size}{tr}{attrs}{aspect} xlink:href=\"{href}\"/>"));
        Some(())
    }

    /// Raster effects (drop shadow, glows, Gaussian blur, feather) as SVG filters: one `<g filter>`
    /// per effect, the first effect innermost (the reference app's stacking order). A drop shadow
    /// with Darkness can use a live filter for a uniform RGB source. Other source colors and
    /// gradients require rendered-effect preparation by the caller to preserve their appearance.
    /// Photoshop-style
    /// filters have no SVG equivalent: they are left out with a warning (exports from the app turn
    /// such objects into images first). An SVG filter (Effect › SVG Filters) that is the last
    /// effect is written as its own `<filter>` element; elsewhere in the stack it is left out
    /// like them. `isolated`: `n` has nothing below it ([`Writer::wrapped`]), and `on_import`: it does
    /// once the file is imported ([`Writer::blends_on_import`]).
    pub(super) fn filtered(&mut self, n: &Node, isolated: bool, on_import: bool) {
        let mut inner = n.clone();
        // The Transform effects left keep the reference points they have with the raster effects.
        vectorcraft_effects::pin_transforms(&mut inner);
        inner.appearance.effects.retain(|e| !vectorcraft_effects::is_raster(&e.id));
        // An SVG filter's user-space coordinates are the document's from the effect's origin: the
        // object is written in them, in a group that moves it where the rest of the art goes. A
        // user space that is scaled or turned ([`turned_filter_space`]) is the group's own: the
        // object is written as it is in a group inside the filter that maps it back
        // ([`Self::open_filters`]), so its strokes keep their widths.
        let (xf, outer_xf, decimals) = (self.xf, self.outer_xf, self.decimals);
        let live = live_svg_filter(&n.appearance.effects);
        let turned = self.turned_filter_space(live.as_ref());
        let origin = live.filter(|_| turned.is_none()).map(|f| Affine::translate(f.origin()));
        let moved = origin.is_some_and(|o| xf * o != Affine::IDENTITY);
        if let Some(o) = origin.filter(|_| moved) {
            self.line(&format!("<g transform=\"{}\">", self.matrix(xf * o)));
            self.depth += 1;
            self.xf = o.inverse();
            self.outer_xf = outer_xf * xf * o;
            let finer = self.placed_decimals(self.outer_xf);
            let lookup = &self.symbol_lookup;
            if finer > decimals && !self.opts.editor_markers && holds_warp_pieces(self.doc, &|name: &str| lookup.symbol(name), vec![n]) {
                self.decimals = finer;
            }
        }
        if let Some(space) = turned {
            self.line(&format!("<g transform=\"{}\">", exact_matrix(space)));
            self.depth += 1;
        }
        // The object's opacity and blend mode apply to it with its effects: SVG applies those of an
        // element after its filter, so they go on the outermost filter's group. Without one they
        // stay on the object.
        let mut fade = Some(css::transparency(n).into_iter().filter(|(k, _)| matches!(*k, "opacity" | "mix-blend-mode")).collect());
        let mixes = self.wrapper_mixes(n);
        let (opened, live_filter_written) = self.open_filters(n, None, &mut fade, mixes);
        if fade.is_none() {
            inner.opacity = 1.0;
            inner.blend = BlendMode::Normal;
        }
        let isolates = opened.iter().any(|group| group.isolates);
        if isolates {
            self.warn_lost_blends(n, isolated);
        }
        let enclosing_filter = live_filter_written
            .then(|| std::mem::replace(&mut self.filter_context, super::FilterContext { active: true, symbol_depends_on_filter: None }));
        (self.wrapped, self.blends_on_import) = (isolated || isolates, isolates || on_import);
        self.node_body(&inner);
        if let Some(context) = enclosing_filter {
            self.filter_context = context;
        }
        self.close_effects(opened);
        if moved || turned.is_some() {
            (self.xf, self.outer_xf, self.decimals) = (xf, outer_xf, decimals);
            self.depth -= 1;
            self.line("</g>");
        }
    }

    /// The group transform that holds a live SVG filter `live` ([`live_svg_filter`]) whose user
    /// space is scaled or turned (not only moved, [`vectorcraft_effects::svg_filter::SvgFilterFx::moves_only`]): the filter's user
    /// space in the output's. `None` for other filters and in SVG Tiny, which writes no filters.
    fn turned_filter_space(&self, live: Option<&vectorcraft_effects::svg_filter::SvgFilterFx>) -> Option<Affine> {
        live.filter(|f| !f.moves_only() && !self.tiny()).map(|f| self.xf * f.to_doc())
    }

    /// Open one `<g filter>` per visible raster effect of `n`, or of its fill or stroke `item`,
    /// outermost last effect, or the groups of an effect that starts at the outline of `n`
    /// ([`Self::open_outlined`]). The outermost one takes `fade`, the opacity and blend mode of `n` or
    /// the blend mode of `item` ([`Self::open_effect`]); it is left when no effect is written. Each has
    /// the attribute `mixes` ([`Self::wrapper_mixes`]). Returns the groups to close
    /// ([`Self::close_effects`]) and whether a live SVG filter was written.
    pub(super) fn open_filters(
        &mut self,
        n: &Node,
        item: Option<&AppearanceItem>,
        fade: &mut Option<Props>,
        mixes: &str,
    ) -> (Vec<EffectGroup>, bool) {
        use vectorcraft_effects::RasterFx;
        let effects = item.map_or(n.appearance.effects.as_slice(), |i| i.effects().as_slice());
        let fx = vectorcraft_effects::raster_effects_of(effects, n.id.0);
        if self.tiny() {
            if !fx.is_empty() {
                self.warn("SVG Tiny 1.2 has no filters: shadows, glows, blurs and feathers are left out");
            }
            return (vec![], false);
        }
        let bounds = self.filtered_bounds(n, effects);
        // An Outer Glow's silhouette grows by a quarter of a pixel of the document's raster grid first.
        let grow = 18.0 / self.doc.raster_ppi();
        let reach: f64 =
            fx.iter().map(|f| f.outset(bounds.unwrap_or_default()) + if matches!(f, RasterFx::OuterGlow { .. }) { grow } else { 0.0 }).sum::<f64>()
                + 2.0;
        let region = bounds.map(|b| self.xf.transform_rect_bbox(b).inflate(reach, reach));
        // Those of a fill or stroke follow what it paints, as on the canvas.
        let silhouette = if item.is_none() { self.silhouette(n, &fx) } else { None };
        let mut opened = vec![];
        let mut live_filter_written = false;
        // An SVG filter that is the object's last effect is written as it is ([`Self::filtered`]).
        let whole = item.is_none();
        let live = if whole { live_svg_filter(effects) } else { None };
        let turned = self.turned_filter_space(live.as_ref());
        for (k, f) in fx.iter().enumerate().rev() {
            if let RasterFx::Pixel(vectorcraft_effects::PixelFx::Svg(sf)) = f
                && live.is_some()
                && k + 1 == fx.len()
            {
                let fid = self.fresh_id("filter");
                // Only a region given against the object's box reads the box.
                let user_box = if sf.measured() { self.live_filter_box(n, sf) } else { Rect::ZERO };
                let viewer_box = if sf.measured() { self.viewer_box(n, sf) } else { None };
                let def = sf.written_xml_on(user_box, viewer_box).and_then(|xml| vectorcraft_effects::svg_filter::with_id(&xml, &fid));
                if let Some(def) = &def {
                    self.def(1, def);
                    self.open_effect(n, &format!(" filter=\"url(#{fid})\""), fade.take(), mixes);
                    live_filter_written = true;
                    opened.push(EffectGroup::isolated());
                }
                // Inside the group of a turned user space ([`Self::filtered`]), the object and its
                // other effects are written as they are, in a group that maps them back to it.
                if let Some(space) = turned {
                    self.line(&format!("<g transform=\"{}\">", exact_matrix(space.inverse())));
                    self.depth += 1;
                    opened.push(EffectGroup::default());
                }
                if def.is_some() {
                    continue;
                }
            }
            if matches!(f, RasterFx::Pixel(_) | RasterFx::Rasterize(_)) {
                self.warn("SVG has no pixel effects such as Radial Blur, Smart Blur or Unsharp Mask: they are left out");
                continue;
            }
            if matches!(f, RasterFx::DropShadow { darkness: Some(_), .. }) {
                let mut paints = n.appearance.items.iter().filter(|i| vectorcraft_effects::paints(i));
                let uniform = paints.next().is_some_and(|i| {
                    matches!(i.paint(), vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, swatch: None, .. })
                }) && paints.next().is_none();
                if self.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk
                    || !vectorcraft_color::cms::active().rgb_is_srgb()
                    || !uniform
                    || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                {
                    self.warn("Some Darkness shadows require rendered images to preserve source colors, profiles and gradients");
                }
            }
            if let Some((shape, region)) = silhouette.as_ref().zip(region)
                && let Some(groups) = self.open_outlined(n, ListedFx { fx: &fx, at: k }, shape, region, fade, mixes)
            {
                opened.extend(groups);
                continue;
            }
            let fid = self.fresh_id("filter");
            let around = blur_room(f);
            let region_attr =
                region.map(|r| format!(" filterUnits=\"userSpaceOnUse\"{}", self.rect_attrs(r.inflate(around, around)))).unwrap_or_default();
            let flood = match f {
                RasterFx::DropShadow { color, opacity, darkness: None, .. }
                | RasterFx::OuterGlow { color, opacity, .. }
                | RasterFx::InnerGlow { color, opacity, .. } => {
                    format!("<feFlood flood-color=\"{}\" flood-opacity=\"{}\"/>", self.hex(color, None), fmt_num(f64::from(*opacity), 3))
                }
                _ => String::new(),
            };
            let gain = match f {
                RasterFx::InnerGlow { .. } => self.glow_gain(n, item, fx.get(..k).unwrap_or_default()).map(|gain| fmt_num(gain, 6)),
                _ => None,
            };
            let gain_attr = gain.as_ref().map(|gain| format!(" {}=\"{gain}\"", crate::import::GLOW_GAIN)).unwrap_or_default();
            let body = match f {
                // Subtract in sRGB before blur, preserving coverage and separate opacity.
                RasterFx::DropShadow { opacity, dx, dy, blur, darkness: Some(darkness), .. } => format!(
                    "<feComponentTransfer in=\"SourceGraphic\"><feFuncR type=\"linear\" slope=\"1\" intercept=\"{offset}\"/><feFuncG type=\"linear\" slope=\"1\" intercept=\"{offset}\"/><feFuncB type=\"linear\" slope=\"1\" intercept=\"{offset}\"/></feComponentTransfer><feGaussianBlur stdDeviation=\"{}\"/><feOffset dx=\"{}\" dy=\"{}\"/><feComponentTransfer result=\"paint\"><feFuncA type=\"linear\" slope=\"{}\"/></feComponentTransfer><feMerge><feMergeNode in=\"paint\"/><feMergeNode in=\"SourceGraphic\"/></feMerge>",
                    sd(*blur),
                    self.num(*dx),
                    self.num(*dy),
                    fmt_num(*opacity as f64, 3),
                    offset = fmt_num(-f64::from(*darkness), 4)
                ),
                RasterFx::DropShadow { dx, dy, blur, .. } => format!(
                    "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{}\"/><feOffset dx=\"{}\" dy=\"{}\" result=\"shadow\"/>{flood}<feComposite in2=\"shadow\" operator=\"in\" result=\"paint\"/><feMerge><feMergeNode in=\"paint\"/><feMergeNode in=\"SourceGraphic\"/></feMerge>",
                    sd(*blur),
                    self.num(*dx),
                    self.num(*dy)
                ),
                // The glow blurs a solid silhouette (alpha × 255 makes any alpha full) grown by a quarter raster pixel.
                RasterFx::OuterGlow { blur, .. } => format!(
                    "<feComponentTransfer in=\"SourceAlpha\"><feFuncA type=\"linear\" slope=\"255\"/></feComponentTransfer><feMorphology operator=\"dilate\" radius=\"{}\"/><feGaussianBlur stdDeviation=\"{}\" result=\"glow\"/>{flood}<feComposite in2=\"glow\" operator=\"in\" result=\"paint\"/><feMerge><feMergeNode in=\"paint\"/><feMergeNode in=\"SourceGraphic\"/></feMerge>",
                    fmt_num(grow, 3),
                    sd(*blur)
                ),
                RasterFx::InnerGlow { mode, blur, center, .. } => inner_glow_filter(*blur, *center, &flood, gain.as_deref(), *mode),
                RasterFx::Feather { radius, wide: true } => wide_feather_filter(*radius),
                RasterFx::Feather { radius, .. } => {
                    let painted = filters_paint_silhouette(fx.get(..k).unwrap_or_default());
                    feather_filter(*radius, !painted && self.filter_input_holds(n, item, |f| blurs(f) || has_halo(f)))
                }
                RasterFx::GaussianBlur { radius, linear } => blur_filter(*radius, *linear),
                RasterFx::Pixel(_) | RasterFx::Rasterize(_) => continue,
            };
            // A shadow's or glow's other blend mode is recorded for import. The filter of a shadow or an Outer
            // Glow composites normally, as what it would blend with is below the object.
            let mode = match f {
                RasterFx::DropShadow { mode, .. } | RasterFx::OuterGlow { mode, .. } | RasterFx::InnerGlow { mode, .. }
                    if *mode != BlendMode::Normal =>
                {
                    format!(" {}=\"{}\"", crate::import::BLEND, blend_css(*mode))
                }
                _ => String::new(),
            };
            self.def(1, &format!("<filter id=\"{fid}\"{region_attr}{mode}{gain_attr} color-interpolation-filters=\"sRGB\">{body}</filter>"));
            self.open_effect(n, &format!(" filter=\"url(#{fid})\""), fade.take(), mixes);
            opened.push(EffectGroup::isolated());
        }
        (opened, live_filter_written)
    }

    /// The box of `n` without its strokes in the user space of its live SVG filter `sf`, as an SVG viewer
    /// measures it.
    fn viewer_box(&self, n: &Node, sf: &vectorcraft_effects::svg_filter::SvgFilterFx) -> Option<Rect> {
        let mut shown = without_template_layers(n);
        shown.transform(sf.to_doc().inverse(), false);
        shown.geometric_bounds_with(&self.symbol_lookup.unmeasured())
    }

    /// The box of `n` in the user space of its live SVG filter `sf`, which a region given against the
    /// object's box is measured against. The filter is the only raster effect of the object itself
    /// ([`live_svg_filter`]) and runs on what its fills, strokes and members paint with their own raster
    /// effects, so the box holds their shadows, glows and blurs ([`raster_paint_box`]). Brushed strokes
    /// count by the brush art they draw ([`Self::brush_box_in`]) and not by their weights. An object that
    /// paints nothing has the box of its shape.
    fn live_filter_box(&self, n: &Node, sf: &vectorcraft_effects::svg_filter::SvgFilterFx) -> Rect {
        let symbols = self.symbol_lookup.unmeasured();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let to = sf.to_doc().inverse();
        let mut shown = without_template_layers(n);
        // What a kept hidden or faded object paints.
        (shown.visible, shown.opacity) = (true, 1.0);
        shown.appearance.effects.retain(|e| !vectorcraft_effects::is_raster(&e.id));
        let mut brushed = vectorcraft_render::can_hold_brush(&symbols, &shown);
        shown.walk(&mut |c| brushed |= vectorcraft_brush::has_brush(c));
        if !brushed {
            let raster = raster_paint_box(&symbols, &brushes, &shown, to);
            shown.appearance.effects.clear();
            return craft_geom::union_opt(plain_filter_box(&symbols, shown, sf), raster).unwrap_or_default();
        }
        let mut left = MAX_BOX_OBJECTS;
        let shown = with_live_brush_art(&symbols, &shown, &mut left);
        let raster = raster_paint_box(&symbols, &brushes, &shown, to);
        let mut art = without_raster_effects(&shown);
        left = MAX_BOX_OBJECTS;
        let drawn = self.brush_box_in(&symbols, &brushes, &art, to, &mut left);
        let drawn = if left == 0 { vectorcraft_render::brush_art_bounds_with(&symbols, &art).map(|b| to.transform_rect_bbox(b)) } else { drawn };
        art.appearance.effects.clear();
        left = MAX_BOX_OBJECTS;
        let others = without_brushed_strokes(&symbols, &brushes, &art, false, &mut left);
        let others = others.and_then(|n| plain_filter_box(&symbols, n, sf));
        craft_geom::union_opt(craft_geom::union_opt(others, drawn), raster)
            .or_else(|| {
                left = MAX_BOX_OBJECTS;
                let shape = without_brushed_strokes(&symbols, &brushes, &art, true, &mut left)?;
                plain_filter_box(&symbols, shape, sf)
            })
            .unwrap_or_default()
    }

    /// Measures brush art in the filter's space, piece by piece for turned or skewed axes.
    /// Expanded symbols and live objects count against `left`. Stops when the budget runs out.
    /// Art with effects uses document bounds.
    fn brush_box_in(&self, symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node, to: Affine, left: &mut usize) -> Option<Rect> {
        if *left == 0 {
            return None;
        }
        let whole = || vectorcraft_render::brush_art_bounds_with(symbols, n).map(|b| to.transform_rect_bbox(b));
        let [a, b, c, d, ..] = to.as_coeffs();
        let along_axes = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
        if along_axes || has_visible_effects(n) {
            return whole();
        }
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
            return None;
        }
        if let Some(art) = vectorcraft_render::live_brush_art(symbols, n, left) {
            return self.brush_box_in(symbols, brushes, &art, to, left);
        }
        if *left == 0 {
            return None;
        }
        let member = |b: Option<Rect>, c: &Node| craft_geom::union_opt(b, self.brush_box_in(symbols, brushes, c, to, left));
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                let mut room = usize::MAX;
                let mut painted = n.clone();
                painted.appearance.items.retain(|i| !matches!(i, AppearanceItem::Stroke(s) if !(s.width > 0.0 && s.opacity > 0.0)));
                let pieces = vectorcraft_brush::node_pieces_within(brushes, self.doc, &painted, &mut room)?;
                if pieces.iter().any(holds_effects) {
                    return whole();
                }
                pieces.iter().fold(None, |b, p| craft_geom::union_opt(b, brush_piece_box_in(symbols, p, to)))
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if n.appearance.items.is_empty() => {
                if n.clips() {
                    let paint = n.clipping_path()?.clip_paint();
                    return [paint.background, paint.stroke].iter().flatten().fold(None, member);
                }
                n.drawn_children().map(AsRef::as_ref).fold(None, member)
            }
            // Brushes along the letters and in inline graphics are measured with the whole type.
            NodeKind::Text(t)
                if !vectorcraft_brush::has_brush(n)
                    && t.runs.iter().all(|r| r.inline.is_none())
                    && let Some(path) = n.type_path_shape() =>
            {
                self.brush_box_in(symbols, brushes, &path, to, left)
            }
            _ => whole(),
        }
    }

    /// The box of what the filters of `effects` run on: `n`'s visual box with the room its type needs
    /// past it ([`vectorcraft_effects::type_reach_within`]), and all that `n` paints without them, as the
    /// canvas measures it ([`vectorcraft_render::effect_bounds`]): the members of a group and a symbol's
    /// art can have shadows of their own, and brush art paints past its stroke ([`Self::brush_box`]).
    /// When `effects` are one fill's or stroke's, `n` is measured without the effects of the others too.
    fn filtered_bounds(&self, n: &Node, effects: &[vectorcraft_doc::Effect]) -> Option<Rect> {
        let symbols = self.symbol_lookup.unmeasured();
        let visual = n.visual_bounds_with(&symbols);
        if !has_raster(effects) {
            return visual;
        }
        let past = vectorcraft_effects::type_reach_within(&symbols, n);
        let visual = visual.map(|b| b.inflate(past, past));
        let mut art = n.clone();
        let shapes = |fx: &mut Vec<vectorcraft_doc::Effect>| fx.retain(|e| !vectorcraft_effects::is_raster(&e.id));
        shapes(&mut art.appearance.effects);
        if !std::ptr::eq(effects, n.appearance.effects.as_slice()) {
            art.appearance.items.iter_mut().for_each(|i| shapes(i.effects_mut()));
        }
        let painted = craft_geom::union_opt(visual, vectorcraft_render::effect_bounds(&symbols, &art));
        craft_geom::union_opt(painted, self.brush_box(&symbols, &art))
    }

    /// The box of the brush art in `n`, measured as it is drawn and spread by the raster effects of the
    /// groups it is in. Type has brush art along its letters, along its type path and in its inline
    /// graphics ([`type_brush_box`]). A symbol instance ([`instance_brush_box`]) and a brushed shape with
    /// raster effects of its own get the room the canvas leaves for brush art instead. Of a group or layer
    /// with a clipping path only what the clipping path paints past the clip counts ([`Node::clip_paint`]).
    /// Hidden art counts only where the options keep it ([`crate::ExportOptions::hidden_layers`]).
    fn brush_box(&self, symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
        if !(n.visible || self.opts.hidden_layers) {
            return None;
        }
        match &n.kind {
            NodeKind::Text(_) => return type_brush_box(symbols, n),
            NodeKind::SymbolInstance { symbol, .. } => return instance_brush_box(symbols, n, symbol),
            _ => {}
        }
        let brushed = vectorcraft_brush::has_brush(n);
        let own_effects = has_raster(&n.appearance.effects) || n.appearance.items.iter().any(|i| has_raster(i.effects()));
        if brushed && own_effects {
            return vectorcraft_render::painted_bounds_with(symbols, n);
        }
        // Writing the art counts its cuts at the stroke limit.
        let art = if brushed { vectorcraft_brush::without_counting_cuts(|| vectorcraft_brush::expand(self.doc, n)) } else { None };
        let own = art.and_then(|art| art.visual_bounds_with(symbols));
        let with = |b: Option<Rect>, c: &Node| craft_geom::union_opt(b, self.brush_box(symbols, c));
        let held = if let Some(clip) = n.clipping_path() {
            let paint = clip.clip_paint();
            [paint.background, paint.stroke].iter().flatten().fold(own, with)
        } else {
            let members = match &n.kind {
                NodeKind::Compound { .. } => &[],
                NodeKind::Repeat(r) => r.repeated(),
                _ => n.children().map_or(&[][..], |c| &c[..]),
            };
            members.iter().fold(own, |b, c| with(b, c))
        }?;
        let line = 72.0 / self.doc.raster_ppi();
        Some(vectorcraft_effects::raster_effects(&n.appearance.effects).iter().fold(held, |b, f| f.spread(b, line)))
    }

    /// Open a group for an effect of `n`, which `effect`, its attributes, each after a space, draws. `fade` is the opacity and
    /// blend mode of `n` when this group holds them; SVG Source finds the object's opacity by the marker
    /// on it.
    pub(super) fn open_effect(&mut self, n: &Node, effect: &str, fade: Option<Props>, mixes: &str) {
        let mut attrs = String::new();
        if let Some(props) = fade {
            if self.opts.editor_markers && !self.identity_hidden(n) {
                attrs = format!(" {}=\"{}\"", crate::source::OPACITY_KEY, n.id.0);
            }
            attrs.push_str(&self.attrs(&props));
        }
        self.line(&format!("<g{effect}{mixes}{attrs}>"));
        self.depth += 1;
    }

    /// Whether the artwork entering an object or item filter draws an effect matching `found`.
    pub(super) fn filter_input_holds(&self, n: &Node, item: Option<&AppearanceItem>, found: fn(&vectorcraft_effects::RasterFx) -> bool) -> bool {
        let holds = |c: &Node, at: DrawnPlace| {
            // The luminance of a mask's art counts, where a shadow, often black, hides as well as shows.
            let matches = |f: &vectorcraft_effects::RasterFx| found(f) && !(at.in_mask() && has_halo(f));
            let path = matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
            node_appearances(c).enumerate().any(|(k, ap)| {
                // Type and groups draw art of their own under the effects. A path, also one that type
                // follows, draws only its fills and strokes, or what the effects paint without any.
                let paints = || ap.items.iter().any(|i| self.item_draws(i, at)) || vectorcraft_effects::paints_without_input(&ap.effects);
                written_effect(&ap.effects, true, matches) && (!path && k == 0 || paints())
                    || ap.items.iter().filter(|i| self.item_draws(i, at)).any(|i| written_effect(i.effects(), false, matches))
            })
        };
        if let Some(i) = item {
            return self.paint_draws(n, i, DrawnPlace::default(), &DrawnSearch::new(&holds));
        }
        let mut art = n.clone();
        art.opacity = 1.0; // The object's own opacity and mask apply after its filter.
        art.extras_mut().mask = None;
        art.appearance.effects.clear();
        self.draws(&art, &holds)
    }

    /// Whether any drawn tile of this brush matches `found`.
    pub(super) fn brush_art_matches(&self, n: &Node, s: &StrokeLayer, brush: &vectorcraft_brush::Brush, found: impl Fn(&Node) -> bool) -> bool {
        // The brush chooses tiles before raster effects run.
        let only_raster = |effects: &[vectorcraft_doc::Effect]| !effects.is_empty() && effects.iter().all(|e| vectorcraft_effects::is_raster(&e.id));
        let mut art = Cow::Borrowed(n);
        if only_raster(&n.appearance.effects) {
            art.to_mut().appearance.effects.clear();
        }
        let mut stroke = Cow::Borrowed(s);
        if only_raster(&s.effects) {
            stroke.to_mut().effects.clear();
        }
        brush
            .drawn_art(&art, &stroke, || match &n.kind {
                NodeKind::Compound { children, .. } => {
                    let paths: Vec<_> = super::nodes::visible_compound_paths(children).map(|(_, path)| path).collect();
                    Some(doc_path(&paths))
                }
                _ => n.stroke_path(),
            })
            .into_iter()
            .any(|(_, tile)| {
                vectorcraft_brush::drawn_tile(self.doc, tile).is_some_and(|mut tile| {
                    tile.visible = true;
                    found(&tile)
                })
            })
    }
}

/// Most defs that a symbol, or a pattern at one placement, gets for the sizes it is drawn at (for the
/// clips of SVG Tiny and the images of gradients), counting those that fit where it is used.
pub(super) const MAX_IMAGE_SIZES: usize = 8;

/// The warning for a definition that stands in for one at another size.
pub const SHARED_IMAGE_SIZE: &str = "some pattern tiles and symbols share images of gradients made for another size, so the gradients can look coarser or have other colors at their edges";

/// Most pixels along a side of a linear, radial, conic or diamond gradient's image.
const MAX_GRADIENT_PX: f64 = 4096.0;

/// Most pixels along a side of a freeform gradient's image.
const MAX_FREEFORM_PX: f64 = 1024.0;

/// Returns straight RGBA pixels for a freeform gradient on the painted box `b`, with their grid
/// dimensions and bounds. Each PNG pixel comes from a cell of the grid sized for `b` as `placed`
/// draws it at two device pixels per point, with at least as many cells along each axis as at the
/// gradient's own size and at `least` times its lengths along x and y. Whole cells extend this grid to
/// reach `cover`. If an axis would exceed
/// [`MAX_FREEFORM_PX`], that many larger pixels span `cover` along that axis.
/// The canvas's grid sets the colors past the box. Those colors extend from the centers of its
/// edge cells, whose size depends on the area `placed` gives `b`. When `in_inks` is true, the
/// colors show in the inks they separate into, in the cells of `b` whatever `cover` is
/// ([`vectorcraft_doc::inks::freeform_pixels_as_fine`]).
fn freeform_pixels(points: &Freeform, b: Rect, cover: Rect, placed: Affine, least: [f64; 2], in_inks: bool) -> (Vec<u8>, u16, u16, Rect) {
    use vectorcraft_color::freeform::{PAGE_PX, grid_size};
    let grid = |w: f64, h: f64| grid_size(Rect::new(0.0, 0.0, w, h), PAGE_PX * w.max(h));
    // An enlarged size has the most cells along its longer side only: the other keeps its own.
    let sizes = [[1.0; 2], axis_scales(placed), least].map(|[x, y]| grid(b.width() * x.max(1.0), b.height() * y.max(1.0)));
    let (cols, rows) = sizes.into_iter().fold((1, 1), |most, size| (size.0.max(most.0), size.1.max(most.1)));
    let over_box = (cols, rows);
    let (cell_w, cell_h) = (b.width() / f64::from(cols), b.height() / f64::from(rows));
    // The pixels along a side and where they start and end: `cells` of `cell` from `lo` to `hi`,
    // and those that reach `from` before and `to` after them. A whole number of cells stays that
    // number when the division rounds up.
    let along = |cells: u16, cell: f64, (lo, hi): (f64, f64), (from, to): (f64, f64)| {
        let past = |len: f64| (len / cell - 1e-6).ceil().max(0.0);
        let (before, after) = (past(lo - from), past(to - hi));
        let n = before + f64::from(cells) + after;
        if n > MAX_FREEFORM_PX { (MAX_FREEFORM_PX as u16, from, to) } else { (n as u16, lo - before * cell, hi + after * cell) }
    };
    let (cols, x0, x1) = along(cols, cell_w, (b.x0, b.x1), (cover.x0, cover.x1));
    let (rows, y0, y1) = along(rows, cell_h, (b.y0, b.y1), (cover.y0, cover.y1));
    let cover = Rect::new(x0, y0, x1, y1);
    let scale = placed.determinant().abs().sqrt();
    (vectorcraft_doc::inks::freeform_pixels_as_fine(points, b, scale, cover, (cols, rows), over_box, in_inks), cols, rows, cover)
}

/// Wedges a conic gradient with opaque stops is written as: one a degree.
const CONIC_WEDGES: usize = 360;

/// The gradient a fill (`fill`) or stroke paint is, if it is drawn as pixels
/// ([`GradientPaint::draws_as_pixels`]; SVG has no freeform gradients, for one) or is a conic or
/// diamond gradient (SVG has neither: [`Writer::raster_paint`] draws a conic as wedges or an
/// image, a diamond as four linear gradients or an image).
pub(super) fn pixel_gradient(p: &Paint, fill: bool) -> Option<&GradientPaint> {
    match p {
        Paint::Gradient(g) if g.draws_as_pixels(fill) || matches!(g.gradient.kind, GradientKind::Conic | GradientKind::Diamond) => Some(g),
        _ => None,
    }
}

/// How many times their own length `a` makes lengths along x and along y.
fn axis_scales(a: Affine) -> [f64; 2] {
    let [a, b, c, d, ..] = a.as_coeffs();
    [near_one(a.hypot(b)), near_one(c.hypot(d))]
}

/// `scale`, or 1 where a turn makes it a little more or less than that.
fn near_one(scale: f64) -> f64 {
    if (scale - 1.0).abs() < 1e-9 { 1.0 } else { scale }
}

/// `a` as an SVG `matrix(…)` that reads back exactly, regardless of export precision. This
/// keeps small bitmap glyphs visible and lets the transforms around a turned filter undo each other.
pub(super) fn exact_matrix(a: Affine) -> String {
    // (Without negative zeros.)
    let [a, b, c, d, e, f] = a.as_coeffs().map(|v| v + 0.0);
    format!("matrix({a} {b} {c} {d} {e} {f})")
}

/// The SVG filter (Effect › SVG Filters) of an object's `effects` that SVG keeps as a `<filter>`:
/// its last visible effect, in any user space the effect gives it ([`Writer::turned_filter_space`])
/// that SVG import can store again.
fn live_svg_filter(effects: &[vectorcraft_doc::Effect]) -> Option<vectorcraft_effects::svg_filter::SvgFilterFx> {
    if !vectorcraft_effects::svg_filter::writes_live(effects) {
        return None;
    }
    let mut fx = vectorcraft_effects::raster_effects(effects);
    // A region measured against the object's box is kept only when the filter runs on the object itself.
    let alone = fx.len() == 1;
    match fx.pop() {
        Some(vectorcraft_effects::RasterFx::Pixel(vectorcraft_effects::PixelFx::Svg(f)))
            if (alone || !f.measured()) && f.writes_as_svg11() && f.opens_again() =>
        {
            Some(f)
        }
        _ => None,
    }
}

/// The most objects that the symbol instances, live objects and inline graphics in one filtered
/// object may expand to while its box is measured ([`box_with_type`]). Nesting can multiply them.
pub(super) const MAX_BOX_OBJECTS: usize = 65_536;

/// The visual box of `n`, holding what the type in it draws past that box
/// ([`vectorcraft_effects::type_reach_within`]): the type is measured by its glyph outlines, in
/// the art of symbol instances and live objects too. Of a clip group or clipping layer only the
/// clipping path counts, and of a compound shape what its area shows; the box of one that holds a clip
/// grows by the reach. `left` is how many more objects symbol instances, live objects and type with
/// inline graphics, those nested in them included, may expand to. The boxes of the first one that
/// needs more and of all after it grow by the conservative reach instead. Other type uses none of them.
///
/// With `to`, the box in the space its map takes the document to, and only of the objects that hold
/// type painting past its box. The flag in `to` says that `n` is the outlines of such an object,
/// which count whole.
fn box_with_type(symbols: &SymbolBoxes, n: &Node, to: Option<(Affine, bool)>, left: &mut usize) -> Option<Rect> {
    use vectorcraft_doc::live::{is_live, with_placement_work};
    let visual = n.visual_bounds_with(symbols);
    let reach = vectorcraft_effects::type_reach_within(symbols, n);
    if reach == 0.0 {
        return match to {
            None => visual,
            Some((_, false)) => None,
            Some((to, true)) => painted_box_in(symbols, n, to),
        };
    }
    let base = if to.is_some() { None } else { visual };
    let united = vectorcraft_effects::united_type(symbols.document(), n, false);
    let n: &Node = &united;
    // The strokes of type in a clip group can join the area around it.
    let mut clips = false;
    n.walk_art(&mut |c| clips |= c.clips());
    if clips && vectorcraft_effects::has_pathfinder(n) {
        return visual.map(|b| b.inflate(reach, reach)).map(|b| to.map_or(b, |(to, _)| to.transform_rect_bbox(b)));
    }
    let members = match &n.kind {
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } if let Some(clip) = n.clipping_path() => {
            let clip = box_with_type(symbols, &vectorcraft_effects::clipping_type(clip), to, left);
            return craft_geom::union_opt(base, clip);
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } => n.drawn_children().collect(),
        _ => vec![],
    };
    if !members.is_empty() {
        return members.into_iter().fold(base, |b, c| craft_geom::union_opt(b, box_with_type(symbols, c, to, left)));
    }
    let shows_symbols = match &n.kind {
        NodeKind::SymbolInstance { .. } => true,
        NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|art| symbols.symbol(&art.symbol).is_some()),
        _ => false,
    };
    let drawn = if shows_symbols || is_live(n) {
        let grown = visual.map(|b| b.inflate(reach, reach)).map(|b| to.map_or(b, |(to, _)| to.transform_rect_bbox(b)));
        if *left == 0 {
            return grown;
        }
        let expanded = with_placement_work(left, || {
            let drawn = outlined(symbols, n);
            let objects = drawn.as_ref().map_or(1, Node::count_with_masks);
            (drawn, objects)
        });
        let Some((drawn, _)) = expanded else {
            // Nothing after it is counted or expanded either.
            *left = 0;
            return grown;
        };
        drawn
    } else {
        outlined(symbols, n)
    };
    // The outlines keep the symbol instances nested in the art, which can hold type as well.
    craft_geom::union_opt(base, drawn.and_then(|d| box_with_type(symbols, &d, to.map(|(to, _)| (to, true)), left)))
}

/// The box of `n`, an object without effects of its own, in the user space of the SVG filter `sf`, with
/// each stroke counted by its weight. In a turned or skewed space it is the box of the object's
/// geometry turned into it, grown by what its strokes and other paint add around it in the document: a
/// square that far to each side, as it measures in user space along each axis (a miter corner reaches
/// that far along both). What type paints past its box is measured where it is, in user space.
fn plain_filter_box(symbols: &SymbolBoxes, mut n: Node, sf: &vectorcraft_effects::svg_filter::SvgFilterFx) -> Option<Rect> {
    let mut left = MAX_BOX_OBJECTS;
    if sf.moves_only() {
        return box_with_type(symbols, &n, None, &mut left).map(|b| b - sf.origin());
    }
    let visual = n.visual_bounds_with(symbols)?;
    let geometric = n.geometric_bounds_with(symbols).unwrap_or(visual);
    let margin =
        [geometric.x0 - visual.x0, geometric.y0 - visual.y0, visual.x1 - geometric.x1, visual.y1 - geometric.y1].into_iter().fold(0.0, f64::max);
    let to_user = sf.to_doc().inverse();
    let type_box =
        (vectorcraft_effects::type_reach_within(symbols, &n) > 0.0).then(|| box_with_type(symbols, &n, Some((to_user, false)), &mut left)).flatten();
    n.transform(to_user, false);
    let [a, b, c, d, _, _] = to_user.as_coeffs();
    let turned = n.geometric_bounds_with(symbols)?;
    let painted = turned.inflate(margin * (a.abs() + c.abs()), margin * (b.abs() + d.abs()));
    craft_geom::union_opt(Some(painted), type_box)
}

/// Has `n` itself, or one of its fills and strokes, a visible effect?
fn has_visible_effects(n: &Node) -> bool {
    let shown = |effects: &[vectorcraft_doc::Effect]| effects.iter().any(|e| e.visible);
    shown(&n.appearance.effects) || n.appearance.items.iter().any(|i| shown(i.effects()))
}

/// Has `n` or an object in it a visible effect ([`has_visible_effects`])?
pub(super) fn holds_effects(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds = holds || has_visible_effects(c));
    holds
}

/// `n` without the raster effects of its own, of its fills and strokes, of its type path and of the objects
/// in it.
fn without_raster_effects(n: &Node) -> Node {
    let shapes = |effects: &mut Vec<vectorcraft_doc::Effect>| effects.retain(|e| !vectorcraft_effects::is_raster(&e.id));
    let mut n = n.clone();
    shapes(&mut n.appearance.effects);
    n.appearance.items.iter_mut().for_each(|i| shapes(i.effects_mut()));
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(look) = &mut t.type_path_paint
    {
        shapes(&mut look.effects);
        look.items.iter_mut().for_each(|i| shapes(i.effects_mut()));
    }
    if let Some(children) = n.children_mut() {
        children.iter_mut().for_each(|c| *c = std::sync::Arc::new(without_raster_effects(c)));
    }
    n
}

/// `n` without brushed strokes on its shape, its type path or the members of its plain groups.
/// A path that only such strokes paint is left out, unless `keep` is set or its place among the
/// members has a meaning, as in a clip group. A symbol instance or live object that shows brushed
/// strokes is given as the art it draws, whose objects come off `left`. Past `left` it stays as it is.
pub(super) fn without_brushed_strokes(
    symbols: &SymbolBoxes,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Node,
    keep: bool,
    left: &mut usize,
) -> Option<Node> {
    let doc = symbols.document();
    if let Some(art) = vectorcraft_render::live_brush_art(symbols, n, left) {
        return without_brushed_strokes(symbols, brushes, &art, keep, left);
    }
    let mut n = n.clone();
    match &mut n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => {
            let unbrushed = |i: &AppearanceItem| !matches!(i, AppearanceItem::Stroke(s) if brushes.stroke(doc, s).is_some());
            let items = n.appearance.items.len();
            n.appearance.items.retain(unbrushed);
            if let NodeKind::Text(t) = &mut n.kind
                && let Some(paint) = &mut t.type_path_paint
            {
                paint.items.retain(unbrushed);
            }
            let bare = n.appearance.items.len() < items && !n.appearance.items.iter().any(vectorcraft_effects::paints);
            (keep || !bare || matches!(n.kind, NodeKind::Text(_))).then_some(n)
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } if n.appearance.items.is_empty() && !n.appearance.effects.iter().any(|e| e.visible) => {
            let keep = keep || n.clips() || n.extras().shaper.is_some() || n.extras().trace.is_some();
            if let Some(children) = n.children_mut() {
                let members = std::mem::take(children);
                let mut kept = Vec::with_capacity(members.len());
                for c in &members {
                    kept.extend(without_brushed_strokes(symbols, brushes, c, keep, left).map(std::sync::Arc::new));
                }
                *children = kept;
            }
            Some(n)
        }
        _ => Some(n),
    }
}

/// Measures a brush piece in filter space, skipping unpainted paths and transparent groups.
fn brush_piece_box_in(symbols: &SymbolBoxes, n: &Node, to: Affine) -> Option<Rect> {
    if n.opacity > 0.0 && !paints_nothing(n) {
        match &n.kind {
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
                n.drawn_children().fold(None, |b, c| craft_geom::union_opt(b, brush_piece_box_in(symbols, c, to)))
            }
            _ => painted_box_in(symbols, n, to),
        }
    } else {
        None
    }
}

/// The visual box of `n` in the space `to` maps the document to: of each path in `n`, the part of its
/// visual box in the document that its paint can reach from its geometry in that space.
fn painted_box_in(symbols: &SymbolBoxes, n: &Node, to: Affine) -> Option<Rect> {
    match &n.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
            n.drawn_children().fold(None, |b, c| craft_geom::union_opt(b, painted_box_in(symbols, c, to)))
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let painted = to.transform_rect_bbox(n.visual_bounds_with(symbols)?);
            let mut placed = n.clone();
            placed.transform(to, false);
            let ([a, b, c, d, _, _], o) = (to.as_coeffs(), n.appearance.outset());
            let near = placed.geometric_bounds_with(symbols)?.inflate(o * a.hypot(c), o * b.hypot(d));
            Some(painted.intersect(near))
        }
        _ => n.visual_bounds_with(symbols).map(|b| to.transform_rect_bbox(b)),
    }
}

/// `n` as its outlines ([`vectorcraft_effects::outline_art`]). In bounded placement
/// ([`vectorcraft_doc::live::with_placement_work`]), the objects of a symbol instance's art are
/// reserved before the art is copied, and the most that its 9-slice guides can cut the art into
/// before it is cut. `None` when they do not fit.
fn outlined(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    use vectorcraft_doc::live::reserve_placement_work;
    use vectorcraft_effects::outline_art;
    let doc = symbols.document();
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return outline_art(Some(doc), n, None) };
    symbols
        .measure_art(symbol, |art| {
            let count = art.count_with_masks();
            if !reserve_placement_work(|| count) {
                return None;
            }
            let art = dynamic_art(art, n);
            let pieces = || doc.symbol_slice_map(symbol, *xf).map_or(0, |map| map.most_placed(&art, doc));
            let fits = reserve_placement_work(|| usize::try_from(pieces()).unwrap_or(usize::MAX).saturating_sub(count));
            fits.then(|| outline_art(Some(doc), n, Some(&art))).flatten()
        })
        .flatten()
}

/// The `stdDeviation` of a blur of `blur` points.
pub(super) fn sd(blur: f64) -> String {
    fmt_num((blur / 2.0).max(0.0), 3)
}

/// The primitive of a Gaussian Blur.
pub(super) fn blur_filter(radius: f64, linear: bool) -> String {
    let space = if linear { " color-interpolation-filters=\"linearRGB\"" } else { "" };
    format!("<feGaussianBlur in=\"SourceGraphic\" stdDeviation=\"{}\"{space}/>", sd(radius))
}

/// Is `f` a Gaussian Blur or an SVG filter that blurs? One of radius 0 changes nothing.
pub(super) fn blurs(f: &vectorcraft_effects::RasterFx) -> bool {
    use vectorcraft_effects::{PixelFx, RasterFx};
    match f {
        RasterFx::GaussianBlur { radius, .. } => *radius > 0.0,
        RasterFx::Pixel(PixelFx::Svg(filter)) => filter.blurs(),
        _ => false,
    }
}

/// Whether one of the raster `effects` that SVG has a filter for matches `found`. An SVG filter is
/// written only as the last effect of a whole object ([`live_svg_filter`]).
fn written_effect(effects: &[vectorcraft_doc::Effect], whole: bool, found: impl Fn(&vectorcraft_effects::RasterFx) -> bool) -> bool {
    use vectorcraft_effects::{PixelFx, RasterFx};
    let fx = vectorcraft_effects::raster_effects(effects);
    let live = whole && matches!(fx.last(), Some(RasterFx::Pixel(PixelFx::Svg(_)))) && live_svg_filter(effects).is_some();
    let last = fx.len().saturating_sub(1);
    fx.iter().enumerate().any(|(k, f)| (!matches!(f, RasterFx::Pixel(_)) || live && k == last) && found(f))
}

/// Whether the effect adds a shadow or glow outside the source silhouette. One at zero opacity doesn't.
pub(super) fn has_halo(f: &vectorcraft_effects::RasterFx) -> bool {
    use vectorcraft_effects::RasterFx;
    matches!(f, RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } if *opacity > 0.0)
}

/// The primitives of a Feather with the wide fade: a rise from the outline, from a blur that is half
/// there, times the blurred silhouette over the part of its range that the canvas uses. The silhouette
/// is solid (alpha × 255 makes any alpha full), so translucent art fades as opaque art does.
pub(super) fn wide_feather_filter(radius: f64) -> String {
    let [edge, soft] = crate::import::WIDE_FEATHER_STEPS;
    let levels = |(share, slope, intercept): (f64, f64, f64), name: &str| {
        format!(
            "<feGaussianBlur in=\"solid\" stdDeviation=\"{}\"/><feComponentTransfer result=\"{name}\"><feFuncA type=\"linear\" slope=\"{}\" intercept=\"{}\"/></feComponentTransfer>",
            sd(2.0 * share * radius),
            fmt_num(slope, 4),
            fmt_num(intercept, 4)
        )
    };
    let (edge, soft) = (levels(edge, "edge"), levels(soft, "soft"));
    let solid = "<feComponentTransfer in=\"SourceAlpha\" result=\"solid\"><feFuncA type=\"linear\" slope=\"255\"/></feComponentTransfer>";
    format!("{solid}{edge}{soft}<feComposite in=\"SourceGraphic\" in2=\"edge\" operator=\"in\"/><feComposite in2=\"soft\" operator=\"in\"/>")
}

/// How far past the art the region of an Inner Glow's or a Feather's filter reaches, as far as its blur
/// does. Neither paints there, but an Inner Glow from the edge blurs the area around the art inwards,
/// and some renderers draw a blur that is cut at the region's edge differently inside the region too: one
/// made of several box blurs loses what the first of them moves past that edge.
pub(super) fn blur_room(f: &vectorcraft_effects::RasterFx) -> f64 {
    use vectorcraft_effects::{RasterFx, pixel::WIDE_FEATHER_BLUR};
    match f {
        RasterFx::InnerGlow { blur, .. } | RasterFx::Feather { radius: blur, wide: false } => 1.5 * blur,
        // Three standard deviations, as for the others.
        RasterFx::Feather { radius, wide: true } => 3.0 * WIDE_FEATHER_BLUR * radius,
        _ => 0.0,
    }
}

/// Whether the filters written for `before`, the effects listed before another one, change the
/// silhouette of the art: that effect then follows the pixels they paint, as on the canvas
/// ([`vectorcraft_effects::paints_silhouette`]). The effects that SVG has no filter for are left out.
pub(super) fn filters_paint_silhouette(before: &[vectorcraft_effects::RasterFx]) -> bool {
    use vectorcraft_effects::RasterFx;
    let written = |f: &&RasterFx| !matches!(f, RasterFx::Pixel(_) | RasterFx::Rasterize(_));
    before.iter().filter(written).any(|f| vectorcraft_effects::paints_silhouette(false, std::slice::from_ref(f)))
}

/// The primitives of a Feather: the blurred object, faded out to nothing at its outline as the canvas
/// does it ([`crate::import::FEATHER_STEPS`]). The fade follows a solid silhouette (alpha × 255 makes
/// any alpha full), so faint art doesn't fade out whole. After effects that spread the art
/// ([`filters_paint_silhouette`]) that is the silhouette of all they painted. For art that holds a
/// blur or halo of its own, such as a blurred member (`soft`), the Feather uses the art's raw alpha
/// for its fade and clip.
fn feather_filter(radius: f64, soft: bool) -> String {
    if soft {
        return format!(
            "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{}\" result=\"soft\"/><feComposite in=\"SourceGraphic\" in2=\"soft\" operator=\"in\" result=\"f\"/><feComposite in=\"f\" in2=\"SourceAlpha\" operator=\"in\"/>",
            sd(radius)
        );
    }
    format!("{}{}<feComposite in2=\"fade\" operator=\"in\"/>", feather_fade(radius), blur_filter(radius, false))
}

/// The primitives of [`feather_filter`] that make the `fade` of a solid silhouette.
pub(super) fn feather_fade(radius: f64) -> String {
    let solid = "<feComponentTransfer in=\"SourceAlpha\" result=\"shape\"><feFuncA type=\"linear\" slope=\"255\"/></feComponentTransfer>";
    let mut xml = solid.to_string();
    let mut steps = String::new();
    for (i, (share, shown)) in crate::import::FEATHER_STEPS.iter().enumerate() {
        let table: Vec<String> = crate::import::feather_table(shown).map(|v| v.to_string()).collect();
        xml.push_str(&format!(
            "<feGaussianBlur in=\"shape\" stdDeviation=\"{}\"/><feComponentTransfer result=\"fade{i}\"><feFuncA type=\"table\" tableValues=\"{}\"/></feComponentTransfer>",
            sd(radius * share),
            table.join(" ")
        ));
        steps.push_str(&format!("<feMergeNode in=\"fade{i}\"/>"));
    }
    xml.push_str(&format!("<feMerge result=\"steps\">{steps}</feMerge><feComposite in=\"steps\" in2=\"shape\" operator=\"in\" result=\"fade\"/>"));
    xml
}

/// Any visible raster effect (shadow, glow, blur, feather) in `effects`?
pub(super) fn has_raster(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().any(|e| e.visible && vectorcraft_effects::is_raster(&e.id))
}

#[cfg(test)]
mod box_with_type_tests {
    use super::*;
    use std::sync::Arc;
    use vectorcraft_doc::{
        BlendSpacing, BlendSpec, CharStyle, Document, InlineArt, NodeId, RepeatKind, RepeatSpec, Symbol, SymbolNineSlice, TextObject, TextRun,
    };

    /// Type at (0, `y`) whose character stroke paints a miter spike past its box.
    fn wedge(id: u64, y: f64) -> Arc<Node> {
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
        let t = vectorcraft_text::test_fonts::wedge_type(Point::new(0.0, y), style).unwrap();
        Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
    }

    /// The pieces that 9-slice guides cut the art of a symbol instance into are reserved before the
    /// art is cut, so an instance whose art fits in the limit but whose pieces do not is not placed.
    #[test]
    fn nine_slice_pieces_are_reserved_before_the_art_is_cut() {
        // Each wedge crosses the guides, which cut it into several clip groups.
        let crowd = Arc::new(Node::group(NodeId(1), (0..100).map(|i| wedge(10 + i, i as f64)).collect()));
        let xf = Affine::scale_non_uniform(2.0, 1.0);
        for (guides, limit, fits) in [(false, 500, true), (true, 500, false), (true, MAX_BOX_OBJECTS, true)] {
            let mut d = Document::new(300.0, 300.0);
            d.symbols.push(Symbol { dynamic: false, name: "Crowd".into(), art: crowd.clone() });
            d.set_symbol_nine_slice("Crowd", guides.then(SymbolNineSlice::default));
            let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Crowd".into(), xf });
            let (mut left, mut placed) = (limit, false);
            vectorcraft_doc::live::with_placement_work(&mut left, || {
                placed = outlined(&d.symbol_boxes(), &instance).is_some();
                ((), 0)
            });
            assert_eq!(placed, fits, "guides: {guides}, limit: {limit}, {left} left");
        }
    }

    /// The live objects inside a live object, and the art of a symbol instance or an inline graphic,
    /// count toward the objects that measuring may expand to.
    #[test]
    fn expanded_objects_count_toward_the_limit_wherever_they_are_nested() {
        const LIMIT: usize = 500;
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![wedge(1, 0.0), wedge(2, 200.0)], spec: Box::new(spec) });
        // 100 copies of the blend, each with two keys and three steps.
        let mut grid = RepeatSpec::grid(vec![Arc::new(blend.clone())], 10.0, 10.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
        (*rows, *cols) = (10, 10);
        let repeat = Node::new(NodeId(4), NodeKind::Repeat(grid));
        let mut d = Document::new(300.0, 300.0);
        let crowd = Node::group(NodeId(5), (0..LIMIT as u64).map(|i| wedge(10 + i, i as f64)).collect());
        d.symbols.push(Symbol { dynamic: false, name: "Crowd".into(), art: Arc::new(crowd) });
        let instance = Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "Crowd".into(), xf: Affine::IDENTITY });
        d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: wedge(7, 0.0) });
        let graphic = |symbol: &str| {
            let style = CharStyle { size: d.inline_art_bounds(symbol).unwrap().height(), ..Default::default() };
            let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
            t.runs = vec![TextRun::inline(InlineArt::new(symbol), style)];
            assert!(d.resolve_text_inline(&mut t));
            Node::new(NodeId(8), NodeKind::Text(Box::new(t)))
        };
        let (small, large) = (graphic("Wedge"), graphic("Crowd"));

        let symbols = d.symbol_boxes();
        let cases = [
            ("blend", &blend, true),
            ("repeat of blends", &repeat, false),
            ("symbol", &instance, false),
            ("small inline graphic", &small, true),
            ("inline graphic", &large, false),
        ];
        for (what, n, fits) in cases {
            let visual = n.visual_bounds_with(&symbols).unwrap();
            let reach = vectorcraft_effects::type_reach_within(&symbols, n);
            let grown = visual.inflate(reach, reach);
            let mut left = LIMIT;
            let measured = box_with_type(&symbols, n, None, &mut left).unwrap();
            assert!(if fits { (1..LIMIT).contains(&left) } else { left == 0 }, "{what}: {left} left");
            // The spikes reach past the visual box, but not as far as the reach allows for.
            assert!(measured.x1 > visual.x1, "{what}: {measured:?} in {visual:?}");
            assert_eq!(measured != grown, fits, "{what}: {measured:?}, {grown:?}");
        }
    }

    /// The art of an inline graphic is placed only while the objects that measuring may expand to
    /// last. Past them, the box of its type grows by the conservative reach.
    #[test]
    fn inline_graphics_are_placed_within_the_limit() {
        let mut d = Document::new(300.0, 300.0);
        let dot = |i: u64| {
            let path = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0));
            Arc::new(Node::path(NodeId(10 + i), path, vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(Node::group(NodeId(1), (0..100).map(dot).collect())) });
        // The graphic comes before the wedge, whose spike reaches past the right side of the type.
        let mut n = (*wedge(2, 0.0)).clone();
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let style = t.runs[0].style.clone();
        t.runs.insert(0, vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Dots"), style));
        assert!(d.resolve_text_inline(t));
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);

        let symbols = d.symbol_boxes();
        let visual = n.visual_bounds_with(&symbols).unwrap();
        let reach = vectorcraft_effects::type_reach_within(&symbols, &n);
        assert!(reach > 0.0);
        let grown = visual.inflate(reach, reach);
        for (limit, fits) in [(0, false), (100, false), (MAX_BOX_OBJECTS, true)] {
            for to in [None, Some((Affine::IDENTITY, false))] {
                let mut left = limit;
                let measured = box_with_type(&symbols, &n, to, &mut left).unwrap();
                assert!(if fits { (1..=limit - 100).contains(&left) } else { left == 0 }, "limit {limit}, {to:?}: {left} left");
                assert!(measured.x1 > visual.x1, "limit {limit}, {to:?}: {measured:?} in {visual:?}");
                assert_eq!(measured != grown, fits, "limit {limit}, {to:?}: {measured:?}, {grown:?}");
            }
        }
    }
}

#[cfg(test)]
mod web_image_tests {
    use super::*;
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    use std::sync::Arc;
    use vectorcraft_color::cms;
    use vectorcraft_doc::{Appearance, Document, ImageObject, PatternDef};

    thread_local! {
        /// The images [`web_image`] has converted, or tried to, on this thread.
        pub(super) static CONVERTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A TIFF with a profile that is drawn on the page twice and in a pattern tile is converted once
    /// for the file, embedded or beside it, and every drawing shows the one image with its profile.
    #[test]
    fn a_profiled_tiff_drawn_many_times_is_converted_once() {
        let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let img = Image::from_u8(2, 2, ChannelLayout::Rgb, [200, 60, 40].repeat(4)).unwrap().with_icc(Some(icc.clone()));
        let tiff = craft_image_codecs::encode(&img, Format::Tiff, &EncodeOptions::default()).unwrap();
        let mut d = Document::new(120.0, 120.0);
        d.images.insert("tagged".into(), ImageBlob::new("image/tiff", tiff));
        let picture = |d: &mut Document, x: f64| {
            let xf = Affine::translate((x, 0.0)) * Affine::scale(10.0);
            let im = ImageObject { key: "tagged".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
        };
        let tile = Arc::new(picture(&mut d, 0.0));
        d.patterns.push(PatternDef::new("Tagged", vec![tile]));
        let fill = Paint::Pattern { pattern: "Tagged".into(), xf: Affine::IDENTITY };
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 40.0, 60.0, 100.0));
        let square = Node::path(d.alloc_id(), square, Appearance::basic(fill, Paint::None, 0.0));
        for n in [picture(&mut d, 0.0), picture(&mut d, 60.0), square] {
            d.insert(d.default_layer(), usize::MAX, n).unwrap();
        }
        for images in [ImageMode::Embed, ImageMode::Link] {
            CONVERTED.set(0);
            let out = crate::export_full(&d, &crate::ExportOptions { images, ..Default::default() }, None);
            assert_eq!(CONVERTED.get(), 1, "{images:?}");
            assert!(out.svg.contains("<pattern") && out.svg.matches("<use").count() >= 3, "{images:?}: {}", out.svg);
            if images == ImageMode::Embed {
                assert_eq!(out.svg.matches("data:image/png;base64,").count(), 1, "{}", out.svg);
            } else {
                assert_eq!(out.linked.len(), 1);
                let png = craft_image_codecs::decode_as(Format::Png, &out.linked[0].bytes).unwrap();
                assert_eq!(png.icc.as_deref(), Some(icc.as_slice()));
            }
        }
    }
}

#[cfg(test)]
mod period_room_tests {
    use super::*;

    thread_local! {
        /// The room for pattern tiles of the exports on this thread, in place of the one that files have.
        pub(super) static LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    /// Where the file has room for the pattern of only one of a path's two paints, the lower one has it, which
    /// the filters around the path are chosen by first. The other one is written as one color. A paint that is
    /// written at 0% opacity leaves the room to the other one, whichever is lower.
    #[test]
    fn the_lower_paint_of_a_path_takes_the_room_for_its_pattern_first() {
        use vectorcraft_doc::{Appearance, Document, Effect, NodeId};
        type Change = fn(&mut [AppearanceItem]);
        let fx = |id: &str| Effect { id: id.into(), params: serde_json::json!({"radius": 1.0}), visible: true };
        let square = |size: f64| craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, size, size));
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let written = |fill: Paint, limit: usize, change: Change| {
            let mut d = Document::new(100.0, 100.0);
            for name in ["Above", "Below"] {
                let mut art = Node::path(d.alloc_id(), square(65.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                art.appearance.effects.push(fx("blur.gaussian"));
                d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new(name, vec![art.into()]) });
            }
            let mut look = Appearance::basic(fill, pattern("Below"), 4.0);
            look.items.sort_by_key(|i| matches!(i, AppearanceItem::Fill(_)));
            change(&mut look.items);
            look.effects.push(fx("stylize.feather"));
            let n = Node { appearance: look.into(), ..Node::path(NodeId(900), square(80.0), Appearance::default()) };
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            LIMIT.set(Some(limit));
            let svg = crate::export(&d, &crate::ExportOptions::default());
            LIMIT.set(None);
            svg
        };
        // Less than twice what one of them needs.
        let limit = (0..24).map(|k| 1 << k).find(|&limit| written(Paint::None, limit, |_| {}).contains("<pattern")).unwrap();
        // Each puts the items in order, the lower one first. An opacity of 0.0004 is written as 0.
        let cases: [(&str, bool, bool, Change); _] = [
            ("the stroke below", true, true, |_| {}),
            ("a clear stroke below", true, false, |items| {
                if let AppearanceItem::Stroke(s) = &mut items[0] {
                    s.opacity = 0.0004;
                }
            }),
            ("the fill below", false, false, |items| items.reverse()),
            ("a clear fill below", false, true, |items| {
                items.reverse();
                if let AppearanceItem::Fill(f) = &mut items[0] {
                    f.opacity = 0.0004;
                }
            }),
        ];
        for (what, stroke_below, stroke_tiled, change) in cases {
            let svg = written(pattern("Above"), limit, change);
            assert_eq!(svg.contains("paint-order=\"stroke\""), stroke_below, "{what}: {svg}");
            let tiled = (svg.contains(" stroke=\"url(#"), svg.contains(" fill=\"url(#"));
            assert_eq!(tiled, (stroke_tiled, !stroke_tiled), "{what}: {svg}");
            assert_eq!(svg.matches("<pattern").count(), 1, "{what}: {svg}");
        }
    }

    /// Room kept for a def is taken once. A def that finds none gets what is kept for others, and leaves
    /// it kept when that is too little.
    #[test]
    fn room_kept_for_a_pattern_is_taken_once_and_yields_to_one_that_is_written() {
        let placed = |def: usize| (def, Affine::IDENTITY.as_coeffs().map(f64::to_bits));
        let take = |room: &mut PeriodRoom, def: usize, cost: usize, ahead: bool| {
            let fits = room.take(placed(def), ahead, |work| {
                let left = work.left();
                work.give_back(left.saturating_sub(cost));
                if cost > left {
                    work.give_back(left);
                }
                cost <= left
            });
            (fits, room.work.left())
        };
        let mut room = PeriodRoom { work: TileWork::with_limit(400), ..PeriodRoom::default() };
        assert_eq!([true, true, false].map(|ahead| take(&mut room, 1, 300, ahead)), [(true, 100); 3], "one def, found twice and written");
        assert_eq!(take(&mut room, 1, 300, false), (false, 100), "what was kept is used");
        assert_eq!(take(&mut room, 2, 60, true), (true, 40));
        assert_eq!(take(&mut room, 3, 90, true), (false, 40), "a def that isn't written yet takes nothing from another");
        assert_eq!(take(&mut room, 3, 101, false), (false, 40), "too much even with what is kept");
        assert_eq!(take(&mut room, 3, 90, false), (true, 10));
        assert_eq!(take(&mut room, 2, 60, false), (false, 10));
    }

    /// A def whose gradients depend on being in an opacity mask serves only art that is in one too, and
    /// one with clips outside strokes no art that is enlarged more.
    #[test]
    fn a_pattern_def_serves_art_in_its_own_mask_context_and_size() {
        let sizes = ImageSizes::of(Affine::IDENTITY, Affine::IDENTITY);
        let written = |in_mask: Option<bool>, fine_for: f64| WrittenPattern {
            id: "pattern".into(),
            nesting: PatternNesting { at: 0, levels: 1 },
            art: ArtNesting::default(),
            fine_for,
            sampled: crate::export::SampledFor { canvas: None, page: None },
            in_mask,
        };
        let at = ArtPosition::default();
        let serves = |defs: &[WrittenPattern]| [false, true].map(|in_mask| serving_pattern(defs, 0, at, in_mask, 2.0, &sizes).is_some());
        assert_eq!(serves(&[written(None, f64::INFINITY)]), [true, true]);
        assert_eq!(serves(&[written(Some(false), f64::INFINITY)]), [true, false]);
        assert_eq!(serves(&[written(Some(true), 2.0)]), [false, true]);
        assert_eq!(serves(&[written(None, 1.0)]), [false, false]);
    }

    /// When the file takes no more definitions, art uses a tile that lacks nested art only where no other
    /// one is written.
    #[test]
    fn a_pattern_def_without_its_nested_art_is_used_last() {
        let sizes = ImageSizes::of(Affine::IDENTITY, Affine::IDENTITY);
        let written = |id: &str, cut_at: Option<(u32, u32)>| WrittenPattern {
            id: id.into(),
            nesting: PatternNesting { at: 0, levels: 1 },
            art: ArtNesting { cut_at, ..Default::default() },
            fine_for: f64::INFINITY,
            sampled: crate::export::SampledFor { canvas: None, page: None },
            in_mask: None,
        };
        let used = |ids: &[(&str, Option<(u32, u32)>)], any_art: bool| {
            let defs: Vec<_> = ids.iter().map(|(id, cut_at)| written(id, *cut_at)).collect();
            let at = ArtPosition { any_art, ..Default::default() };
            serving_pattern(&defs, 0, at, false, 2.0, &sizes).map(|w| w.id.clone())
        };
        let (cut, whole) = (("cut", Some((9, 0))), ("whole", None));
        assert_eq!(used(&[cut, whole], true).as_deref(), Some("whole"));
        assert_eq!(used(&[whole, cut], true).as_deref(), Some("whole"));
        assert_eq!(used(&[cut], true).as_deref(), Some("cut"));
        assert_eq!(used(&[cut], false), None);
    }
}

#[cfg(test)]
mod freeform_pixel_tests {
    use super::*;

    /// An image that reaches past the painted box keeps the box's cell size and repeats its edge
    /// colors, up to the limit on a side.
    #[test]
    fn a_larger_cover_adds_cells_of_the_edge_colors() {
        let g = GradientPaint::new(vectorcraft_color::Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let b = Rect::new(0.0, 0.0, 100.0, 50.0);
        let points = g.freeform_on(b);
        let (own, cols, rows, covered) = freeform_pixels(&points, b, b, Affine::IDENTITY, [1.0; 2], false);
        assert_eq!((cols, rows, covered), (64, 32, b));
        assert_eq!((cols, rows), vectorcraft_color::freeform::grid_size(b, 200.0));
        // Twice as wide, to the right: each row is the box's row, then its last pixel repeated.
        let double = Rect::new(0.0, 0.0, 200.0, 50.0);
        let (wide, wide_cols, wide_rows, covered) = freeform_pixels(&points, b, double, Affine::IDENTITY, [1.0; 2], false);
        assert_eq!((wide_cols, wide_rows, covered), (128, 32, double));
        let row = 64 * 4;
        assert_eq!((own.len(), wide.len()), (32 * row, 32 * row * 2));
        for (own, wide) in own.chunks(row).zip(wide.chunks(row * 2)) {
            let (inside, past) = wide.split_at(row);
            assert_eq!(inside, own);
            assert_eq!(past, own[row - 4..].repeat(64));
        }
        let (_, capped, _, covered) = freeform_pixels(&points, b, Rect::new(0.0, 0.0, 1e6, 50.0), Affine::IDENTITY, [1.0; 2], false);
        assert_eq!((f64::from(capped), covered), (MAX_FREEFORM_PX, Rect::new(0.0, 0.0, 1e6, 50.0)));
    }

    /// Lab colors in a CMYK document are separated in cells of the box's own image, also in an image that
    /// reaches so far past the box that it has the most pixels there are.
    #[test]
    fn a_far_cover_keeps_the_colors_of_lab_points() {
        use vectorcraft_color::FreeformPoint;
        // A red point between two blue ones that lie in the middle of cells an eighth of the box wide.
        let (red, blue) = (Color::lab(50.0, 65.0, 45.0), Color::lab(40.0, 10.0, -50.0));
        let points =
            [(18.75, blue), (25.0, red), (31.25, blue)].map(|(x, c)| FreeformPoint { spread: 0.0, ..FreeformPoint::new(Point::new(x, 50.0), c) });
        let points = Freeform { points: points.to_vec(), ..Default::default() };
        let b = Rect::new(0.0, 0.0, 100.0, 100.0);
        let pixels = |cover| freeform_pixels(&points, b, cover, Affine::scale(0.01), [4.0; 2], true);
        let (own, cols, rows, _) = pixels(b);
        assert_eq!((cols, rows), (256, 256));
        // Pixels of 100 points, the center of the one at 512 on the red point.
        let (far, far_cols, far_rows, _) = pixels(Rect::new(-51_225.0, 0.0, 51_175.0, 100.0));
        assert_eq!((far_cols, far_rows), (1024, 256));
        let pixel = |rgba: &[u8], cols: u16, column: usize| {
            let at = (128 * usize::from(cols) + column) * 4;
            [0, 1, 2].map(|i| rgba[at + i])
        };
        let apart = |a: [u8; 3], b: [u8; 3]| a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        let (on_red, on_blue, got) = (pixel(&own, cols, 64), pixel(&own, cols, 48), pixel(&far, far_cols, 512));
        assert!(apart(on_red, on_blue) > 60, "setup: {on_red:?} beside {on_blue:?}");
        assert!(apart(got, on_red) < 12, "{got:?}, not {on_red:?}");
    }

    /// A gradient that is drawn stretched in one direction takes the grid of the stretched box.
    #[test]
    fn a_stretched_gradient_takes_the_cells_of_its_drawn_size() {
        let g = GradientPaint::new(vectorcraft_color::Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let b = Rect::new(0.0, 0.0, 100.0, 1.0);
        let cells_at_least = |b, [x, y]: [f64; 2], least| {
            let (_, cols, rows, covered) = freeform_pixels(&g.freeform_on(b), b, b, Affine::scale_non_uniform(x, y), least, false);
            assert_eq!(covered, b);
            (cols, rows)
        };
        let cells = |b, scales| cells_at_least(b, scales, [1.0; 2]);
        assert_eq!(cells(b, [1.0, 1.0]), (64, 2));
        assert_eq!(cells(b, [1.0, 100.0]), (64, 64));
        assert_eq!(cells(b, [4.0, 100.0]), (256, 64));
        // The side that isn't stretched keeps its cells where the other has the most there are.
        let square = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(cells(square, [1.0, 1.0]), (64, 64));
        assert_eq!(cells(square, [100.0, 1.0]), (256, 64));
        // Art that is enlarged inside a reduced tile keeps the cells of its enlarged size.
        assert_eq!(cells_at_least(square, [1.0, 1.0], [2.0, 2.0]), (128, 128));
        assert_eq!(cells_at_least(square, [2.0, 2.0], [0.5, 0.5]), (128, 128));
    }

    /// A cover that reaches a fraction of a cell past the box takes whole cells there, so the
    /// pixels inside the box are the ones the box has on its own.
    #[test]
    fn a_cover_past_the_box_by_part_of_a_cell_keeps_the_boxs_pixels() {
        let g = GradientPaint::new(vectorcraft_color::Gradient { kind: GradientKind::Freeform, ..Default::default() });
        // 64 × 32 cells of 1.5625 points.
        let b = Rect::new(0.0, 0.0, 100.0, 50.0);
        let points = g.freeform_on(b);
        let (own, ..) = freeform_pixels(&points, b, b, Affine::IDENTITY, [1.0; 2], false);
        // 1.28 cells to the left, 0.64 above and 0.32 to the right.
        let (rgba, cols, rows, covered) = freeform_pixels(&points, b, Rect::new(-2.0, -1.0, 100.5, 50.0), Affine::IDENTITY, [1.0; 2], false);
        assert_eq!((cols, rows), (2 + 64 + 1, 1 + 32));
        assert_eq!(covered, Rect::new(-3.125, -1.5625, 101.5625, 50.0));
        let (row, wide_row) = (64 * 4, 67 * 4);
        let inside: Vec<u8> = rgba.chunks(wide_row).skip(1).flat_map(|r| r[2 * 4..2 * 4 + row].to_vec()).collect();
        assert_eq!(inside, own);
    }
}

/// The decimals, at least `least` and past it at most 12, that keep the gradient ends `a` and `b` apart: when `least`
/// decimals round both to one point, where a gradient draws in its last color alone, enough for three digits of their
/// distance.
fn apart_decimals(a: Point, b: Point, least: u8) -> u8 {
    let same = |a: f64, b: f64| fmt_num(a, least) == fmt_num(b, least);
    if a == b || !same(a.x, b.x) || !same(a.y, b.y) {
        return least;
    }
    let decimals = (2.0 - a.distance(b).log10()).ceil();
    if decimals.is_finite() { least.max(decimals.min(12.0) as u8) } else { least }
}

#[cfg(test)]
mod tiny_gradient_tests {
    use super::*;
    use vectorcraft_color::{Gradient, GradientStop};
    use vectorcraft_doc::{Appearance, Document};

    /// A gradient shorter than the numbers of the file can tell keeps its two ends apart, and one that is long enough
    /// keeps the chosen decimals.
    #[test]
    fn a_tiny_gradient_keeps_its_ends_apart_at_one_decimal() {
        let svg = |kind: GradientKind, length: f64| {
            let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
            let mut paint = GradientPaint::new(Gradient::new(kind, stops));
            paint.geom = Some(vectorcraft_color::GradientGeom {
                start: Point::new(20.0, 30.0),
                end: Point::new(20.0 + length, 30.0),
                aspect: 1.0,
                focal: None,
            });
            let mut doc = Document::new(100.0, 100.0);
            let square = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0));
            let n = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, n).unwrap();
            crate::export(&doc, &crate::ExportOptions { decimals: 1, ..Default::default() })
        };
        for (kind, length, written) in [
            (GradientKind::Linear, 0.02, r#" x1="20" y1="30" x2="20.02" y2="30""#),
            (GradientKind::Linear, 40.06, r#" x1="20" y1="30" x2="60.1" y2="30""#),
            (GradientKind::Radial, 0.02, r#" cx="20" cy="30" r="0.02""#),
            (GradientKind::Radial, 40.06, r#" cx="20" cy="30" r="40.1""#),
        ] {
            let svg = svg(kind, length);
            assert!(svg.contains(written), "{written}: {svg}");
        }
        // More decimals than the most it asks for stay as they are.
        assert_eq!(apart_decimals(Point::ZERO, Point::new(1e-20, 0.0), 14), 14);
        assert_eq!(apart_decimals(Point::ZERO, Point::new(1e-20, 0.0), 1), 12);
    }
}

#[cfg(test)]
mod mixed_stops_tests {
    use super::*;
    use vectorcraft_color::{Gradient, GradientStop, MidpointCurve, Swatch};

    /// A midpoint between two stops at one offset stands on none of the gradient's own stops.
    #[test]
    fn a_zero_width_midpoint_keeps_its_own_stops_unmarked() {
        let inks = [("Ink A", Color::rgb8(240, 90, 0)), ("Ink B", Color::rgb8(16, 32, 96))];
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        for (name, color) in inks {
            doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        }
        let mut own = Gradient::new(
            GradientKind::Linear,
            vec![
                GradientStop { swatch: Some("Ink A".into()), ..GradientStop::new(0.0, inks[0].1) },
                GradientStop { swatch: Some("Ink B".into()), midpoint: 0.8, ..GradientStop::new(0.5, inks[1].1) },
                GradientStop::new(0.5, Color::BLACK),
                GradientStop::new(1.0, Color::WHITE),
            ],
        );
        own.midpoints = MidpointCurve::Smooth;
        let shown = shown_gradient(&doc, &own, false);
        let mut stops: Vec<_> = shown.expanded_with_midpoints().collect();
        mark_midpoints(own_places(&own, &mixed_pairs(&doc, &own, false)), &mut stops);
        let marks: Vec<_> = stops.iter().filter(|s| s.0 == 0.5).map(|s| (s.1, s.3)).collect();
        assert_eq!((marks[0], marks[marks.len() - 1]), ((inks[1].1, None), (Color::BLACK, None)), "{marks:?}");
    }
}

#[cfg(test)]
mod source_ink_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn shared_source_inks_are_scanned_once_per_export() {
        let sources = Some(Arc::new(vec![(Color::cmyk(0.2, 0.3, 0.4, 0.0), None); 1024]));
        let solid = Paint::solid(Color::BLACK);
        let mut noted = SourceInkLists::default();
        let mut visited = 0;
        for _ in 0..4096 {
            for _ in noted.unnoted(&solid, &sources) {
                visited += 1;
            }
        }
        assert_eq!(visited, sources.as_ref().unwrap().len());
        // Each export reports its own inks even when its document shares the same list.
        assert!(!SourceInkLists::default().unnoted(&solid, &sources).is_empty());
    }

    #[test]
    fn unused_source_inks_do_not_consume_the_list() {
        let sources = Some(Arc::new(vec![(Color::lab(50.0, 20.0, -30.0), None)]));
        let mut noted = SourceInkLists::default();
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(vectorcraft_color::Gradient::new(GradientKind::Linear, vec![]))));
        for paint in [Paint::None, gradient, Paint::Pattern { pattern: "unused".into(), xf: Affine::IDENTITY }] {
            assert!(noted.unnoted(&paint, &sources).is_empty());
        }
        assert!(noted.unnoted(&Paint::solid(Color::BLACK), &None).is_empty());
        assert!(!noted.unnoted(&Paint::solid(Color::BLACK), &sources).is_empty());
    }

    #[test]
    fn temporary_source_inks_stay_alive_and_changed_lists_are_scanned() {
        let mut sources = Arc::new(vec![(Color::lab(50.0, 20.0, -30.0), None)]);
        let weak = Arc::downgrade(&sources);
        let mut noted = SourceInkLists::default();
        let solid = Paint::solid(Color::BLACK);
        assert!(!noted.unnoted(&solid, &Some(sources.clone())).is_empty());
        // Copy-on-write must give the changed list its own scan.
        let original_len = sources.len();
        Arc::make_mut(&mut sources).push((Color::cmyk(0.0, 0.1, 0.2, 0.3), None));
        assert!(noted.unnoted(&solid, &Some(sources)).len() > original_len);
        assert!(weak.upgrade().is_some());
        drop(noted);
        assert!(weak.upgrade().is_none());
    }
}
